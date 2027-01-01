use crate::salaries::{ListedId, SavedMatches};
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use askama::Template;
use axum::extract::{Path, State};
use axum::response::Html;

struct SalaryRowView {
    player_id: ListedId,
    name: String,
    team: String,
    position: String,
    salary: u32,
}
struct WeekView {
    encoded: u32,
    season: u16,
    season_type: String,
    week: u8,
    salary_count: usize,
    unmatched: Vec<SalaryRowView>,
}
#[derive(Template)]
#[template(
    path = "admin/salary_imports/week.html",
    config = "src/web/askama.toml"
)]
struct WeekTemplate {
    overview: WeekView,
}
pub async fn week(
    State(state): State<AdminState>,
    Path(encoded): Path<u32>,
) -> Result<Html<String>, SalaryAdminError> {
    let season_week = super::route_week(&state, encoded)?;
    let salaries = state.nfl.week_salaries(season_week).await?;
    let matches = SavedMatches::load(&state.nfl.store).await?;
    let overview = WeekView {
        encoded,
        season: season_week.season.0,
        season_type: if season_week.postseason() {
            "POST"
        } else {
            "REG"
        }
        .to_owned(),
        week: season_week.week.0,
        salary_count: salaries.len(),
        unmatched: matches
            .unmatched(&salaries)
            .map(|(player, salary)| SalaryRowView {
                player_id: player.id.clone(),
                name: player.name.clone(),
                team: salary.team.as_str().to_owned(),
                position: String::from(salary.position),
                salary: salary.salary,
            })
            .collect(),
    };
    Ok(Html(WeekTemplate { overview }.render()?))
}

#[cfg(test)]
mod tests {
    use crate::web::tests::salary_fixture::{admin_state, upload_form};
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
        response.assert_text_contains("2025 · REG · week 1");
        response.assert_text_contains("4 source salaries · 2 unresolved");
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
