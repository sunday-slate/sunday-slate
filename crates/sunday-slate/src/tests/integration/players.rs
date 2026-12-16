//! Player detail page: slate price, game log, the picker's add and remove
//! button, and the links that reach it from lineups and live player cards.

use nfl_data::slates::SlateId;
use nfl_data::{Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, Week};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use time::macros::datetime;
use wiremock::MockServer;

use crate::tests::TestApp;
use crate::tests::factories::{self, TeamOptions};
use crate::tests::nfl::mocked_nfl;
use crate::tests::publish_slate;

const KICKOFF: OffsetDateTime = datetime!(2025-09-21 17:00 UTC);
const BEFORE_KICKOFF: OffsetDateTime = datetime!(2025-09-21 16:00 UTC);

fn week3() -> SeasonWeek {
    SeasonWeek {
        season: Season(2025),
        week: Week(3),
    }
}

fn players() -> Vec<Player> {
    let named = |gsis: &str, name: &str, position: &str| Player {
        position: Some(position.into()),
        ..factories::player(gsis, name)
    };
    vec![
        named("00-A", "Alpha Runner", "RB"),
        named("00-F1", "Filler Player1", "QB"),
        named("00-F2", "Filler Player2", "RB"),
        named("00-F3", "Filler Player3", "WR"),
        named("00-F4", "Filler Player4", "WR"),
        named("00-F5", "Filler Player5", "WR"),
        named("00-F6", "Filler Player6", "TE"),
        named("00-F7", "Filler Player7", "RB"),
        named("00-X", "Extra Runner", "RB"),
    ]
}

/// A week-3 slate with an entry for the signed-in team, and two played weeks
/// for "Alpha Runner": 100 rushing yards (13.00 with the bonus), then 40 (4.00).
/// The returned mock keeps the nflverse mocks alive for the test.
async fn setup(pool: &SqlitePool, now: OffsetDateTime) -> (TestApp, MockServer, SlateId, i64) {
    let (nfl, server) = mocked_nfl(Season(2025)).await;
    let app = TestApp::from_pool_with_nfl_at(pool.clone(), nfl, now).await;
    let team = factories::team(pool, TeamOptions::default()).await;
    let game = factories::game_at("2025_03_BUF_KC", 3, KICKOFF);
    let slate = publish_slate(&app, week3(), &[game], &players()).await;
    let week = |week: u8, yards: i32| PlayerWeekStats {
        opponent: Some(TeamAbbr::BUF),
        ..factories::rb_stats("00-A", week, yards)
    };
    app.nfl
        .seed_week_stats_for_test(
            Season(2025),
            &[
                week(2, 40),
                week(1, 100),
                factories::rb_stats("00-F2", 1, 90),
            ],
            &[],
        )
        .await
        .unwrap();
    let entry_id = factories::full_entry(pool, slate, team.team.id, "00-A").await;
    app.login_as(&team.owner).await;
    (app, server, slate, entry_id)
}

#[sqlx::test]
async fn shows_the_slate_price_and_the_newest_game_first(pool: SqlitePool) {
    let (app, _mock, slate, _entry) = setup(&pool, BEFORE_KICKOFF).await;

    let resp = app
        .get(&format!(
            "/contests/{}/players/00-A?back=%2Fcontests%2F{}%2Fdraft-entry",
            slate.0, slate.0
        ))
        .await;

    resp.assert_status_ok();
    let body = resp.text();
    assert!(body.contains("Alpha Runner"), "{body}");
    assert!(body.contains("RB · Kansas City Chiefs"), "{body}");
    assert!(body.contains("$5,000"), "the slate salary: {body}");
    assert!(
        body.contains("Bills allow 8.5 a game to RBs"),
        "13 then 4: {body}"
    );
    let (_, log) = body.split_once("data-game-log").expect("game log");
    let week_one = log.find("Wk 1").expect("week 1 row");
    let week_two = log.find("Wk 2").expect("week 2 row");
    assert!(week_two < week_one, "newest first: {log}");
    assert!(log.contains("13.00") && log.contains("4.00"), "{log}");
    assert!(log.contains("100 yds"), "the week's stat line: {log}");
    assert!(
        !body.contains("Add to lineup"),
        "only a picker says which slot to fill: {body}"
    );
    assert!(
        body.contains(&format!("href=\"/contests/{}/draft-entry\"", slate.0)),
        "closes back to where it was opened: {body}"
    );
}

