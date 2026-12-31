mod frame_pace;
mod handlers;
pub mod load;
mod players;
pub mod ranking;
pub mod view;

use crate::AppState;
use axum::Router;
use axum::routing::get;

/// Member-facing contest pages: the season list and one contest's details.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/contests", get(handlers::index))
        .route("/contests/{id}", get(handlers::show))
        .route("/contests/{id}/events", get(handlers::events))
        .route("/contests/{id}/players", get(handlers::players))
        .route(
            "/contests/{id}/players/events",
            get(handlers::player_events),
        )
}
