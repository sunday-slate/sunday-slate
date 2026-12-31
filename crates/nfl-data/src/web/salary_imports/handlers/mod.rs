mod default_week;
mod index;
mod notice;
mod player_search;
mod players;
mod resolve;
mod upload;
mod week;

pub(crate) use default_week::default_season_week;

use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use axum::{
    Router,
    routing::{get, post},
};
use index::index;
use player_search::player_search;
use players::players;
use resolve::resolve;
use upload::upload;
use week::week;

pub fn router() -> Router<AdminState> {
    Router::new()
        .route("/", get(index).post(upload))
        .route("/{week}", get(week))
        .route("/{week}/players/{fd_player_id}", get(players))
        .route("/{week}/players/{fd_player_id}/search", get(player_search))
        .route("/{week}/players/{fd_player_id}/resolve", post(resolve))
}

/// The week a route names, if it is in the configured season.
fn route_week(state: &AdminState, encoded: u32) -> Result<nfl_model::SeasonWeek, SalaryAdminError> {
    nfl_model::SeasonWeek::decode(encoded)
        .filter(|week| week.season == state.nfl.season())
        .ok_or(SalaryAdminError::NotFound)
}
