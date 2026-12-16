//! Contest details: route coverage for `GET /contests/{id}` through the HTTP
//! test harness.

use std::sync::Arc;

use axum::http::StatusCode;
use nfl_data::{Game, NflData, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, Week};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use time::macros::datetime;

use crate::tests::factories::{self, TeamOptions};
use crate::tests::utils::{attr_before, card_points, list_item_containing};
use crate::tests::{TestApp, publish_slate, upload_slate};

const WEEK: SeasonWeek = SeasonWeek {
    season: Season(2026),
    week: Week(1),
};

async fn app_at(pool: &SqlitePool, now: OffsetDateTime) -> TestApp {
    let nfl = Arc::new(NflData::in_memory().await.unwrap());
    TestApp::from_pool_with_nfl_at(pool.clone(), nfl, now).await
}

fn slate_game() -> Game {
    Game {
        season_week: WEEK,
        ..factories::game_at("2026_01_BUF_KC", 1, datetime!(2026-09-13 17:00 UTC))
    }
}

#[sqlx::test]
async fn contest_details_404s_unknown_and_non_numeric_ids(pool: SqlitePool) {
    let app = TestApp::from_pool(pool.clone()).await;
    let a = factories::team(&pool, TeamOptions::default()).await;
    app.login_as(&a.owner).await;
    app.get("/contests/999")
        .await
        .assert_status(StatusCode::NOT_FOUND);
    app.get("/contests/nope")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn contest_details_requires_login(pool: SqlitePool) {
    let app = TestApp::from_pool(pool.clone()).await;
    // A user must already exist, or the app's fresh-install gate redirects
    // everything to /setup instead of exercising `login_required`.
    factories::team(&pool, TeamOptions::default()).await;
    let resp = app.get("/contests/20260011").await;
    resp.assert_status(StatusCode::TEMPORARY_REDIRECT);
    assert!(
        resp.header("location")
            .to_str()
            .unwrap()
            .starts_with("/login"),
        "redirects to login"
    );
}

#[sqlx::test]
async fn players_tab_orders_official_scores_and_filters_by_position(pool: SqlitePool) {
    let app = app_at(&pool, datetime!(2026-09-16 12:00 UTC)).await;
    let team = factories::team(&pool, TeamOptions::default()).await;
    let games = [slate_game()];
    let players = [
        factories::player_at("00-A", "Alpha Runner", "RB"),
        factories::player_at("00-B", "Bravo Runner", "RB"),
        factories::player_at("00-C", "Charlie Passer", "QB"),
        factories::player_at("00-D", "Delta Benched", "WR"),
        factories::player_at("00-E", "Echo Runner", "RB"),
        factories::player_at("00-F", "Foxtrot Fumbler", "WR"),
    ];
    let rushing = |gsis, yards| PlayerWeekStats {
        season_week: WEEK,
        opponent: Some(TeamAbbr::BUF),
        ..factories::rb_stats(gsis, 1, yards)
    };
    let defense = |team, opponent| nfl_data::TeamWeekStats {
        season_week: WEEK,
        game_id: "2026_01_BUF_KC".into(),
        ..factories::scoreless_defense_stats(team, opponent, 1)
    };
    publish_slate(&app, WEEK, &games, &players).await;
    app.nfl
        .seed_week_stats_for_test(
            WEEK.season,
            &[
                rushing("00-B", 40),
                rushing("00-A", 90),
                rushing("00-E", 90),
                PlayerWeekStats {
                    fumbles_lost: 1,
                    ..rushing("00-F", 0)
                },
                PlayerWeekStats {
                    season_week: WEEK,
                    opponent: Some(TeamAbbr::BUF),
                    passing_yards: 250,
                    ..factories::player_stats("00-C", 1)
                },
                PlayerWeekStats {
                    team: TeamAbbr::BUF,
                    opponent: Some(TeamAbbr::KC),
                    ..rushing("00-BUF", 0)
                },
            ],
            &[
                defense("BUF", "KC"),
                nfl_data::TeamWeekStats {
                    sacks: 3,
                    ..defense("KC", "BUF")
                },
            ],
        )
        .await
        .unwrap();
    let slate = upload_slate(&app, WEEK, &games, &players).await;
    let rival = factories::team(&pool, TeamOptions::default()).await;
    factories::full_entry(&pool, slate, team.team.id, "00-A").await;
    factories::full_entry(&pool, slate, rival.team.id, "00-E").await;
    app.login_as(&team.owner).await;

    let contest = app.get(&format!("/contests/{}", slate.0)).await.text();
    let tab = format!("/contests/{}/players", slate.0);
    assert!(contest.contains(&format!("href=\"{tab}\"")), "{contest}");

    let all = app.get(&tab).await;
    all.assert_status_ok();
    let all = all.text();
    let drafted = |share: &str| format!(r#"<div class="pick-fact">{share}</div>"#);
    let at = |name: &str| all.find(name).unwrap_or_else(|| panic!("{name} in {all}"));
    assert!(at("Charlie Passer") < at("Alpha Runner"));
    assert!(at("Alpha Runner") < at("Bravo Runner"));
    let points = |html: &str, name: &str| card_points(list_item_containing(html, name));
    assert_eq!(points(&all, "Charlie Passer"), "10.00");
    assert!(
        !all.contains("Delta Benched"),
        "players on zero points are not listed: {all}"
    );
    assert_eq!(points(&all, "Foxtrot Fumbler"), "-2.00");

    let filtered = format!("{tab}?position=RB");
    let backs = app.get(&filtered).await.text();
    assert!(!backs.contains("Charlie Passer"), "{backs}");
    let alpha = list_item_containing(&backs, "Alpha Runner");
    assert_eq!(card_points(alpha), "9.00");
    assert!(
        alpha.contains("<span>90 RuY</span><b>9.00</b>") && alpha.contains(&drafted("100.0%")),
        "the card opens to the score breakdown and draft share: {alpha}"
    );
    assert!(
        list_item_containing(&backs, "Echo Runner").contains(&drafted("0.0%")),
        "another league's picks don't count as drafted"
    );
    let detail = format!(
        "/contests/{}/players/00-A?back={}",
        slate.0,
        urlencoding::encode(&filtered)
    );
    assert!(
        alpha.contains(&format!(r#"href="{detail}""#)),
        "the open card links to the player page, closing back to this filter: {alpha}"
    );
    let page = app.get(&detail).await.text();
    assert!(page.contains(&format!("href=\"{filtered}\"")), "{page}");

    let filter = attr_before(&all, "value", ">DEF</option>");
    let defenses = app.get(&filter).await.text();
    assert_eq!(defenses.matches("data-ranking-id=").count(), 1);
    assert_eq!(points(&defenses, "KC DST"), "3.00");
    assert!(
        !defenses.contains("Player details"),
        "a DST has no page: {defenses}"
    );

    app.get(&format!("{tab}?position=K"))
        .await
        .assert_status_not_found();
}

#[sqlx::test]
async fn players_tab_opens_at_kickoff(pool: SqlitePool) {
    let app = app_at(&pool, datetime!(2026-09-13 16:00 UTC)).await;
    let team = factories::team(&pool, TeamOptions::default()).await;
    let slate = publish_slate(&app, WEEK, &[slate_game()], &[]).await;
    app.login_as(&team.owner).await;

    let contest = format!("/contests/{}", slate.0);
    let tab = format!("{contest}/players");
    assert!(!app.get(&contest).await.text().contains(&tab));
    let response = app.get(&tab).await;
    response.assert_status(StatusCode::SEE_OTHER);
    assert_eq!(response.header("location"), contest.as_str());
}
