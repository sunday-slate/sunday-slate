//! Pregame projections: polled for the current week, backfilled
//! once for earlier salaried weeks, scored with our FanDuel rules, averaged
//! over their sources, stored per week, and frozen at each game's kickoff.

mod sources;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use nfl_model::{NflPlayerId, ProjectionReport, SeasonWeek, TeamAbbr};
pub(crate) use sources::{ProjectionSources, WeekReports};
use time::OffsetDateTime;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};
use tracing::Instrument;
use tracing::field::Empty;

use crate::polled::PolledFeed;
use crate::store::player_link;
use crate::store::projections::{self, ProjectionSubject, ProjectionUpdate};
use crate::{NflData, NflDataError, scoring};

/// How often the backfill retries weeks that are still missing, polled week
/// or not.
const BACKFILL_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// ESPN and Sleeper projections at least this many points apart are logged.
const LARGE_GAP: f64 = 5.0;

pub(crate) struct ProjectionState {
    pub(crate) feed: PolledFeed<WeekReports>,
    /// The week the poller requests: the latest salaried week.
    week: watch::Sender<Option<SeasonWeek>>,
    backfill: Option<Backfill>,
}

/// Earlier weeks' projections, fetched by their own worker so archive
/// requests never hold up the polled week.
struct Backfill {
    sources: ProjectionSources,
    /// Held for a whole run to serialize runs.
    weeks: tokio::sync::Mutex<BackfillWeeks>,
    /// Coalesces requests made while a run is under way into one more run.
    wanted: Arc<Notify>,
    /// Background runs happen only between start and stop.
    active: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct BackfillWeeks {
    /// Fetched and stored, so a week the sources have no rows for is not fetched again.
    fetched: HashSet<SeasonWeek>,
    failed_at: HashMap<SeasonWeek, Instant>,
}

impl Default for ProjectionState {
    fn default() -> Self {
        Self {
            feed: PolledFeed::default(),
            week: watch::channel(None).0,
            backfill: None,
        }
    }
}

/// What one backfill did, for the admin page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectionFill {
    pub(crate) weeks: usize,
    pub(crate) rows: u64,
    pub(crate) failed: usize,
}

impl ProjectionState {
    pub(crate) fn configured(sources: ProjectionSources) -> Self {
        let (week, weeks) = watch::channel(None);
        Self {
            feed: PolledFeed::new(|reports| sources.clone().poller(weeks, reports)),
            week,
            backfill: Some(Backfill {
                sources,
                weeks: tokio::sync::Mutex::default(),
                wanted: Arc::default(),
                active: Arc::default(),
                worker: Mutex::default(),
            }),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.backfill.is_some()
    }

    /// A new week is fetched at once, so a fresh slate's picker need not wait
    /// out the poll interval.
    pub(crate) fn set_week(&self, week: Option<SeasonWeek>) {
        let changed = self.week.send_if_modified(|current| {
            let changed = *current != week;
            *current = week;
            changed
        });
        if changed && let Some(poller) = &self.feed.poller {
            poller.poll_now();
        }
    }

    /// Ask the backfill worker for a run without waiting for it.
    pub(crate) fn request_backfill(&self) {
        if let Some(backfill) = &self.backfill {
            backfill.wanted.notify_one();
        }
    }

    pub(crate) fn stop_backfill(&self) {
        if let Some(backfill) = &self.backfill {
            backfill.active.store(false, Ordering::Relaxed);
        }
    }

    pub(crate) fn shutdown_backfill(&mut self) {
        if let Some(worker) = self.backfill.as_mut().and_then(|backfill| {
            backfill
                .worker
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .take()
        }) {
            worker.abort();
        }
    }
}

impl NflData {
    pub(crate) fn start_projection_worker(self: &Arc<Self>) {
        self.projections
            .feed
            .start_worker(self, |nfl, answer| async move {
                if let Ok(reports) = answer {
                    nfl.accept_projection_reports(&reports).await;
                }
                nfl.projections.request_backfill();
            });
        self.start_backfill_worker();
    }

