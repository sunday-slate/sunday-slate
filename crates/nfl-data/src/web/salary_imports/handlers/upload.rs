use super::notice::Notice;
use crate::salaries::{self, ImportOutcome};
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use nfl_model::{Season, SeasonWeek, Week};
use tracing::Instrument;

struct SalaryUpload {
    season_week: SeasonWeek,
    csv: Vec<u8>,
}

pub async fn upload(
    State(state): State<AdminState>,
    mp: Multipart,
) -> Result<Response, SalaryAdminError> {
    let SalaryUpload { season_week, csv } = read_upload(state.nfl.season(), mp).await?;
    let salaries = salaries::parse_fanduel_csv(&state.nfl.fanduel, season_week, &csv)
        .map_err(|e| SalaryAdminError::BadRequest(e.to_string()))?;
    // Spawned so a dropped request cannot stop an import after its save.
    let outcome = tokio::spawn(
        async move { state.nfl.import_salaries(season_week, &salaries).await }.in_current_span(),
    )
    .await??;

    let week = season_week.week.0;
    let week_href = format!("/nfl-data-admin/salary-imports/{}", season_week.encode());
    match outcome {
        ImportOutcome::Complete => Ok(Redirect::to(&week_href).into_response()),
        ImportOutcome::UnscheduledGame => Err(SalaryAdminError::BadRequest(
            "salary matchup does not exist in the requested season week".into(),
        )),
        ImportOutcome::LinkingFailed => Notice {
            heading: "Import incomplete",
            message: format!(
                "The week {week} salaries are saved, but linking the players to their NFL records failed. Import the same file for week {week} again to finish."
            ),
            link_href: "/nfl-data-admin/salary-imports".to_owned(),
            link_label: "Import again",
        }
        .respond(StatusCode::INTERNAL_SERVER_ERROR),
        ImportOutcome::PublicationFailed => Notice {
            heading: "Saved, not shown yet",
            message: format!(
                "The week {week} salaries are saved, but the site could not show them yet. They will show up after the next data sync."
            ),
            link_href: week_href,
            link_label: "Go to the week",
        }
        .respond(StatusCode::ACCEPTED),
    }
}