#[sqlx::test]
async fn opened_from_a_picker_it_adds_or_removes_the_player(pool: SqlitePool) {
    let (app, _mock, slate, _entry) = setup(&pool, BEFORE_KICKOFF).await;
    // Opening the editor seeds the draft from the saved entry.
    app.get(&format!("/contests/{}/draft-entry", slate.0)).await;
    let page = async |player: &str, slot: &str| {
        let picker = format!("/contests/{}/draft-entry/{slot}", slate.0);
        let back = urlencoding::encode(&picker);
        app.get(&format!(
            "/contests/{}/players/{player}?back={back}&slot={slot}",
            slate.0
        ))
        .await
        .text()
    };
    let action = |path: &str| format!("action=\"/contests/{}/draft-entry/{path}\"", slate.0);

    let picked = page("00-A", "RB1").await;
    assert!(picked.contains(&action("RB1/clear")), "{picked}");
    let unpicked = page("00-X", "RB1").await;
    assert!(unpicked.contains(&action("RB1")), "{unpicked}");
    assert!(
        unpicked.contains("name=\"value\" value=\"00-X\""),
        "{unpicked}"
    );
    app.post(
        &format!("/contests/{}/draft-entry/RB1", slate.0),
        "value=00-X",
    )
    .await;
    let added = page("00-X", "RB1").await;
    assert!(added.contains("Remove from lineup"), "{added}");
    let wrong_position = page("00-X", "QB").await;
    assert!(
        !wrong_position.contains("Add to lineup"),
        "{wrong_position}"
    );
}

#[sqlx::test]
async fn unknown_players_and_slates_are_not_found(pool: SqlitePool) {
    let (app, _mock, slate, _entry) = setup(&pool, BEFORE_KICKOFF).await;

    app.get(&format!("/contests/{}/players/00-NOBODY", slate.0))
        .await
        .assert_status_not_found();
    app.get("/contests/1/players/00-A")
        .await
        .assert_status_not_found();
}

#[sqlx::test]
async fn pregame_lineup_pages_link_player_names(pool: SqlitePool) {
    let (app, _mock, slate, entry_id) = setup(&pool, BEFORE_KICKOFF).await;
    let href = |back: &str| {
        format!(
            "href=\"/contests/{}/players/00-A?back={}\"",
            slate.0,
            urlencoding::encode(back)
        )
    };

    let editor_path = format!("/contests/{}/draft-entry", slate.0);
    let editor = app.get(&editor_path).await.text();
    let editor_link = format!(
        "href=\"/contests/{}/players/00-A?back={}&#38;slot=RB1\"",
        slate.0,
        urlencoding::encode(&editor_path)
    );
    assert!(editor.contains(&editor_link), "{editor}");
    assert!(
        editor.contains("class=\"pick-row-link\""),
        "the whole lineup card links to the player page: {editor}"
    );
    assert!(
        !editor.contains("pick-name-link"),
        "the lineup no longer links only the name: {editor}"
    );

    let picker_path = format!("{editor_path}/RB1");
    let picker = app.get(&picker_path).await.text();
    for candidate in ["00-A", "00-X"] {
        let link = format!(
            "href=\"/contests/{}/players/{candidate}?back={}&#38;slot=RB1\"",
            slate.0,
            urlencoding::encode(&picker_path)
        );
        assert!(
            picker.contains(&link),
            "picked or not, {candidate} links with its slot: {picker}"
        );
    }
    assert!(
        picker.contains("class=\"pick-row-link\""),
        "the whole card links to the player page: {picker}"
    );
    assert!(
        !picker.contains("pick-name-link"),
        "the picker no longer links only the name: {picker}"
    );

    let entry_path = format!("/entries/{entry_id}");
    let preview = app.get(&entry_path).await.text();
    assert!(preview.contains(&href(&entry_path)), "{preview}");
}

#[sqlx::test]
async fn live_scoring_links_players_only_from_the_expanded_card(pool: SqlitePool) {
    let (app, _mock, slate, entry_id) = setup(&pool, KICKOFF).await;
    sqlx::query("UPDATE entry_slots SET gsis_player_id = '00-NOBODY' WHERE roster_slot = 'FLEX'")
        .execute(&pool)
        .await
        .unwrap();
    let entry_path = format!("/entries/{entry_id}");

    let scored = app.get(&entry_path).await;

    scored.assert_status_ok();
    let body = scored.text();
    let cards: Vec<&str> = body.split("<details name=\"pick\"").skip(1).collect();
    let (defense, players) = cards.split_last().expect("lineup cards");
    assert!(defense.contains("DST"), "{defense}");
    assert!(
        !defense.contains("/players/"),
        "a DST has no page: {defense}"
    );
    let back = urlencoding::encode(&entry_path);
    // Slot order: QB, RB1, RB2, WR1-3, TE, then the FLEX nobody knows.
    let lineup = ["00-F1", "00-A", "00-F2", "00-F3", "00-F4", "00-F5", "00-F6"];
    let expected = lineup.map(Some).into_iter().chain([None]);
    assert_eq!(players.len(), 8, "{body}");
    for (card, player) in players.iter().zip(expected) {
        let (summary, panel) = card.split_once("</summary>").expect("card summary");
        assert!(!summary.contains("/players/"), "tapping expands: {summary}");
        let links = panel.matches("Player details").count();
        match player {
            Some(player) => {
                let href = format!("/contests/{}/players/{player}?back={back}", slate.0);
                assert_eq!(links, 1, "{panel}");
                assert!(panel.contains(&format!("href=\"{href}\"")), "{panel}");
            }
            None => assert_eq!(links, 0, "a player nobody knows has no page: {panel}"),
        }
    }
}
