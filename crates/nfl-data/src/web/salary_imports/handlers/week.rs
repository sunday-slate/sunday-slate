use crate::salaries::{ListedId, Salary, SalarySource, SavedMatches};
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use askama::Template;
use axum::extract::{Path, State};
use axum::response::Html;
use nfl_model::{SeasonWeek, to_eastern};
use time::OffsetDateTime;
use time::macros::format_description;

struct UnmatchedRow {
    player_id: ListedId,
    listed: Salary,
}

#[derive(Template)]
#[template(
    path = "admin/salary_imports/week.html",
    config = "src/web/askama.toml"
)]
struct WeekTemplate {
    season_week: SeasonWeek,
    load_failed: bool,
    source: Option<SalarySource>,
    player_count: usize,
    unmatched: Vec<UnmatchedRow>,
}

pub async fn week(
    State(state): State<AdminState>,
    Path(encoded): Path<u32>,
) -> Result<Html<String>, SalaryAdminError> {
    let season_week = super::route_week(&state, encoded)?;
    let matches = SavedMatches::load(&state.nfl.store).await?;
    let report = state.nfl.week_report(season_week, &matches).await?;
    let page = WeekTemplate {
        season_week,
        load_failed: state.nfl.failed_salary_week() == Some(season_week),
        source: report.source,
        player_count: report.salaries.len(),
        unmatched: matches
            .unmatched(&report.salaries)
            .map(|(player, listed)| UnmatchedRow {
                player_id: player.id.clone(),
                listed: listed.clone(),
            })
            .collect(),
    };
    Ok(Html(page.render()?))
}

/// Eastern times like `Tuesday, December 29, 9:00 AM`.
fn eastern_time(at: &OffsetDateTime) -> String {
    to_eastern(*at)
        .format(format_description!(
            "[weekday], [month repr:long] [day padding:none], [hour repr:12 padding:none]:[minute] [period]"
        ))
        .unwrap_or_else(|_| at.to_string())
}

#[cfg(test)]
mod tests {
    use crate::web::tests::salary_fixture::{admin_state, page_text, upload_form};
    use axum::http::StatusCode;

    #[tokio::test]
    async fn week_lists_only_unmatched_players() {
        let state = admin_state().await;
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);

        let response = state
            .server
            .get("/nfl-data-admin/salary-imports/2025001")
            .await;
        response.assert_status_ok();
        let page = page_text(&response);
        assert!(page.contains("Week 1 2025 regular season"), "{page}");
        assert!(page.contains("Players 4 Unmatched 2"), "{page}");
        response.assert_text_contains("Mystery Receiver");
        response.assert_text_contains("/nfl-data-admin/salary-imports/2025001/players/999");
        assert!(!response.text().contains("Josh Allen"));
    }

    #[tokio::test]
    async fn week_rejects_invalid_encoded_week() {
        let state = admin_state().await;
        state
            .server
            .get("/nfl-data-admin/salary-imports/2025201")
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
}
