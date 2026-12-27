use crate::tests::factories::{LeagueOptions, TeamOptions};
use crate::tests::utils::{attr_before, form_body, href_before};
use crate::tests::{TestApp, factories};
use http::StatusCode;

#[tokio::test]
async fn commissioner_renames_the_league_from_the_more_menu() {
    let app = TestApp::new().await;
    let gen_league = factories::league(
        &app.pool,
        LeagueOptions {
            name: Some("Sunday Funday".into()),
            ..Default::default()
        },
    )
    .await;
    app.login_as(&gen_league.commish).await;

    let standings = app.get("/standings").await.text();
    let settings_href = href_before(&standings, "League Settings");
    let settings = app.get(&settings_href).await;
    settings.assert_status_ok();
    let body = settings.text();
    assert!(body.contains(r#"value="Sunday Funday""#), "prefill: {body}");
    let action = attr_before(&body, "action", "hx-post=");

    let rejected = app.post(&action, &form_body(&[("name", "★Champs★")])).await;
    rejected.assert_status_ok();
    let body = rejected.text();
    assert!(body.contains("invalid characters"), "error: {body}");

    let saved = app
        .post(&action, &form_body(&[("name", "  Backyard   Bowl ")]))
        .await;
    saved.assert_status(StatusCode::SEE_OTHER);
    assert_eq!(saved.header("location"), settings_href);

    let standings = app.get("/standings").await.text();
    assert!(standings.contains("Backyard Bowl"), "renamed: {standings}");
    assert!(!standings.contains("Sunday Funday"), "old: {standings}");
}

#[tokio::test]
async fn other_members_cannot_open_or_save_league_settings() {
    let app = TestApp::new().await;
    let gen_league = factories::league(
        &app.pool,
        LeagueOptions {
            name: Some("Sunday Funday".into()),
            ..Default::default()
        },
    )
    .await;
    let member = factories::team(
        &app.pool,
        TeamOptions {
            league: Some(gen_league.league),
            ..Default::default()
        },
    )
    .await;
    app.login_as(&member.owner).await;

    app.get("/leagues/settings")
        .await
        .assert_status(StatusCode::FORBIDDEN);
    app.post(
        "/leagues/settings",
        &form_body(&[("name", "Backyard Bowl")]),
    )
    .await
    .assert_status(StatusCode::FORBIDDEN);

    let standings = app.get("/standings").await.text();
    assert!(
        standings.contains("Sunday Funday"),
        "unchanged: {standings}"
    );
    assert!(!standings.contains("League Settings"), "link: {standings}");
}
