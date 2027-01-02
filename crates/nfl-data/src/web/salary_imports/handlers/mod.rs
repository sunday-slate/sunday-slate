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
        .route("/{week}/players/{player_id}", get(players))
        .route("/{week}/players/{player_id}/search", get(player_search))
        .route("/{week}/players/{player_id}/resolve", post(resolve))
}

/// The week a route names, if it is in the configured season.
fn route_week(state: &AdminState, encoded: u32) -> Result<nfl_model::SeasonWeek, SalaryAdminError> {
    nfl_model::SeasonWeek::decode(encoded)
        .filter(|week| week.season == state.nfl.season())
        .ok_or(SalaryAdminError::NotFound)
}

/// `KC · RB`.
fn team_and_position(listed: &crate::salaries::Salary) -> String {
    format!("{} · {}", listed.team, String::from(listed.position))
}

/// `$7,500`.
fn dollars(amount: &u32) -> String {
    if *amount < 1000 {
        format!("${amount}")
    } else {
        format!("${},{:03}", amount / 1000, amount % 1000)
    }
}

/// `+$300` or `−$200`.
fn signed_dollars(amount: i32) -> String {
    let sign = if amount < 0 { '−' } else { '+' };
    format!("{sign}{}", dollars(&amount.unsigned_abs()))
}
