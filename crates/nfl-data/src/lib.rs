mod config;
mod data_revision;
mod error;
mod espn;
mod identity;
mod injuries;
mod live;
mod nflverse;
mod on_demand;
mod player_insights;
mod polled;
mod projections;
pub mod salaried_players;
mod salaries;
pub mod scoring;
pub mod slates;
pub mod snapshot;
mod store;
mod sync;
#[cfg(test)]
mod test;
mod web;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use nflverse_data::{NflverseData, SyncEvent};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::Instrument;

pub use config::NflDataConfig;
pub use data_revision::DataRevision;
pub use error::NflDataError;
pub use espn::{ESPN_API_BASE, PlayerNews, RotowireNote};
pub use identity::PlayerIdentity;
pub use live::{
    Coverage, GAME_REGULATION_MINUTES, GameClock, LiveSlateSnapshot, PickScore, ScoreSource,
    ScoreStatus, SlateScores,
};
pub use nfl_model::live::{
    EspnPlayerId, InjuryDesignation, InjuryEntry, InjuryProvider, LiveGame, LiveGamePhase,
    LiveGameSnapshot, LivePlayerStats, LiveProviderError, LiveScoreProvider, LiveScoreboard,
    LiveScoreboardGame, LiveSlate, LiveTeamStats, ProviderOutcome, ProviderResponse,
};
pub use nfl_model::{
    DfsPosition, Game, Player, PlayerWeekStats, Season, SeasonType, SeasonWeek, TeamAbbr,
    TeamWeekStats, Week, WeeklyRosterEntry, eastern_offset, to_eastern,
};
pub use nflverse_data::CACHE_FILE as NFLVERSE_CACHE_FILE;
pub use player_insights::{Appearance, PlayerInsights};
pub(crate) use salaries::SalaryWeekOverview;
pub use snapshot::{BaseSnapshot, Snapshot};
pub(crate) use store::PlayerLink;
pub use tank01_data::{ImpliedTotals, Tank01Config};
pub use web::AdminConfig;
pub use web::router as admin_router;

pub struct NflData {
    /// Publishes base and live state; readers keep the snapshot they took.
    pub(crate) live: live::LiveState,
    pub(crate) clock: live::Clock,
    pub(crate) nflverse: NflverseData,
    pub(crate) fanduel: fanduel_data::FanduelData,
    pub(crate) store: store::Store,
    pub(crate) refresh_interval: Option<Duration>,
    pub(crate) season: Season,
    /// Serializes slate reconciliation, builds, and publication.
    pub(crate) publication: tokio::sync::Mutex<()>,
    /// A committed ESPN id fill or projection update needs publication. Access
    /// under `publication` after initialization.
    pub(crate) publish_pending: std::sync::atomic::AtomicBool,
    /// Receive end of the nflverse source's sync events, taken once by
    /// [`Self::start_background_tasks`].
    pub(crate) sync_events: Mutex<Option<mpsc::UnboundedReceiver<SyncEvent>>>,
    /// The notification task; aborted on drop.
    pub(crate) update_worker: Mutex<Option<JoinHandle<()>>>,
    pub(crate) injuries: injuries::InjuryState,
    pub(crate) projections: projections::ProjectionState,
    pub(crate) insights: player_insights::InsightState,
}

impl Drop for NflData {
    fn drop(&mut self) {
        if let Some(worker) = self
            .update_worker
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            // Dropping a JoinHandle only detaches; the worker holds source
            // clones and would outlive the handle.
            worker.abort();
        }
        self.injuries.feed.shutdown();
        self.projections.feed.shutdown();
        self.projections.shutdown_backfill();
        self.live.shutdown();
    }
}

