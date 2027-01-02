use std::time::Duration;

use axum::http::StatusCode;
use nfl_model::NflPlayerId;

use super::salary_fixture::{
    AdminFixture, DASHBOARD_CSV, REPRESENTATIVE_CSV, admin_slate_id, admin_state,
    import_representative_slate, page_text, salary_upload_form, upload_form,
};
use crate::NflData;
use crate::store::player_link;
use crate::test::test_support::{execute, poll_until};

const UPLOAD: &str = "/nfl-data-admin/salary-imports";

async fn refuse_new_links(nfl: &NflData) {
    execute(
        nfl,
        "CREATE TRIGGER refuse_links BEFORE INSERT ON player_links
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .await;
}

async fn import_week(state: &AdminFixture) {
    state
        .server
        .post(UPLOAD)
        .multipart(upload_form())
        .await
        .assert_status(StatusCode::SEE_OTHER);
}

fn shows(nfl: &NflData, gsis_player_id: &str) -> bool {
    nfl.snapshot()
        .player(&admin_slate_id(), &NflPlayerId(gsis_player_id.into()))
        .is_some()
}

async fn resolve(
    state: &AdminFixture,
    fd_player_id: u32,
    gsis_player_id: &str,
) -> axum_test::TestResponse {
    state
        .server
        .post(&format!("{UPLOAD}/2025001/players/{fd_player_id}/resolve"))
        .form(&[("gsis_player_id", gsis_player_id)])
        .await
}

async fn drop_once_saved(request: impl Future, mut saved: impl AsyncFnMut() -> bool) {
    let mut request = std::pin::pin!(request);
    poll_until("the change is saved", async || {
        let pending = tokio::time::timeout(Duration::from_millis(5), &mut request).await;
        assert!(pending.is_err(), "the request is held after its save");
        saved().await
    })
    .await;
}

fn regular_week_2025(week: u8) -> nfl_model::SeasonWeek {
    nfl_model::SeasonWeek {
        season: nfl_model::Season(2025),
        week: nfl_model::Week(week),
    }
}

#[tokio::test]
async fn import_rejects_unscheduled_matchup_without_poisoning_corrected_upload() {
    let state = admin_state().await;
    import_representative_slate(&state.nfl).await;
    let week1 = regular_week_2025(1);

    let incorrect_csv = REPRESENTATIVE_CSV.replacen("BUF@NYJ,BUF,NYJ", "BUF@MIA,BUF,MIA", 1);
    state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(salary_upload_form(1, &incorrect_csv))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert!(
        state
            .nfl
            .fanduel
            .salaried_players_for(week1)
            .await
            .unwrap()
            .is_empty(),
        "the rejected upload must not persist partial rows"
    );

    let corrected = state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(salary_upload_form(1, REPRESENTATIVE_CSV))
        .await;
    corrected.assert_status(StatusCode::SEE_OTHER);
    assert_eq!(
        corrected.header("location").to_str().unwrap(),
        "/nfl-data-admin/salary-imports/2025001"
    );
    assert_eq!(
        state
            .nfl
            .fanduel
            .salaried_players_for(week1)
            .await
            .unwrap()
            .len(),
        4
    );
    let links = player_link::links(state.nfl.store.reader()).await.unwrap();
    assert_eq!(links.get(&62239).map(String::as_str), Some("00-1"));
    assert_eq!(links.get(&80796).map(String::as_str), Some("00-2"));
    assert!(
        !links.contains_key(&99999),
        "the unmatched fd id stays unlinked"
    );

    let week1_page = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001")
        .await;
    assert!(page_text(&week1_page).contains("Players 4 Unmatched 1"));
    week1_page.assert_text_contains("Rookie Wideout");

    state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(salary_upload_form(1, REPRESENTATIVE_CSV))
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert_eq!(
        state
            .nfl
            .fanduel
            .salaried_players_for(week1)
            .await
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        player_link::links(state.nfl.store.reader()).await.unwrap(),
        links,
        "the repeated upload keeps the same source rows and links"
    );
}

#[tokio::test]
async fn link_applies_globally_without_reimport_and_price_updates_flow_through() {
    let state = admin_state().await;
    import_representative_slate(&state.nfl).await;
    let week2 = regular_week_2025(2);

    let week2_csv = REPRESENTATIVE_CSV.replacen("BUF@NYJ,BUF,NYJ", "BUF@MIA,BUF,MIA", 1);
    state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(salary_upload_form(2, &week2_csv))
        .await
        .assert_status(StatusCode::SEE_OTHER);

    state
        .server
        .post("/nfl-data-admin/salary-imports/2025002/players/62239/resolve")
        .form(&[("gsis_player_id", "00-1")])
        .await
        .assert_status(StatusCode::SEE_OTHER);

    state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(salary_upload_form(1, REPRESENTATIVE_CSV))
        .await
        .assert_status(StatusCode::SEE_OTHER);

    let week1_page = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001")
        .await;
    assert!(page_text(&week1_page).contains("Players 4 Unmatched 1"));
    week1_page.assert_text_contains("Rookie Wideout");
    assert!(
        !week1_page.text().contains("Josh Allen"),
        "the persisted link resolves Josh Allen without re-importing"
    );

    let mut updated = state.nfl.fanduel.salaried_players_for(week2).await.unwrap();
    for row in &mut updated {
        if row.player.as_ref().is_some_and(|p| p.id == 62239) {
            row.salary = 9000;
        }
    }
    crate::salaries::save_fanduel_salaries(&state.nfl.fanduel, &updated)
        .await
        .unwrap();

    let priced = state.nfl.fanduel.salaried_players_for(week2).await.unwrap();
    assert_eq!(priced.len(), 4);
    assert_eq!(
        priced
            .iter()
            .find(|row| row.player.as_ref().is_some_and(|p| p.id == 62239))
            .expect("Josh Allen source row")
            .salary,
        9000,
        "the salary bump flows through the source rows"
    );
    let links = player_link::links(state.nfl.store.reader()).await.unwrap();
    assert_eq!(links.get(&62239).map(String::as_str), Some("00-1"));
}

#[tokio::test]
async fn an_import_dropped_right_after_the_save_still_links_and_publishes() {
    let state = admin_state().await;
    // Holding the write lock stops the import between its save and its links.
    let store = sqlx::SqlitePool::connect(&state.nfl.config.database_url)
        .await
        .unwrap();
    let held = store.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let request = state.server.post(UPLOAD).multipart(upload_form());
    drop_once_saved(request.into_future(), async || {
        !state
            .nfl
            .fanduel
            .salaried_players_for(regular_week_2025(1))
            .await
            .unwrap()
            .is_empty()
    })
    .await;
    held.rollback().await.unwrap();

    poll_until("the import is published", async || {
        shows(&state.nfl, "00-1")
    })
    .await;
}

#[tokio::test]
async fn a_link_dropped_right_after_the_save_is_still_published() {
    let state = admin_state().await;
    import_week(&state).await;
    let held = state.nfl.publication.lock().await;
    drop_once_saved(resolve(&state, 999, "00-roster-only"), async || {
        player_link::links(state.nfl.store.reader())
            .await
            .unwrap()
            .contains_key(&999)
    })
    .await;
    drop(held);

    poll_until("the link is published", async || {
        shows(&state.nfl, "00-roster-only")
    })
    .await;
}

#[tokio::test]
async fn failed_linking_is_reported_and_repaired_by_the_same_upload() {
    let state = admin_state().await;
    refuse_new_links(&state.nfl).await;

    let response = state.server.post(UPLOAD).multipart(upload_form()).await;
    response.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    response.assert_text_contains("Upload incomplete");
    response.assert_text_contains("Upload the week 1 salaries again");
    let week = state.server.get(&format!("{UPLOAD}/2025001")).await;
    assert!(page_text(&week).contains("Players 4 Unmatched 3"));

    execute(&state.nfl, "DROP TRIGGER refuse_links").await;
    import_week(&state).await;
    let week = state.server.get(&format!("{UPLOAD}/2025001")).await;
    assert!(page_text(&week).contains("Players 4 Unmatched 2"));
    assert!(shows(&state.nfl, "00-1"));
}

#[tokio::test]
async fn a_stored_game_that_left_the_schedule_does_not_disturb_linking() {
    let state = admin_state().await;
    let moved = DASHBOARD_CSV
        .replace("1-100", "1-101")
        .replace("NYJ", "MIA");
    let moved = crate::salaries::parse_fanduel_csv(
        &state.nfl.fanduel,
        regular_week_2025(1),
        moved.as_bytes(),
    )
    .unwrap();
    crate::salaries::save_fanduel_salaries(&state.nfl.fanduel, &moved)
        .await
        .unwrap();

    import_week(&state).await;
    assert_eq!(
        player_link::links(state.nfl.store.reader()).await.unwrap(),
        std::collections::HashMap::from([(100, "00-1".to_owned())])
    );
}

#[tokio::test]
async fn a_failed_save_stores_nothing_and_is_a_server_error() {
    let state = admin_state().await;
    let fanduel = sqlx::SqlitePool::connect(&state.nfl.config.fanduel_database_url)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER refuse_defenses BEFORE INSERT ON salaries WHEN NEW.position = 'DST'
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&fanduel)
    .await
    .unwrap();

    let response = state.server.post(UPLOAD).multipart(upload_form()).await;
    response.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    response.assert_text("Internal server error");
    assert!(
        state
            .nfl
            .fanduel
            .salaried_players_for(regular_week_2025(1))
            .await
            .unwrap()
            .is_empty(),
        "the rows before the failed one are rolled back"
    );
}