    /// Run the backfill at start, on each request, and every
    /// [`BACKFILL_INTERVAL`] so failures retry even with no polled week.
    fn start_backfill_worker(self: &Arc<Self>) {
        let Some(backfill) = &self.projections.backfill else {
            return;
        };
        backfill.active.store(true, Ordering::Relaxed);
        let mut worker = backfill
            .worker
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if worker.as_ref().is_some_and(|task| !task.is_finished()) {
            backfill.wanted.notify_one();
            return;
        }
        // A weak owner keeps a dropped handle droppable.
        let nfl = Arc::downgrade(self);
        let wanted = Arc::clone(&backfill.wanted);
        let active = Arc::clone(&backfill.active);
        *worker = Some(tokio::spawn(async move {
            let mut retry = tokio::time::interval(BACKFILL_INTERVAL);
            retry.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = retry.tick() => {}
                    () = wanted.notified() => {}
                }
                if !active.load(Ordering::Relaxed) {
                    continue;
                }
                let Some(nfl) = Weak::upgrade(&nfl) else {
                    return;
                };
                if let Err(error) = nfl.backfill_projections(false).await {
                    tracing::warn!(error = %error, "projection backfill failed");
                }
            }
        }));
    }

    /// The configured season's salaried weeks that a source has but the store does not, in order.
    pub(crate) async fn weeks_without_projections(&self) -> Result<Vec<SeasonWeek>, NflDataError> {
        let Some(backfill) = &self.projections.backfill else {
            return Ok(Vec::new());
        };
        let stored = projections::weeks(self.store.reader()).await?;
        Ok(self
            .fanduel
            .weekly_salary_counts()
            .await?
            .into_keys()
            .filter(|week| {
                week.season == self.season
                    && backfill.sources.has_week(*week)
                    && !stored.contains(week)
            })
            .collect())
    }

    /// Fetch and store each salaried week, other than the polled one, that has
    /// no stored projections and that this handle has not fetched, then
    /// publish any pending change once. The sources serve a past week's
    /// pregame numbers, so a backfilled week is a true pregame projection.
    /// Salaries arrive only after the previous week's games end, so every
    /// earlier week is final and one fetch suffices. A failed week is retried
    /// once [`ProjectionSources::retry_after`] has passed, or at once with
    /// `retry_failed_now`.
    pub(crate) async fn backfill_projections(
        &self,
        retry_failed_now: bool,
    ) -> Result<ProjectionFill, NflDataError> {
        let span = tracing::info_span!(parent: None, "projection_backfill", weeks = Empty);
        async {
            let fill = self.fill_missing_weeks(retry_failed_now).await;
            self.publish_if_pending().await?;
            fill
        }
        .instrument(span)
        .await
    }

    async fn fill_missing_weeks(
        &self,
        retry_failed_now: bool,
    ) -> Result<ProjectionFill, NflDataError> {
        let Some(backfill) = &self.projections.backfill else {
            return Ok(ProjectionFill::default());
        };
        let mut weeks = backfill.weeks.lock().await;
        let polled = *self.projections.week.borrow();
        let missing: Vec<SeasonWeek> = self
            .weeks_without_projections()
            .await?
            .into_iter()
            .filter(|week| {
                Some(*week) != polled
                    && !weeks.fetched.contains(week)
                    && (retry_failed_now
                        || weeks.failed_at.get(week).is_none_or(|failed| {
                            failed.elapsed() >= ProjectionSources::retry_after(*week)
                        }))
            })
            .collect();
        let mut fill = ProjectionFill::default();
        if missing.is_empty() {
            return Ok(fill);
        }
        tracing::Span::current().record("weeks", missing.len());
        for week in missing {
            // The poller may have taken the week over since the list was built.
            if Some(week) == *self.projections.week.borrow()
                || projections::weeks(self.store.reader())
                    .await?
                    .contains(&week)
            {
                continue;
            }
            match self.backfill_week(&backfill.sources, week).await {
                Some(rows) => {
                    weeks.failed_at.remove(&week);
                    weeks.fetched.insert(week);
                    fill.weeks += 1;
                    fill.rows += rows;
                }
                None => {
                    weeks.failed_at.insert(week, Instant::now());
                    fill.failed += 1;
                }
            }
        }
        Ok(fill)
    }

    /// Returns the rows stored, or `None` after logging a failure.
    #[tracing::instrument(skip_all, fields(season = week.season.0, week = week.week.0))]
    async fn backfill_week(&self, sources: &ProjectionSources, week: SeasonWeek) -> Option<u64> {
        let reports = match sources.weekly_projections(week).await {
            Ok(reports) => reports,
            Err(error) => {
                tracing::warn!(error = %error, "projection backfill fetch failed");
                return None;
            }
        };
        match self.store_and_mark(&reports).await {
            Ok(rows) => {
                tracing::info!(rows, "projections backfilled");
                Some(rows)
            }
            Err(error) => {
                tracing::warn!(error = %error, "projection backfill store failed");
                None
            }
        }
    }

    pub(crate) async fn accept_projection_reports(&self, reports: &WeekReports) {
        let span = tracing::info_span!(
            parent: None,
            "snapshot_update",
            season = self.season.0,
            trigger = "projections",
            week = reports.season_week.week.0,
        );
        async {
            tracing::info!("snapshot update started");
            match self.store_and_mark(reports).await {
                Ok(0) => tracing::info!("projections unchanged"),
                Ok(_) => {}
                Err(error) => tracing::warn!(error = %error, "projection update failed"),
            }
            // Failures were logged where the build failed.
            drop(self.publish_if_pending().await);
        }
        .instrument(span)
        .await;
    }

    /// Store a week's reports under the publication lock and mark a change for
    /// publication.
    async fn store_and_mark(&self, reports: &WeekReports) -> Result<u64, NflDataError> {
        let _publication = self.publication.lock().await;
        let changed = self
            .store_projections(reports, OffsetDateTime::now_utc())
            .await?;
        if changed > 0 {
            self.publish_pending.store(true, Ordering::Relaxed);
        }
        Ok(changed)
    }

    /// Returns how many stored rows changed.
    async fn store_projections(
        &self,
        reports: &WeekReports,
        now: OffsetDateTime,
    ) -> Result<u64, NflDataError> {
        let kickoffs = self.kickoffs(reports.season_week);
        let gsis_by_espn = player_link::links_by_espn(self.store.reader()).await?;
        let espn_ids = player_link::espn_ids_by_sleeper(self.store.reader()).await?;
        let sleeper = reports
            .sleeper
            .as_ref()
            .map(|stats| stats.projections(&espn_ids));
        let updates: Vec<_> = by_subject(reports.by_espn_id.iter().chain(&sleeper))
            .into_iter()
            .map(|(subject, projected)| {
                // The salaried player's own game decides, since a report's team can lag a
                // trade; a row with no known game only fills a missing projection.
                let kickoff = match &subject {
                    ProjectionSubject::Player { espn_id } => gsis_by_espn
                        .get(espn_id)
                        .and_then(|gsis| kickoffs.players.get(&NflPlayerId(gsis.clone()))),
                    ProjectionSubject::Defense(_) => None,
                }
                .or_else(|| kickoffs.teams.get(&projected.team?));
                let frozen = kickoff.is_none_or(|kickoff| *kickoff <= now);
                if let [espn, sleeper] = projected.points[..]
                    && !frozen
                    && (espn - sleeper).abs() >= LARGE_GAP
                {
                    tracing::warn!(
                        name = projected.name,
                        espn,
                        sleeper,
                        "ESPN and Sleeper project different points"
                    );
                }
                ProjectionUpdate {
                    subject,
                    points: mean(&projected.points),
                    points_allowed: (!projected.points_allowed.is_empty())
                        .then(|| mean(&projected.points_allowed)),
                    frozen,
                }
            })
            .collect();
        Ok(projections::save(&self.store, reports.season_week, &updates, now).await?)
    }

    /// Kickoffs in `week` by team and by salaried player, from the published
    /// slates.
    fn kickoffs(&self, week: SeasonWeek) -> Kickoffs {
        let snapshot = self.snapshot();
        let mut kickoffs = Kickoffs::default();
        for slate in snapshot.slates().filter(|slate| slate.season_week == week) {
            for game in snapshot.games_for_slate(&slate.id) {
                if let Some(kickoff) = game.kickoff {
                    kickoffs.teams.insert(game.home_team, kickoff);
                    kickoffs.teams.insert(game.away_team, kickoff);
                }
            }
            for (id, player) in snapshot.players_for_slate(&slate.id).into_iter().flatten() {
                if let Some(kickoff) = player.game.kickoff {
                    kickoffs.players.insert(id.clone(), kickoff);
                }
            }
        }
        kickoffs
    }
}