/// Parse the import form into a season week and the FanDuel CSV body.
///
/// The form posts only the absolute `week` and the `csv`; the season is the admin's configured
/// season. Week 1–18 is regular season and 19–22 postseason; every other week is rejected.
async fn read_upload(season: Season, mut mp: Multipart) -> Result<SalaryUpload, SalaryAdminError> {
    let mut week = None;
    let mut csv = None;
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| SalaryAdminError::BadRequest(e.to_string()))?
    {
        match field.name().unwrap_or_default() {
            "week" => {
                week = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| SalaryAdminError::BadRequest(e.to_string()))?,
                )
            }
            "csv" => {
                let filename = field.file_name().map(str::to_owned);
                let content_type = field.content_type().map(str::to_owned);
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| SalaryAdminError::BadRequest(e.to_string()))?
                    .to_vec();
                tracing::debug!(
                    target: "sunday_slate::http_input",
                    filename = ?filename,
                    content_type = ?content_type,
                    bytes = bytes.len(),
                    "salary csv upload"
                );
                csv = Some(bytes);
            }
            _ => {}
        }
    }
    let season_week = week
        .and_then(|v| v.parse::<u8>().ok())
        .and_then(|week| SeasonWeek::new(season, Week(week)))
        .ok_or_else(|| SalaryAdminError::BadRequest("invalid or missing week".into()))?;
    let csv = csv
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| SalaryAdminError::BadRequest("missing csv file".into()))?;
    Ok(SalaryUpload { season_week, csv })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::web::tests::salary_fixture::{admin_slate_id, admin_state, upload_form};
    use axum::http::StatusCode;
    use axum_test::multipart::{MultipartForm, Part};
    use nfl_model::{DfsPosition, DfsPositionSlotType, NflPlayerId};

    #[tokio::test]
    async fn upload_uses_the_configured_season_and_posted_week() {
        let state = admin_state().await;
        let csv = r#""Id","Position","First Name","Nickname","Last Name","FPPG","Played","Salary","Game","Team","Opponent","Injury Indicator","Injury Details"
"1-100","QB","Josh","","Allen","0","0","8000","BUF@NYJ","BUF","NYJ","",""
"#;
        let form = MultipartForm::new().add_text("week", "1").add_part(
            "csv",
            Part::bytes(csv.as_bytes().to_vec()).file_name("salary.csv"),
        );
        let response = state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(form)
            .await;
        response.assert_status(StatusCode::SEE_OTHER);
        assert_eq!(
            response.header("location").to_str().unwrap(),
            "/nfl-data-admin/salary-imports/2025001"
        );
    }

    #[tokio::test]
    async fn upload_persists_the_players_other_ids_with_the_link() {
        let state = admin_state().await;
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);

        let links = crate::store::player_link::links_by_espn(state.nfl.store.reader())
            .await
            .unwrap();
        assert_eq!(
            links,
            HashMap::from([("3918298".to_owned(), "00-1".to_owned())]),
            "the import stored the matched player's identity link with its ESPN id"
        );
        let links = crate::store::player_link::links_by_sleeper(state.nfl.store.reader())
            .await
            .unwrap();
        assert_eq!(
            links,
            HashMap::from([("4984".to_owned(), NflPlayerId("00-1".into()))]),
            "and with his Sleeper id from the roster"
        );
    }

    #[tokio::test]
    async fn postseason_upload_redirects_to_the_complete_week() {
        let state = admin_state().await;
        state
            .nfl
            .import(
                &[],
                &[nfl_model::Game {
                    game_id: "2025_21_BUF_NYJ".into(),
                    season_week: nfl_model::SeasonWeek {
                        season: nfl_model::Season(2025),
                        week: nfl_model::Week(21),
                    },
                    kickoff: None,
                    home_team: "NYJ".parse().unwrap(),
                    away_team: "BUF".parse().unwrap(),
                    home_score: None,
                    away_score: None,
                }],
            )
            .await;
        let form = MultipartForm::new().add_text("week", "21").add_part(
            "csv",
            Part::bytes(
                crate::web::tests::salary_fixture::POST_CSV
                    .as_bytes()
                    .to_vec(),
            )
            .file_name("salary.csv"),
        );
        let response = state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(form)
            .await;
        response.assert_status(StatusCode::SEE_OTHER);
        assert_eq!(
            response.header("location").to_str().unwrap(),
            "/nfl-data-admin/salary-imports/2025121"
        );
        let page = state
            .server
            .get("/nfl-data-admin/salary-imports/2025121")
            .await;
        page.assert_text_contains("POST");
    }

    #[tokio::test]
    async fn upload_rejects_invalid_weeks_and_a_missing_csv() {
        let state = admin_state().await;
        for (field, value) in [
            ("week", None),
            ("week", Some("x")),
            ("week", Some("0")),
            ("week", Some("23")),
            ("csv", None),
            ("csv", Some("")),
        ] {
            let mut form = MultipartForm::new();
            for (name, default) in [("week", "1"), ("csv", "invalid csv")] {
                if let Some(v) = if name == field { value } else { Some(default) } {
                    form = if name == "csv" {
                        form.add_part(
                            name,
                            Part::bytes(v.as_bytes().to_vec()).file_name("salary.csv"),
                        )
                    } else {
                        form.add_text(name, v)
                    };
                }
            }
            state
                .server
                .post("/nfl-data-admin/salary-imports")
                .multipart(form)
                .await
                .assert_status(StatusCode::BAD_REQUEST);
        }
        assert!(
            crate::salaries::fanduel_weekly_summaries(&state.nfl.fanduel, &[])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn uploaded_salaries_publish_matched_players_before_the_response() {
        let state = admin_state().await;

        // Josh Allen auto-matches; the two receivers stay unmatched. The
        // handler rebuilds before responding, so no polling is involved.
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);

        let snapshot = state.nfl.snapshot();
        assert!(
            snapshot
                .player(&admin_slate_id(), &NflPlayerId("00-1".into()))
                .is_some_and(|player| player.name == "Josh Allen"),
            "the completed upload is visible immediately"
        );

        // The unmatched receivers published nothing.
        assert!(
            snapshot
                .salaried_players_for_position(
                    &admin_slate_id(),
                    &DfsPositionSlotType::Position(DfsPosition::Wr),
                )
                .is_empty()
        );
        assert!(
            snapshot
                .player(&admin_slate_id(), &NflPlayerId("00-roster-only".into()))
                .is_none()
        );
    }
}
