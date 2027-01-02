use std::collections::BTreeMap;

use crate::salaries::SavedMatches;
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use crate::web::salary_imports::handlers::default_season_week;
use askama::Template;
use axum::extract::State;
use axum::response::Html;
use nfl_model::SeasonWeek;
use time::OffsetDateTime;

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
            config_season: state.nfl.season().0,
        }
        .render()?,
    ))
}

async fn salary_week_summaries(
    state: &AdminState,
) -> Result<BTreeMap<SeasonWeek, SalaryCounts>, SalaryAdminError> {
    let matches = SavedMatches::load(&state.nfl.store).await?;
    let mut weeks = BTreeMap::new();
    let mut listed = state.nfl.salaried_weeks().await?;
    listed.extend(state.nfl.failed_salary_week());
    for week in listed {
        let salaries = state.nfl.week_salaries(week).await?;
        let counts = SalaryCounts {
            salary_count: salaries.len(),
            unmatched_count: matches.unmatched(&salaries).count(),
        };
        weeks.insert(week, counts);
    }
    Ok(weeks)
}

async fn current_week(state: &AdminState) -> Result<SeasonWeek, SalaryAdminError> {
    let season = state.nfl.season();
    let games = crate::nflverse::games(&state.nfl.nflverse, season).await?;
    Ok(default_season_week(
        &games,
        season,
        OffsetDateTime::now_utc(),
    ))
}