/// A player's or defense's projections, one from each source that has any.
#[derive(Default)]
struct Projected {
    name: String,
    team: Option<TeamAbbr>,
    points: Vec<f64>,
    points_allowed: Vec<f64>,
}

fn by_subject<'a>(
    reports: impl Iterator<Item = &'a ProjectionReport>,
) -> HashMap<ProjectionSubject, Projected> {
    let mut subjects = HashMap::<_, Projected>::new();
    for report in reports {
        for player in &report.players {
            let subject = ProjectionSubject::Player {
                espn_id: player.espn_id.0.clone(),
            };
            let projected = subjects.entry(subject).or_default();
            projected.name = player.name.clone();
            projected.team = projected.team.or(player.team);
            projected
                .points
                .push(scoring::score_projected_player(&player.stats));
        }
        for defense in &report.defenses {
            let projected = subjects
                .entry(ProjectionSubject::Defense(defense.team))
                .or_default();
            projected.name = format!("{} defense", defense.team);
            projected.team = Some(defense.team);
            projected
                .points
                .push(scoring::score_projected_defense(&defense.stats));
            projected
                .points_allowed
                .extend(defense.stats.points_allowed);
        }
    }
    subjects
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

#[derive(Default)]
struct Kickoffs {
    teams: HashMap<TeamAbbr, OffsetDateTime>,
    players: HashMap<NflPlayerId, OffsetDateTime>,
}

#[cfg(test)]
mod tests;
