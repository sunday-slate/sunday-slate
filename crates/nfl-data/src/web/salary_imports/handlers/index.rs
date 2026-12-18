use std::collections::BTreeMap;

use crate::store::player_link;
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use crate::web::salary_imports::handlers::default_season_week;
use askama::Template;
use axum::extract::State;
use axum::response::Html;
use nfl_model::SeasonWeek;

#[derive(Template)]
#[template(
    path = "admin/salary_imports/index.html",
    config = "src/web/askama.toml"
)]
pub(crate) struct DashboardTemplate {
    pub(crate) weeks: BTreeMap<SeasonWeek, SalaryCounts>,
    pub(crate) cur_week: SeasonWeek,
    pub(crate) config_season: u16,
}

pub(crate) struct SalaryCounts {
    pub(crate) salary_count: usize,
    pub(crate) unmatched_count: usize,
}

pub async fn index(State(state): State<AdminState>) -> Result<Html<String>, SalaryAdminError> {
    let cur_week = current_week(&state).await?;
    let weeks = salary_week_summaries(&state).await?;

    Ok(Html(
        DashboardTemplate {
            weeks,
            cur_week,
            config_season: state.config.season.0,
        }
        .render()?,
    ))
}

async fn salary_week_summaries(
    state: &AdminState,
) -> Result<BTreeMap<SeasonWeek, SalaryCounts>, SalaryAdminError> {
    let matched_ids: Vec<u32> = player_link::links(state.nfl.store.reader())
        .await?
        .keys()
        .copied()
        .collect();
    let summaries =
        crate::salaries::fanduel_weekly_summaries(&state.nfl.fanduel, &matched_ids).await?;

    Ok(summaries
        .into_iter()
        .filter(|summary| summary.season_week.season == state.config.season)
        .map(|summary| {
            (
                summary.season_week,
                SalaryCounts {
                    salary_count: summary.salary_count,
                    unmatched_count: summary.unmatched_count,
                },
            )
        })
        .collect())
}

async fn current_week(state: &AdminState) -> Result<SeasonWeek, SalaryAdminError> {
    let season = state.config.season;
    let games = crate::nflverse::games(&state.nfl.nflverse, season).await?;
    let now = state
        .config
        .now_override
        .unwrap_or_else(time::OffsetDateTime::now_utc);

    Ok(default_season_week(&games, season, now))
}
