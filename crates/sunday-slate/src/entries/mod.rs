pub mod handlers;
pub mod lineup_view;
mod load;
pub mod model;
pub mod ownership;
pub mod preview;
pub mod store;

pub use model::{ContestEntry, EntryId, EntrySlot, FantasyTeamEntry, Lineup, RosterSlot};
pub use store::EntriesError;

use crate::AppState;
use axum::{Router, routing::get};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/entries/{id}", get(handlers::show))
        .route("/entries/{id}/events", get(handlers::events))
}
