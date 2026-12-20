//! Live scoring for the current slate: Tank01 polling, player matching, and
//! the per-game state that provisional scores are read from.
//!
//! Slow inputs (slates, games, official stats, injuries, the identity index)
//! arrive with a base rebuild; fast inputs (box scores) update only the live
//! slate. Both publish through [`Publisher`], so readers never see a base from
//! one moment paired with live state built against another.

mod coordinator;
mod dev_feed;
pub(crate) mod identity;
mod reducer;
mod replay;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use tank01_data::{PollEvent, Tank01Client};
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::scoring::Score;
use crate::slates::SlateId;
use crate::snapshot::{BaseSnapshot, Snapshot};
use crate::{Game, LiveGame, LiveGamePhase, LiveSlate, NflData, PlayerWeekStats, TeamAbbr};

pub use reducer::LiveSlateSnapshot;
use reducer::SnapshotReducer;
pub(crate) use reducer::{live_game, tank01_game_id};
use replay::FeedReplay;

/// Regulation length of one game, the most a pick can have left to play.
pub const GAME_REGULATION_MINUTES: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Coverage {
    Complete,
    Partial,
    #[default]
    Unavailable,
}

impl Coverage {
    pub fn is_complete(self) -> bool {
        self == Self::Complete
    }
}

/// Where a slate's scores come from right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreStatus {
    /// Not kicked off: nothing scores yet.
    Upcoming,
    /// Provisional scores from the live feed.
    Live,
    /// Official nflverse stats.
    Official,
    /// Kicked off, but neither official nor live scores exist.
    Unavailable,
}

/// The source of one pick's points, for display only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreSource {
    Official,
    Provisional,
}

/// A live game's state as the feed last reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct GameClock {
    pub phase: LiveGamePhase,
    pub period: Option<String>,
    pub clock: Option<String>,
}

/// One player's or defense's score on a slate.
#[derive(Debug, Clone, PartialEq)]
pub struct PickScore {
    /// `None` while the pick's points cannot be known.
    pub points: Option<f64>,
    /// The pick's projected final points: the pregame projection before its
    /// game, its points once the game is final, and in between its points so
    /// far plus an estimate of the rest. `None` without any of these.
    pub projected_points: Option<f64>,
    pub coverage: Coverage,
    /// The scoring breakdown behind `points`; empty without a box score.
    pub score: Score,
    pub team: Option<TeamAbbr>,
    pub opponent: Option<TeamAbbr>,
    /// A player's box-score row; always `None` for a defense.
    pub stats: Option<PlayerWeekStats>,
    /// Whether a box-score row backs `score`.
    pub has_stats: bool,
    /// The pick's live game; `None` outside live scoring.
    pub game: Option<GameClock>,
    /// The live feed has not confirmed the pick's numbers recently.
    pub stale: bool,
    pub minutes_remaining: f64,
    pub source: Option<ScoreSource>,
}

impl PickScore {
    pub(crate) fn unavailable(projected_points: Option<f64>) -> Self {
        Self {
            points: None,
            projected_points,
            coverage: Coverage::Unavailable,
            score: Score::default(),
            team: None,
            opponent: None,
            stats: None,
            has_stats: false,
            game: None,
            stale: false,
            minutes_remaining: GAME_REGULATION_MINUTES,
            source: None,
        }
    }

    pub fn is_scheduled(&self) -> bool {
        self.game
            .as_ref()
            .is_some_and(|game| game.phase == LiveGamePhase::Scheduled)
    }
}

/// A slate's scoring state as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlateScores {
    pub status: ScoreStatus,
    /// A live game is in progress.
    pub active: bool,
    /// Live scores are behind the games, or missing after kickoff.
    pub delayed: bool,
    /// Every live game has ended, so only official stats are still to come.
    pub games_final: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Clock {
    now_override: Option<OffsetDateTime>,
}

impl Clock {
    pub(crate) fn new(now_override: Option<OffsetDateTime>) -> Self {
        Self { now_override }
    }

