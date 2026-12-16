use nfl_data::NflData;
use std::sync::Arc;
use tokio::sync::watch;
use tower_sessions_sqlx_store::SqliteStore;

use crate::avatars::AvatarFetchRunner;
use crate::{Config, Db, mail::Mailer};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub sessions: SqliteStore,
    pub config: Arc<Config>,
    pub mailer: Mailer,
    pub nfl: Arc<NflData>,
    pub avatar_runner: Arc<AvatarFetchRunner>,
    pub shutdown: Shutdown,
}

/// The app's shutdown broadcast: background tasks and open streams end once
/// it fires.
#[derive(Clone)]
pub struct Shutdown(Arc<watch::Sender<bool>>);

impl Default for Shutdown {
    fn default() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
}

impl Shutdown {
    pub fn trigger(&self) {
        self.0.send_replace(true);
    }

    pub fn is_triggered(&self) -> bool {
        *self.0.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.0.subscribe()
    }
}

impl AppState {
    pub fn now(&self) -> time::OffsetDateTime {
        self.config.now()
    }

    /// `now()` in US Eastern, so day boundaries match slate dates.
    pub fn now_eastern(&self) -> time::OffsetDateTime {
        nfl_data::to_eastern(self.now())
    }
}