#[tokio::test]
async fn repeating_a_link_is_fine_and_publishes_what_failed_before() {
    let state = admin_state().await;
    import_week(&state).await;

    execute(&state.nfl, "ALTER TABLE slates RENAME TO slates_broken").await;
    let response = resolve(&state, 999, "00-roster-only").await;
    response.assert_status(StatusCode::ACCEPTED);
    response.assert_text_contains("Matched, not shown yet");
    assert!(!shows(&state.nfl, "00-roster-only"));

    execute(&state.nfl, "ALTER TABLE slates_broken RENAME TO slates").await;
    resolve(&state, 999, "00-roster-only")
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert!(shows(&state.nfl, "00-roster-only"));
}

#[tokio::test]
async fn a_conflicting_link_names_the_holder_and_changes_nothing() {
    let state = admin_state().await;
    import_week(&state).await;
    resolve(&state, 999, "00-roster-only")
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let links = player_link::links(state.nfl.store.reader()).await.unwrap();

    let nfl_player_taken = resolve(&state, 888, "00-roster-only").await;
    nfl_player_taken.assert_status(StatusCode::CONFLICT);
    nfl_player_taken.assert_text_contains(
        "Roster Receiver is already matched to the FanDuel player Mystery Receiver (ID 999).",
    );
    let fanduel_player_taken = resolve(&state, 999, "00-avery").await;
    fanduel_player_taken.assert_status(StatusCode::CONFLICT);
    fanduel_player_taken.assert_text_contains(
        "The FanDuel player Mystery Receiver (ID 999) is already matched to Roster Receiver.",
    );
    assert_eq!(
        player_link::links(state.nfl.store.reader()).await.unwrap(),
        links
    );
}