impl NflData {
    /// Opens all databases, runs their migrations, reconciles the configured
    /// season's slates, and builds the initial snapshot. Any failure is a
    /// connection error; background work starts only through
    /// [`Self::start_background_tasks`].
    pub async fn connect(config: NflDataConfig) -> Result<Self, NflDataError> {
        let tank01 = config
            .tank01
            .clone()
            .map(tank01_data::Tank01Client::new)
            .transpose()?;
        let (injuries, projections) = match tank01.clone() {
            Some(client) => (
                injuries::InjuryState::configured(client.clone()),
                projections::ProjectionState::configured(client),
            ),
            None => Default::default(),
        };
        let insights = player_insights::InsightState::new(
            tank01.clone(),
            config
                .espn_api_base
                .clone()
                .map(espn::EspnClient::new)
                .transpose()
                .map_err(NflDataError::EspnClient)?,
        );
        // A real Tank01 key wins, so a stray dev flag never hides live scores.
        let provider = match (tank01, config.live_dev_feed_tick) {
            (Some(client), _) => Some(live::LiveProvider::Tank01(client)),
            (None, Some(tick)) => Some(live::LiveProvider::DevFeed { tick }),
            (None, None) => None,
        };
        let dev_feed = matches!(provider, Some(live::LiveProvider::DevFeed { .. }));
        let clock = live::Clock::new(config.now_override);
        let live = live::LiveState::new(
            live::Publisher::new(clock, dev_feed),
            provider.clone(),
            provider.is_some(),
        );
        let refresh_interval = config
            .refresh_interval
            .filter(|interval| !interval.is_zero());
        let (sync_events, sync_events_receiver) = mpsc::unbounded_channel();
        let nflverse =
            NflverseData::connect_with_sync_events(config.clone().into(), Some(sync_events))
                .await?;
        let fanduel = if config.fanduel_database_url == "sqlite::memory:" {
            fanduel_data::FanduelData::in_memory().await
        } else {
            fanduel_data::FanduelData::connect(&config.fanduel_database_url).await
        }?;
        let store = store::Store::open(&config.database_url).await?;

        let nfl_data = Self {
            nflverse,
            fanduel,
            store,
            refresh_interval,
            season: config.season,
            live,
            clock,
            publication: tokio::sync::Mutex::new(()),
            publish_pending: std::sync::atomic::AtomicBool::new(false),
            sync_events: Mutex::new(Some(sync_events_receiver)),
            update_worker: Mutex::new(None),
            injuries,
            projections,
            insights,
        };

        // The initial build reads stored slates, so reconcile them first.
        let initial = async {
            slates::refresh(&nfl_data).await?;
            nfl_data.build_and_publish().await
        };
        initial
            .instrument(tracing::info_span!(
                parent: None,
                "snapshot_update",
                season = nfl_data.season.0,
                trigger = "initial_connect",
            ))
            .await?;

        Ok(nfl_data)
    }

    /// A fresh, empty, in-memory cache: migrations applied, nothing synced.
    /// Nothing builds a snapshot behind the caller's back: seeding tests
    /// republish explicitly. Live state is accepted, but nothing polls for it.
    pub async fn in_memory() -> Result<Self, NflDataError> {
        Self::in_memory_with_clock(live::Clock::new(None)).await
    }

    #[cfg(test)]
    pub(crate) async fn in_memory_at(now: time::OffsetDateTime) -> Result<Self, NflDataError> {
        Self::in_memory_with_clock(live::Clock::new(Some(now))).await
    }

    async fn in_memory_with_clock(clock: live::Clock) -> Result<Self, NflDataError> {
        let nflverse = NflverseData::in_memory().await?;
        let fanduel = fanduel_data::FanduelData::in_memory().await?;
        let store = store::Store::in_memory().await?;
        Ok(Self {
            nflverse,
            fanduel,
            store,
            refresh_interval: None,
            season: Season::default(),
            live: live::LiveState::new(live::Publisher::new(clock, false), None, true),
            clock,
            publication: tokio::sync::Mutex::new(()),
            publish_pending: std::sync::atomic::AtomicBool::new(false),
            sync_events: Mutex::new(None),
            update_worker: Mutex::new(None),
            injuries: injuries::InjuryState::default(),
            projections: projections::ProjectionState::default(),
            insights: player_insights::InsightState::default(),
        })
    }

    /// The application season this handle carries, from its configuration.
    pub fn season(&self) -> Season {
        self.season
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.live.publisher.snapshot()
    }
}
