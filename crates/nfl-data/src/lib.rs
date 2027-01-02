mod config;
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
mod sleeper;
pub mod snapshot;
mod store;
mod sync;
#[cfg(test)]
mod test;
mod web;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use nfl_model::{Season, SeasonWeek};
use nflverse_data::{NflverseData, SyncEvent};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::Instrument;

pub use config::NflDataConfig;
pub use error::NflDataError;
pub use espn::{EspnConfig, ImpliedTotals, PlayerNews, RotowireNote};
pub use identity::PlayerIdentity;
pub use live::{
    Coverage, GAME_REGULATION_MINUTES, GameClock, LiveSlateSnapshot, PickScore, ScoreSource,
    ScoreStatus, SlateScores,
};
pub use player_insights::{Appearance, PlayerInsights};
pub use sleeper::SleeperConfig;
pub use snapshot::{BaseSnapshot, Snapshot};
pub use tank01_data::Tank01Config;
pub use web::router as admin_router;

pub struct NflData {
    /// Publishes base and live state; readers keep the snapshot they took.
    pub(crate) live: live::LiveState,
    pub(crate) nflverse: NflverseData,
    pub(crate) fanduel: fanduel_data::FanduelData,
    pub(crate) tank01_data: tank01_data::Tank01Data,
    pub(crate) store: store::Store,
    pub(crate) refresh_interval: Option<Duration>,
    pub(crate) season: Season,
    /// Serializes slate reconciliation, builds, and publication.
    pub(crate) publication: tokio::sync::Mutex<()>,
    /// A committed change needs publication. Access under `publication` after
    /// initialization.
    pub(crate) publish_pending: std::sync::atomic::AtomicBool,
    /// Receive end of the nflverse source's sync events, taken once by
    /// [`Self::start_background_tasks`].
    pub(crate) sync_events: Mutex<Option<mpsc::UnboundedReceiver<SyncEvent>>>,
    /// The notification task; aborted on drop.
    pub(crate) update_worker: Mutex<Option<JoinHandle<()>>>,
    pub(crate) injuries: injuries::InjuryState,
    pub(crate) projections: projections::ProjectionState,
    pub(crate) insights: player_insights::InsightState,
    tank01: Option<tank01_data::Tank01Client>,
    /// The week whose salaries Tank01 did not deliver in the last load.
    failed_salary_week: Mutex<Option<SeasonWeek>>,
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
        let espn = config
            .espn
            .clone()
            .map(espn::EspnClient::new)
            .transpose()
            .map_err(NflDataError::EspnClient)?;
        let sleeper = config
            .sleeper
            .clone()
            .map(sleeper::SleeperClient::new)
            .transpose()
            .map_err(NflDataError::SleeperClient)?;
        let injuries = espn
            .clone()
            .map(|espn| injuries::InjuryState::configured(espn, config.season))
            .unwrap_or_default();
        let sources = espn
            .clone()
            .zip(sleeper)
            .map(|(espn, sleeper)| live::LiveSources { espn, sleeper });
        let projections = sources
            .clone()
            .map(|live::LiveSources { espn, sleeper }| {
                projections::ProjectionState::configured(projections::ProjectionSources {
                    espn,
                    sleeper,
                    tank01: tank01.clone(),
                })
            })
            .unwrap_or_default();
        let live = live::LiveState::new(live::Publisher::new(), sources);
        let insights = player_insights::InsightState::new(espn);
        let refresh_interval = config
            .refresh_interval
            .filter(|interval| !interval.is_zero());
        let (sync_events, sync_events_receiver) = mpsc::unbounded_channel();
        let nflverse =
            NflverseData::connect_with_sync_events(config.clone().into(), Some(sync_events))
                .await?;
        let fanduel = fanduel_data::FanduelData::connect(&config.fanduel_database_url).await?;
        let tank01_data = tank01_data::Tank01Data::connect(&config.tank01_database_url).await?;
        let store = store::Store::open(&config.database_url).await?;

        let nfl_data = Self {
            nflverse,
            fanduel,
            tank01_data,
            store,
            refresh_interval,
            season: config.season,
            live,
            publication: tokio::sync::Mutex::new(()),
            publish_pending: std::sync::atomic::AtomicBool::new(false),
            sync_events: Mutex::new(Some(sync_events_receiver)),
            update_worker: Mutex::new(None),
            injuries,
            projections,
            insights,
            tank01,
            failed_salary_week: Mutex::default(),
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

    /// The application season this handle carries, from its configuration.
    pub fn season(&self) -> Season {
        self.season
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.live.publisher.snapshot()
    }
}
