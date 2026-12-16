//! A player's detail page, reached from a lineup, the picker or a live player card:
//! this slate's outlook, the season's game log, and recent news.

mod chart;
mod game_log;
mod handlers;
pub mod service;

use crate::AppState;
use crate::entries::NflPlayerId;
use axum::Router;
use axum::routing::get;
use nfl_data::slates::SlateId;

pub fn router() -> Router<AppState> {
    Router::new().route("/contests/{id}/players/{gsis_id}", get(handlers::show))
}

/// The detail page for `player` on `contest`, closing back to `back`.
pub fn href(contest: SlateId, player: &NflPlayerId, back: &str) -> String {
    format!(
        "/contests/{}/players/{}?back={}",
        contest.0,
        urlencoding::encode(player.as_ref()),
        urlencoding::encode(back)
    )
}
