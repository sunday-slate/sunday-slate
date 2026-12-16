//! Pregame projections: polled from Tank01 for the current week, scored with
//! our FanDuel rules, stored per week, and frozen at each game's kickoff.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use nfl_model::{NflPlayerId, ProjectionReport, ProviderOutcome, SeasonWeek};
use tank01_data::{ProjectionPoller, Tank01Client};
use time::OffsetDateTime;
use tokio::sync::watch;
use tracing::Instrument;

use crate::polled::PolledFeed;
use crate::store::player_link;
use crate::store::projections::{self, ProjectionSubject, ProjectionUpdate};
use crate::{NflData, NflDataError, TeamAbbr, scoring};

pub(crate) struct ProjectionState {
    pub(crate) feed: PolledFeed<ProjectionReport>,
    /// The week the poller requests: the latest salaried week.
    week: watch::Sender<Option<SeasonWeek>>,
}

impl Default for ProjectionState {
    fn default() -> Self {
        Self {
            feed: PolledFeed::default(),
            week: watch::channel(None).0,
        }
    }
}

impl ProjectionState {
    pub(crate) fn configured(client: Tank01Client) -> Self {
        let (week, weeks) = watch::channel(None);
        Self {
            feed: PolledFeed::new(|reports| ProjectionPoller::new(client, weeks, reports)),
            week,
        }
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
}

impl NflData {
    pub(crate) fn start_projection_worker(self: &Arc<Self>) {
        self.projections
            .feed
            .start_worker(self, |nfl, response| async move {
                if let ProviderOutcome::Value(report) = response.outcome {
                    nfl.accept_projection_report(report).await;
                }
            });
    }

    pub(crate) async fn accept_projection_report(&self, report: ProjectionReport) {
        let span = tracing::info_span!(
            parent: None,
            "snapshot_update",
            season = self.season.0,
            trigger = "projections",
            week = report.season_week.week.0,
            players = report.players.len(),
            defenses = report.defenses.len(),
        );
        async {
            tracing::info!("snapshot update started");
            let _publication = self.publication.lock().await;
            match self.store_projections(&report).await {
                Ok(changed) if changed > 0 => self.publish_pending.store(true, Ordering::Relaxed),
                Ok(_) => tracing::info!("projections unchanged"),
                Err(error) => tracing::warn!(error = %error, "projection update failed"),
            }
            if self.publish_pending.load(Ordering::Relaxed) {
                drop(self.build_and_publish().await);
            }
        }
        .instrument(span)
        .await;
    }

    /// Returns how many stored rows changed.
    async fn store_projections(&self, report: &ProjectionReport) -> Result<u64, NflDataError> {
        let now = self.clock.now();
        let kickoffs = self.kickoffs(report.season_week);
        let gsis_by_espn = player_link::links_by_espn(self.store.reader()).await?;
        let kicked_off =
            |kickoff: Option<&OffsetDateTime>| kickoff.is_none_or(|kickoff| *kickoff <= now);
        // The salaried player's own game decides, since Tank01's team can lag a
        // trade; a row with no known game only fills a missing projection.
        let players = report.players.iter().map(|player| ProjectionUpdate {
            subject: ProjectionSubject::Player {
                espn_id: player.espn_id.0.clone(),
            },
            points: scoring::score_projected_player(&player.stats),
            frozen: kicked_off(
                gsis_by_espn
                    .get(&player.espn_id.0)
                    .and_then(|gsis| kickoffs.players.get(&NflPlayerId(gsis.clone())))
                    .or_else(|| player.team.and_then(|team| kickoffs.teams.get(&team))),
            ),
        });
        let defenses = report.defenses.iter().map(|defense| ProjectionUpdate {
            subject: ProjectionSubject::Defense(defense.team),
            points: scoring::score_projected_defense(&defense.stats),
            frozen: kicked_off(kickoffs.teams.get(&defense.team)),
        });
        let updates: Vec<_> = players.chain(defenses).collect();
        Ok(projections::save(&self.store, report.season_week, &updates, now).await?)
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

#[derive(Default)]
struct Kickoffs {
    teams: HashMap<TeamAbbr, OffsetDateTime>,
    players: HashMap<NflPlayerId, OffsetDateTime>,
}

#[cfg(test)]
mod tests;