    pub(crate) fn now(self) -> OffsetDateTime {
        self.now_override.unwrap_or_else(OffsetDateTime::now_utc)
    }
}

/// The live slate's registration: its reducer and the events that rebuild it.
struct LiveRegistration {
    reducer: SnapshotReducer,
    slate: SlateId,
    feeds: Vec<FeedReplay>,
}

struct Composition {
    base: Arc<BaseSnapshot>,
    live: Option<LiveRegistration>,
    /// Orders retained events; a restarted poller numbers its events from 1 again.
    sequence: u64,
}

/// Composes base and live state into the published [`Snapshot`]. Every
/// publication runs under one plain mutex, separate from the async
/// `publication` lock, so live updates never wait behind an nflverse sync.
pub(crate) struct Publisher {
    published: ArcSwap<Snapshot>,
    composition: Mutex<Composition>,
    revisions: watch::Sender<u64>,
    /// Counts base publications so the coordinator reacts to rebuilds.
    bases: watch::Sender<u64>,
    clock: Clock,
    /// The dev feed replays slates that already have official stats.
    live_overrides_official: bool,
}

impl Publisher {
    pub(crate) fn new(clock: Clock, live_overrides_official: bool) -> Self {
        let base = Arc::new(BaseSnapshot::default());
        Self {
            published: ArcSwap::from_pointee(Snapshot::new(
                Arc::clone(&base),
                None,
                live_overrides_official,
            )),
            composition: Mutex::new(Composition {
                base,
                live: None,
                sequence: 0,
            }),
            revisions: watch::channel(0).0,
            bases: watch::channel(0).0,
            clock,
            live_overrides_official,
        }
    }

    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        self.published.load_full()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.revisions.subscribe()
    }

    fn subscribe_bases(&self) -> watch::Receiver<u64> {
        self.bases.subscribe()
    }

    fn now(&self) -> OffsetDateTime {
        self.clock.now()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Composition> {
        self.composition
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Publish a rebuilt base, replaying the live slate's retained events
    /// against its new games so both halves describe the same moment.
    pub(crate) fn publish_base(&self, base: BaseSnapshot) {
        let mut composition = self.lock();
        composition.base = Arc::new(base);
        let base = Arc::clone(&composition.base);
        let live = composition.live.take().and_then(|registration| {
            let identity = base.live_identity()?;
            (base.live_slate().map(|slate| slate.id) == Some(registration.slate)).then(|| {
                register(
                    &base,
                    registration.slate,
                    identity,
                    registration.feeds,
                    self.now(),
                )
            })
        });
        composition.live = live;
        self.publish(&composition);
        self.bases
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Start live state for the live slate; a no-op when it already runs.
    pub(crate) fn start(&self, slate: SlateId) -> bool {
        let mut composition = self.lock();
        if composition
            .live
            .as_ref()
            .is_some_and(|live| live.slate == slate)
        {
            return true;
        }
        let base = Arc::clone(&composition.base);
        let Some(identity) = base.live_identity() else {
            return false;
        };
        if base.live_slate().map(|live| live.id) != Some(slate) {
            return false;
        }
        composition.live = Some(register(&base, slate, identity, Vec::new(), self.now()));
        self.publish(&composition);
        true
    }

    pub(crate) fn apply_event(&self, slate: SlateId, feed: &LiveSlate, mut event: PollEvent) {
        let mut composition = self.lock();
        let composition = &mut *composition;
        let base = Arc::clone(&composition.base);
        let Some(live) = composition.live.as_mut().filter(|live| live.slate == slate) else {
            return;
        };
        if !feed_slates(base.games_for_slate(&slate))
            .iter()
            .any(|current| same_feed(current, feed))
        {
            return;
        }
        composition.sequence += 1;
        match &mut event {
            PollEvent::Scoreboard { sequence, .. }
            | PollEvent::BoxScore { sequence, .. }
            | PollEvent::RunFinished { sequence, .. } => *sequence = composition.sequence,
        }
        let event = Arc::new(event);
        let replay = match live
            .feeds
            .iter()
            .position(|replay| same_feed(&replay.slate, feed))
        {
            Some(index) => &mut live.feeds[index],
            None => {
                live.feeds.push(FeedReplay::new(feed.clone()));
                live.feeds.last_mut().expect("just pushed")
            }
        };
        replay.ingest(Arc::clone(&event));
        if !live.reducer.accepts_event(&event) {
            return;
        }
        live.reducer.apply(&event, &feed.games);
        self.publish(composition);
    }

    /// Republish the live slate unchanged, so readers recompute its
    /// time-based freshness even when the feed has gone quiet.
    fn refresh_live(&self) {
        let composition = self.lock();
        if composition.live.is_some() {
            self.publish(&composition);
        }
    }

    pub(crate) fn fail_feed(&self, slate: SlateId, feed: &LiveSlate) {
        let mut composition = self.lock();
        let Some(live) = composition.live.as_mut().filter(|live| live.slate == slate) else {
            return;
        };
        if let Some(replay) = live
            .feeds
            .iter_mut()
            .find(|replay| same_feed(&replay.slate, feed))
        {
            replay.fail();
        }
        live.reducer.fail(&feed.games);
        self.publish(&composition);
    }

    fn publish(&self, composition: &Composition) {
        let live = composition
            .live
            .as_ref()
            .map(|live| Arc::new(live.reducer.snapshot()));
        self.published.store(Arc::new(Snapshot::new(
            Arc::clone(&composition.base),
            live,
            self.live_overrides_official,
        )));
        self.revisions
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
}

fn register(
    base: &BaseSnapshot,
    slate: SlateId,
    identity: Arc<identity::LiveIdentityIndex>,
    feeds: Vec<FeedReplay>,
    now: OffsetDateTime,
) -> LiveRegistration {
    let games = base.games_for_slate(&slate).to_vec();
    let current_feeds = feed_slates(&games);
    let mut reducer = SnapshotReducer::new(slate, games, identity, now);
    let feeds = feeds
        .into_iter()
        .filter(|replay| {
            current_feeds
                .iter()
                .any(|current| same_feed(current, &replay.slate))
        })
        .collect::<Vec<_>>();
    for replay in &feeds {
        for event in replay.events() {
            reducer.apply(&event, &replay.slate.games);
        }
        if replay.is_failed() {
            reducer.fail(&replay.slate.games);
        }
    }
    LiveRegistration {
        reducer,
        slate,
        feeds,
    }
}

/// A slate's games grouped into one feed per Eastern kickoff date, since the
/// provider's scoreboard is per date.
fn feed_slates(games: &[Game]) -> Vec<LiveSlate> {
    let mut feeds = Vec::<LiveSlate>::new();
    for game in games {
        let (Some(kickoff), Some(live)) = (game.kickoff_eastern(), live_game(game)) else {
            continue;
        };
        let date = kickoff.date();
        match feeds.iter_mut().find(|feed| feed.date == date) {
            Some(feed) => feed.games.push(live),
            None => feeds.push(LiveSlate {
                date,
                games: vec![live],
            }),
        }
    }
    for feed in &mut feeds {
        feed.games.sort_by(|a, b| a.game_id.cmp(&b.game_id));
    }
    feeds.sort_by_key(|feed| feed.date);
    feeds
}

/// Feeds poll the same games on the same date; a kickoff moving within the
/// date keeps the feed and its retained events.
fn same_feed(a: &LiveSlate, b: &LiveSlate) -> bool {
    let games = |feed: &LiveSlate| {
        feed.games
            .iter()
            .map(|game| (game.game_id.clone(), game.tank01_game_id.clone()))
            .collect::<Vec<_>>()
    };
    a.date == b.date && games(a) == games(b)
}

/// The provider that polls the live slate.
#[derive(Clone)]
pub(crate) enum LiveProvider {
    Tank01(Tank01Client),
    DevFeed { tick: Duration },
}

/// Live polling's configuration and its background task.
pub(crate) struct LiveState {
    pub(crate) publisher: Arc<Publisher>,
    provider: Option<LiveProvider>,
    /// In-memory handles have no provider but still accept live state.
    enabled: bool,
    coordinator: Mutex<Option<JoinHandle<()>>>,
}

impl LiveState {
    pub(crate) fn new(publisher: Publisher, provider: Option<LiveProvider>, enabled: bool) -> Self {
        Self {
            publisher: Arc::new(publisher),
            provider,
            enabled,
            coordinator: Mutex::new(None),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    fn coordinator(&self) -> std::sync::MutexGuard<'_, Option<JoinHandle<()>>> {
        self.coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(task) = self
            .coordinator
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            task.abort();
        }
    }
}

impl NflData {
    /// A receiver that changes after every publication, base or live.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.live.publisher.subscribe()
    }

    /// The clock the dev feed's slate choice follows; `None` outside the dev feed.
    pub(crate) fn dev_live_now(&self) -> Option<OffsetDateTime> {
        self.live
            .publisher
            .live_overrides_official
            .then(|| self.clock.now())
    }

    /// Whether this handle publishes live scores: a live provider is
    /// configured, or the handle is an in-memory test cache.
    pub fn live_enabled(&self) -> bool {
        self.live.enabled()
    }

    pub(crate) fn start_live_polling(self: &Arc<Self>) {
        let Some(provider) = self.live.provider.clone() else {
            return;
        };
        let mut coordinator = self.live.coordinator();
        if coordinator.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let publisher = Arc::clone(&self.live.publisher);
        *coordinator = Some(match provider {
            LiveProvider::Tank01(client) => tokio::spawn(coordinator::run(publisher, client, None)),
            LiveProvider::DevFeed { tick } => tokio::spawn(coordinator::run(
                publisher,
                dev_feed::DevFeed::new(Arc::downgrade(self), self.clock, tick),
                Some(tick),
            )),
        });
    }

    /// Stops polling; aborting the coordinator drops and aborts its feeds.
    pub(crate) fn stop_live_polling(&self) {
        if let Some(task) = self.live.coordinator().take() {
            task.abort();
        }
    }

    /// Start the live slate's state and apply one box score to it,
    /// as a poll would. For hosts' tests, which have no provider.
    #[doc(hidden)]
    pub fn apply_live_box_score_for_test(&self, snapshot: crate::LiveGameSnapshot) {
        let published = self.snapshot();
        let Some(slate) = published.live_slate().map(|slate| slate.id) else {
            return;
        };
        if !self.live.publisher.start(slate) {
            return;
        }
        let Some(feed) = feed_slates(published.games_for_slate(&slate))
            .into_iter()
            .find(|feed| {
                feed.games
                    .iter()
                    .any(|game| game.tank01_game_id == snapshot.game.tank01_game_id)
            })
        else {
            return;
        };
        let observed_at = snapshot.observed_at;
        self.live.publisher.apply_event(
            slate,
            &feed,
            PollEvent::BoxScore {
                sequence: 1,
                game: snapshot.game.clone(),
                request: tank01_data::PollRequest {
                    endpoint: "getNFLBoxScore".into(),
                    query: Default::default(),
                },
                play_by_play: false,
                changed: true,
                response: crate::ProviderResponse {
                    requested_at: observed_at,
                    received_at: observed_at,
                    elapsed_ms: 0,
                    http_status: Some(200),
                    headers: Default::default(),
                    raw_body: None,
                    outcome: crate::ProviderOutcome::Value(snapshot),
                },
            },
        );
    }

    /// The Tank01 form of a slate game, for hosts' tests that build box scores.
    #[doc(hidden)]
    pub fn live_game_for_test(game: &Game) -> Option<LiveGame> {
        live_game(game)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod capture_tests;
