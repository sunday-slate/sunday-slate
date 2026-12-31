use super::notice::Notice;
use crate::salaries::LinkOutcome;
use crate::web::AdminState;
use crate::web::salary_imports::SalaryAdminError;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use nfl_model::NflPlayerId;
use serde::Deserialize;
use tracing::Instrument;

#[derive(Deserialize)]
pub struct ResolveForm {
    gsis_player_id: String,
}

pub async fn resolve(
    State(state): State<AdminState>,
    Path((encoded, fd_player_id)): Path<(u32, u32)>,
    axum::Form(form): axum::Form<ResolveForm>,
) -> Result<Response, SalaryAdminError> {
    let season_week = super::route_week(&state, encoded)?;
    let gsis_player_id = NflPlayerId(form.gsis_player_id);
    // Spawned so a dropped request cannot stop a link after its save.
    let outcome = tokio::spawn(
        async move {
            state
                .nfl
                .link_player(season_week, fd_player_id, &gsis_player_id)
                .await
        }
        .in_current_span(),
    )
    .await??;

    let week_href = format!("/nfl-data-admin/salary-imports/{encoded}");
    let (status, heading, message) = match outcome {
        LinkOutcome::Linked => return Ok(Redirect::to(&week_href).into_response()),
        LinkOutcome::UnknownPlayer(message) => {
            return Err(SalaryAdminError::BadRequest(message.into()));
        }
        LinkOutcome::PublicationFailed => (
            StatusCode::ACCEPTED,
            "Linked, not shown yet",
            "The link is saved, but the site could not show it yet. It will show up after the next data sync.".to_owned(),
        ),
        LinkOutcome::AlreadyLinked(message) => (
            StatusCode::CONFLICT,
            "Player not linked",
            format!("{message} Nothing was changed."),
        ),
    };
    Notice {
        heading,
        message,
        link_href: week_href,
        link_label: "Back to the week",
    }
    .respond(status)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::store::player_link;
    use crate::web::tests::salary_fixture::{admin_slate_id, admin_state, upload_form};
    use axum::http::StatusCode;
    use nfl_model::{DfsPosition, DfsPositionSlotType, NflPlayerId};

    #[tokio::test]
    async fn resolve_rejects_unknown_players() {
        let state = admin_state().await;
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);
        state
            .server
            .post("/nfl-data-admin/salary-imports/2025001/players/999/resolve")
            .form(&[("gsis_player_id", "not-a-player")])
            .await
            .assert_status(StatusCode::BAD_REQUEST);
        state
            .server
            .post("/nfl-data-admin/salary-imports/2025001/players/404/resolve")
            .form(&[("gsis_player_id", "00-1")])
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn resolve_creates_crosswalk_and_confirms_link() {
        let state = admin_state().await;
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);

        let response = state
            .server
            .post("/nfl-data-admin/salary-imports/2025001/players/999/resolve")
            .form(&[("gsis_player_id", "00-roster-only")])
            .await;
        response.assert_status(StatusCode::SEE_OTHER);
        assert_eq!(
            response.header("location"),
            "/nfl-data-admin/salary-imports/2025001"
        );
        let links = player_link::links(state.nfl.store.reader()).await.unwrap();
        assert_eq!(links.get(&999).map(String::as_str), Some("00-roster-only"));
        assert_eq!(
            player_link::links_by_espn(state.nfl.store.reader())
                .await
                .unwrap(),
            HashMap::from([("3918298".to_owned(), "00-1".to_owned())]),
            "a roster-only identity has no cached player ESPN id to store"
        );
        assert_eq!(
            player_link::links_by_sleeper(state.nfl.store.reader())
                .await
                .unwrap()
                .get("9001"),
            Some(&nfl_model::NflPlayerId("00-roster-only".into())),
            "the roster has the Sleeper id"
        );
        let overview = crate::web::salary_imports::salary_week_overview(
            &crate::web::AdminState {
                nfl: std::sync::Arc::clone(&state.nfl),
            },
            nfl_model::SeasonWeek {
                season: nfl_model::Season(2025),
                week: nfl_model::Week(1),
            },
        )
        .await
        .unwrap();
        assert_eq!(overview.unmatched.len(), 1);
        assert_eq!(overview.unmatched[0].player.as_ref().unwrap().id, 888);
        let page = state
            .server
            .get("/nfl-data-admin/salary-imports/2025001")
            .await;
        page.assert_text_contains("Second Receiver");
        assert!(!page.text().contains("All player IDs are resolved"));
    }

    #[tokio::test]
    async fn manual_resolution_carries_the_cached_espn_id() {
        let state = admin_state().await;
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);

        state
            .server
            .post("/nfl-data-admin/salary-imports/2025001/players/999/resolve")
            .form(&[("gsis_player_id", "00-avery")])
            .await
            .assert_status(StatusCode::SEE_OTHER);
        let espn = player_link::links_by_espn(state.nfl.store.reader())
            .await
            .unwrap();
        assert_eq!(
            espn,
            HashMap::from([
                ("3918298".to_owned(), "00-1".to_owned()),
                ("1111111".to_owned(), "00-avery".to_owned()),
            ]),
            "the selected player's cached ESPN id was saved with the manual link"
        );
    }

    #[tokio::test]
    async fn resolving_publishes_the_linked_player_before_the_response() {
        let state = admin_state().await;

        // Upload first: Josh Allen auto-matches and publishes.
        state
            .server
            .post("/nfl-data-admin/salary-imports")
            .multipart(upload_form())
            .await
            .assert_status(StatusCode::SEE_OTHER);
        assert!(
            state
                .nfl
                .snapshot()
                .player(&admin_slate_id(), &NflPlayerId("00-1".into()))
                .is_some_and(|player| player.name == "Josh Allen")
        );

        // Manual resolution persists the link and republishes once.
        state
            .server
            .post("/nfl-data-admin/salary-imports/2025001/players/999/resolve")
            .form(&[("gsis_player_id", "00-roster-only")])
            .await
            .assert_status(StatusCode::SEE_OTHER);
        let snapshot = state.nfl.snapshot();
        assert!(
            snapshot
                .player(&admin_slate_id(), &NflPlayerId("00-roster-only".into()))
                .is_some_and(|player| player.name == "Roster Receiver"),
            "the completed resolution is visible immediately"
        );

        // Second Receiver (888) is still unmatched, so the WR bucket holds
        // only the resolved player.
        let wr = snapshot.salaried_players_for_position(
            &admin_slate_id(),
            &DfsPositionSlotType::Position(DfsPosition::Wr),
        );
        assert_eq!(
            wr.iter()
                .map(|player| player.name.as_str())
                .collect::<Vec<_>>(),
            ["Roster Receiver"],
            "the still-unmatched row published nothing"
        );
    }
}
