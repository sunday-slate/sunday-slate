//! Player detail page: slate price, game log, the picker's add and remove
//! button, and the links that reach it from lineups and live player cards.

use std::sync::Arc;

use nfl_data::slates::SlateId;
use nfl_data::{
    Game, LiveGamePhase, LiveGameSnapshot, NflData, Player, PlayerWeekStats, ScoreStatus, Season,
    SeasonWeek, TeamAbbr, TeamWeekStats, Week,
};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use time::macros::datetime;
use wiremock::MockServer;

use crate::tests::TestApp;
use crate::tests::factories::{self, GeneratedTeam, TeamOptions};
use crate::tests::nfl::mocked_nfl;
use crate::tests::utils::{href_before, text_after};
use crate::tests::{publish_slate, upload_slate};

const KICKOFF: OffsetDateTime = datetime!(2025-09-21 17:00 UTC);
const BEFORE_KICKOFF: OffsetDateTime = datetime!(2025-09-21 16:00 UTC);
const WEEK_OVER: OffsetDateTime = datetime!(2025-09-24 12:00 UTC);
const GAME_ID: &str = "2025_03_BUF_KC";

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
    let game = factories::game_at(GAME_ID, 3, KICKOFF);
    let seeded = seeded(pool, now, game, Week3::default()).await;
    (seeded.app, seeded.server, seeded.slate, seeded.entry_id)
}

struct Seeded {
    app: TestApp,
    server: MockServer,
    slate: SlateId,
    team: GeneratedTeam,
    entry_id: i64,
}

/// Week 3's official stats, which publish the slate's result.
#[derive(Default)]
struct Week3 {
    players: Vec<PlayerWeekStats>,
    teams: Vec<TeamWeekStats>,
}