#[tokio::test]
async fn a_failed_link_save_is_a_server_error() {
    let state = admin_state().await;
    import_week(&state).await;
    refuse_new_links(&state.nfl).await;

    resolve(&state, 999, "00-roster-only")
        .await
        .assert_status(StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_player_matched_by_espn_id_only_can_be_linked_to_an_upload() {
    let state = admin_state().await;
    let matched_elsewhere = player_link::PlayerLink {
        fd_player_id: None,
        gsis_player_id: "00-roster-only".into(),
        espn_player_id: Some("77".into()),
    };
    player_link::save_links(&state.nfl.store, &[matched_elsewhere])
        .await
        .unwrap();
    import_week(&state).await;

    state
        .server
        .get(&format!("{UPLOAD}/2025001/players/999"))
        .await
        .assert_text_contains("Roster Receiver (WR)");
    resolve(&state, 999, "00-roster-only")
        .await
        .assert_status(StatusCode::SEE_OTHER);

    let links = player_link::links(state.nfl.store.reader()).await.unwrap();
    assert_eq!(links.get(&999).map(String::as_str), Some("00-roster-only"));
    let espn = player_link::links_by_espn(state.nfl.store.reader())
        .await
        .unwrap();
    assert_eq!(espn.get("77").map(String::as_str), Some("00-roster-only"));
}