async fn seeded(pool: &SqlitePool, now: OffsetDateTime, game: Game, week3_stats: Week3) -> Seeded {
    let (nfl, server) = mocked_nfl(Season(2025)).await;
    let app = TestApp::from_pool_with_nfl_at(pool.clone(), nfl, now).await;
    let team = factories::team(pool, TeamOptions::default()).await;
    let games = [game];
    let slate = publish_slate(&app, week3(), &games, &players()).await;
    let week = |week: u8, yards: i32| PlayerWeekStats {
        opponent: Some(TeamAbbr::BUF),
        ..factories::rb_stats("00-A", week, yards)
    };
    let mut stats = vec![
        week(2, 40),
        week(1, 100),
        factories::rb_stats("00-F2", 1, 90),
    ];
    stats.extend(week3_stats.players);
    app.nfl
        .seed_week_stats_for_test(Season(2025), &stats, &week3_stats.teams)
        .await
        .unwrap();
    // Seeding alone does not publish the week's official stats.
    upload_slate(&app, week3(), &games, &players()).await;
    let entry_id = factories::full_entry(pool, slate, team.team.id, "00-A").await;
    app.login_as(&team.owner).await;
    Seeded {
        app,
        server,
        slate,
        team,
        entry_id,
    }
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
async fn pregame_lineup_rows_link_to_player_pages(pool: SqlitePool) {
    let (app, _mock, slate, entry_id) = setup(&pool, BEFORE_KICKOFF).await;
    let editor_path = format!("/contests/{}/draft-entry", slate.0);
    let editor = app.get(&editor_path).await.text();
    let editor_link = format!(
        "href=\"/contests/{}/players/00-A?back={}&#38;slot=RB1\"",
        slate.0,
        urlencoding::encode(&editor_path)
    );
    assert_eq!(editor.matches(&editor_link).count(), 1, "{editor}");
    assert!(
        editor.contains("class=\"pick-row-link\""),
        "the whole lineup card links to the player page: {editor}"
    );

    let picker_path = format!("{editor_path}/RB1");
    let picker = app.get(&picker_path).await.text();
    for candidate in ["00-A", "00-X"] {
        let link = format!(
            "href=\"/contests/{}/players/{candidate}?back={}&#38;slot=RB1\"",
            slate.0,
            urlencoding::encode(&picker_path)
        );
        assert_eq!(
            picker.matches(&link).count(),
            1,
            "picked or not, {candidate} links once with its slot: {picker}"
        );
    }
    assert!(
        picker.contains("class=\"pick-row-link\""),
        "the whole card links to the player page: {picker}"
    );

    let entry_path = format!("/entries/{entry_id}");
    let preview = app.get(&entry_path).await.text();
    let lineup = text_after(&preview, "<div class=\"pick-list\">", "</main>");
    let rows: Vec<&str> = lineup.split("<div class=\"pick ").skip(1).collect();
    let (defense, players) = rows.split_last().expect("lineup rows");
    assert!(defense.contains("DST"), "{defense}");
    assert!(!defense.contains("<a "), "a DST has no page: {defense}");
    assert_eq!(players.len(), 8, "{preview}");
    assert!(defense.starts_with("pick-row\">"), "{defense}");
    for row in players {
        assert!(row.starts_with("pick-row pick-row--detail\">"), "{row}");
        assert_eq!(row.matches("<a ").count(), 1, "one link per row: {row}");
        assert!(row.contains("class=\"pick-row-link\""), "{row}");
    }
    assert_eq!(
        href_before(lineup, "aria-label=\"View Alpha Runner\""),
        format!(
            "/contests/{}/players/00-A?back={}",
            slate.0,
            urlencoding::encode(&entry_path)
        )
    );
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

/// Week 3 after its games are final: KC beat BUF 27–20 and Alpha Runner ran
/// for 120 yards (15.00). A rival's lineup drafted Extra Runner instead, and
/// another league's lineup does not count toward the drafted share.
async fn finished_week(pool: &SqlitePool) -> (TestApp, MockServer, SlateId) {
    let game = Game {
        away_score: Some(20),
        home_score: Some(27),
        ..factories::game_at(GAME_ID, 3, KICKOFF)
    };
    let defense = |team, opponent| TeamWeekStats {
        game_id: GAME_ID.into(),
        ..factories::scoreless_defense_stats(team, opponent, 3)
    };
    let week3_stats = Week3 {
        players: vec![
            PlayerWeekStats {
                opponent: Some(TeamAbbr::BUF),
                rushing_attempts: 18,
                ..factories::rb_stats("00-A", 3, 120)
            },
            PlayerWeekStats {
                team: TeamAbbr::BUF,
                opponent: Some(TeamAbbr::KC),
                ..factories::rb_stats("00-BUF", 3, 30)
            },
        ],
        teams: vec![defense("KC", "BUF"), defense("BUF", "KC")],
    };
    let seeded = seeded(pool, WEEK_OVER, game, week3_stats).await;
    let rival = factories::team(
        pool,
        TeamOptions {
            league: Some(seeded.team.league),
            ..TeamOptions::default()
        },
    )
    .await;
    factories::full_entry(pool, seeded.slate, rival.team.id, "00-X").await;
    let elsewhere = factories::team(pool, TeamOptions::default()).await;
    factories::full_entry(pool, seeded.slate, elsewhere.team.id, "00-A").await;
    (seeded.app, seeded.server, seeded.slate)
}

/// The Summary tab's top box.
async fn slate_box(app: &TestApp, slate: SlateId, player: &str) -> String {
    let body = app
        .get(&format!("/contests/{}/players/{player}", slate.0))
        .await
        .text();
    let (_, rest) = body.split_once("data-slate-week").expect("the slate box");
    let next = ["<h2", "aria-label=\"Game log\""]
        .into_iter()
        .filter_map(|marker| rest.find(marker))
        .min()
        .expect("the Game log tab follows");
    rest[..next].to_string()
}

#[sqlx::test]
async fn a_finished_week_shows_the_result_instead_of_the_outlook(pool: SqlitePool) {
    let (app, _mock, slate) = finished_week(&pool).await;

    let result = slate_box(&app, slate, "00-A").await;

    for shown in [
        "vs Buffalo Bills",
        "W 27–20",
        "15.00",
        "$5,000",
        "50.0%",
        "18 car, 120 yds",
    ] {
        assert!(result.contains(shown), "{shown}: {result}");
    }
    for removed in ["Per game", "Season rank", "allow", "expected score"] {
        assert!(!result.contains(removed), "{removed}: {result}");
    }
}

#[sqlx::test]
async fn a_player_who_did_not_play_shows_no_result(pool: SqlitePool) {
    let (app, _mock, slate) = finished_week(&pool).await;

    let result = slate_box(&app, slate, "00-X").await;

    assert!(
        result.contains("data-points>—<"),
        "a dash for points: {result}"
    );
    assert!(result.contains("50.0%"), "still drafted: {result}");
    assert!(!result.contains("0.00"), "no zeros for a result: {result}");
    assert!(!result.contains(" car"), "no stat line: {result}");
}

#[sqlx::test]
async fn games_in_progress_keep_the_outlook(pool: SqlitePool) {
    // The in-memory client follows the live feed; it runs the 2026 season.
    let kickoff = datetime!(2026-09-20 17:00 UTC);
    let week = SeasonWeek {
        season: Season(2026),
        week: Week(3),
    };
    let nfl = Arc::new(NflData::in_memory().await.unwrap());
    let app = TestApp::from_pool_with_nfl_at(pool.clone(), nfl, kickoff).await;
    let team = factories::team(&pool, TeamOptions::default()).await;
    let game = Game {
        season_week: week,
        ..factories::game_at("2026_03_BUF_KC", 3, kickoff)
    };
    let slate = publish_slate(&app, week, std::slice::from_ref(&game), &players()).await;
    app.login_as(&team.owner).await;
    app.nfl.apply_live_box_score_for_test(LiveGameSnapshot {
        game: NflData::live_game_for_test(&game).expect("fixture game has a Tank01 game id"),
        observed_at: kickoff,
        phase: LiveGamePhase::InProgress,
        period: Some("1".into()),
        clock: Some("10:00".into()),
        home_score: Some(7),
        away_score: Some(0),
        players: None,
        defenses: None,
    });
    assert_eq!(
        app.nfl.snapshot().score_status(&slate, kickoff),
        ScoreStatus::Live
    );

    let outlook = slate_box(&app, slate, "00-A").await;

    assert!(outlook.contains("Per game"), "{outlook}");
    assert!(outlook.contains("Season rank"), "{outlook}");
    assert!(!outlook.contains("Drafted"), "{outlook}");
}
