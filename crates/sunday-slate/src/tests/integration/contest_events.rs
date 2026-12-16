//! Authenticated contest SSE: one SlateId's score region updates, another's
//! subscription stays untouched.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nfl_data::{LiveGamePhase, LiveGameSnapshot, LivePlayerStats, NflData, TeamAbbr};
use time::macros::datetime;
use tower::ServiceExt;

use crate::tests::TestApp;
use crate::tests::factories::{self, TeamOptions};
use crate::tests::publish_slate;
use crate::tests::utils::{card_points, list_item_containing};

fn week(number: u8) -> nfl_data::SeasonWeek {
    nfl_data::SeasonWeek {
        season: nfl_data::Season(2026),
        week: nfl_data::Week(number),
    }
}

fn game(id: &str, week: nfl_data::SeasonWeek, kickoff: time::OffsetDateTime) -> nfl_data::Game {
    nfl_data::Game {
        game_id: id.into(),
        season_week: week,
        kickoff: Some(kickoff),
        home_team: TeamAbbr::KC,
        away_team: TeamAbbr::BUF,
        home_score: None,
        away_score: None,
    }
}

/// Read SSE data frames until the accumulated body contains `needle`.
async fn next_fragment(body: &mut Body, accumulated: &mut String, needle: &str) {
    for _ in 0..20 {
        let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
            .await
            .expect("SSE frame arrives")
            .expect("SSE body stays open")
            .expect("SSE frame is valid");
        if let Ok(data) = frame.into_data() {
            accumulated.push_str(&String::from_utf8_lossy(&data));
            if accumulated.contains(needle) {
                return;
            }
        }
    }
    panic!("no SSE fragment containing {needle}: {accumulated}");
}

/// Authenticate against `router` and return the session cookie header value.
async fn login(router: axum::Router, user_id: i64) -> String {
    let response = router
        .oneshot(
            Request::post(format!("/__test/login/{user_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("login request");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    response
        .headers()
        .get("set-cookie")
        .expect("login sets a session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// Q1 of `game`: Alpha Runner has 23.00 points and the KC defense a shutout.
fn box_score(game: &nfl_data::Game, observed_at: time::OffsetDateTime) -> LiveGameSnapshot {
    let live = NflData::live_game_for_test(game).expect("fixture game has a Tank01 game id");
    let stats = LivePlayerStats {
        espn_id: None,
        name: Some("Alpha Runner".into()),
        team: Some(TeamAbbr::KC),
        position: Some("RB".into()),
        opponent: Some(TeamAbbr::BUF),
        completions: 0,
        attempts: 0,
        passing_tds: 0,
        passing_interceptions: 0,
        rushing_attempts: 10,
        rushing_tds: 0,
        targets: 0,
        receptions: 0,
        receiving_tds: 0,
        fumbles_lost: 0,
        two_point_conversions: 0,
        special_teams_tds: 0,
        fumble_recovery_tds: 0,
        passing_yards: 0,
        rushing_yards: 100,
        receiving_yards: 0,
        // Tank01 sees 18 so far and 24 to come: 6 more on top of our 23.
        fantasy_points: Some(18.0),
        fantasy_points_projection: Some(24.0),
    };
    LiveGameSnapshot {
        game: live,
        observed_at,
        phase: LiveGamePhase::InProgress,
        period: Some("1".into()),
        clock: Some("10:00".into()),
        home_score: Some(7),
        away_score: Some(0),
        players: Some(vec![stats]),
        defenses: Some(vec![nfl_data::LiveTeamStats {
            team: TeamAbbr::KC,
            opponent: TeamAbbr::BUF,
            sacks: 0,
            interceptions: 0,
            fumble_recoveries: 0,
            safeties: 0,
            touchdowns: 0,
            blocked_kicks: 0,
            conversion_returns: 0,
            points_allowed: Some(0),
            dst_present: true,
            team_stats_present: true,
        }]),
    }
}

#[sqlx::test]
async fn score_region_updates_for_one_slate_and_not_another(pool: sqlx::SqlitePool) {
    let nfl = Arc::new(nfl_data::NflData::in_memory().await.unwrap());
    let now = datetime!(2026-09-13 18:00 UTC);
    let app = TestApp::from_pool_with_nfl_at(pool.clone(), nfl, now).await;
    let team = factories::team(&pool, TeamOptions::default()).await;

    // The live slate is the current one: the latest week, without official stats.
    let game1 = game("2026_01_BUF_KC", week(1), datetime!(2026-09-13 17:00 UTC));
    let game2 = game("2026_02_BUF_KC", week(2), datetime!(2026-09-13 17:00 UTC));
    let alpha = factories::player_at("00-A", "Alpha Runner", "RB");
    let other = publish_slate(&app, week(1), std::slice::from_ref(&game1), &[]).await;
    let slate = publish_slate(
        &app,
        week(2),
        std::slice::from_ref(&game2),
        std::slice::from_ref(&alpha),
    )
    .await;
    let entry_id = factories::full_entry(&pool, slate, team.team.id, "00-A").await;

    let (session_layer, sessions) = crate::sessions::layer_in_memory().await.unwrap();
    let mut state = app.state();
    state.sessions = sessions;

    let router = crate::router::build(state.clone(), session_layer);
    let cookie = login(router.clone(), team.owner.id).await;

    let events = |slate: nfl_data::slates::SlateId| {
        Request::get(format!(
            "/contests/{}/events?league_id={}",
            slate.0, team.league.id
        ))
        .header("cookie", cookie.clone())
        .body(Body::empty())
        .unwrap()
    };

    let first = router
        .clone()
        .oneshot(events(slate))
        .await
        .expect("first SSE response");
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(
        first.headers().get("content-type").unwrap(),
        "text/event-stream"
    );
    let mut first_body = first.into_body();
    let mut first_text = String::new();
    next_fragment(
        &mut first_body,
        &mut first_text,
        &format!("contest-{}-entries", slate.0),
    )
    .await;
    assert!(first_text.contains("<template data-rankings-snapshot="));
    assert!(first_text.contains(&format!("data-ranking-id=\"{entry_id}\"")));
    assert!(!first_text.contains("hx-swap-oob=\"innerHTML:#contest-"));
    assert!(
        first_text.contains(&format!("entry-{}-score", entry_id)),
        "initial fragment carries the score region: {first_text}"
    );
    assert!(
        !first_text.contains("23.00"),
        "no live score before the event: {first_text}"
    );

    let second = router
        .clone()
        .oneshot(events(other))
        .await
        .expect("second SSE response");
    assert_eq!(second.status(), StatusCode::OK);
    let mut second_body = second.into_body();
    let mut second_text = String::new();
    next_fragment(
        &mut second_body,
        &mut second_text,
        &format!("contest-{}-entries", other.0),
    )
    .await;

    let observed = state.now_eastern();
    let snapshot = box_score(&game2, observed);
    state.nfl.apply_live_box_score_for_test(snapshot.clone());

    let mut changed_text = String::new();
    next_fragment(&mut first_body, &mut changed_text, "23.00").await;
    let target = format!(
        "<template data-rankings-snapshot=\"contest-{}-entries\">",
        slate.0
    );
    let rankings = changed_text
        .split_once(&target)
        .and_then(|(_, rest)| rest.split_once("</template>"))
        .map(|(rankings, _)| rankings)
        .expect("changed event carries the subscribed contest's rankings snapshot");
    let row = list_item_containing(rankings, &format!("data-ranking-id=\"{entry_id}\""));
    assert!(row.contains("<span data-ranking-points>23.00</span>"));
    assert!(
        row.contains(">29.00</div>"),
        "the projection adds Tank01's rest of game to our points: {row}"
    );
    assert!(
        !row.contains("proj 29.00") && !row.contains("minutes-meter"),
        "no PROJ label or minutes meter: {row}"
    );
    assert!(!changed_text.contains("hx-swap-oob=\"innerHTML:#contest-"));

    let untouched = tokio::time::timeout(Duration::from_millis(400), second_body.frame()).await;
    assert!(
        untouched.is_err(),
        "the other SlateId's SSE subscription receives no frame"
    );

    // Unresolved picks hold a full game each; RB1 and the KC defense count
    // their game's 55 minutes left (Q1, 10:00).
    let lineup = crate::entries::store::by_id(state.db.reader(), crate::entries::EntryId(entry_id))
        .await
        .unwrap()
        .expect("entry")
        .lineup;
    let score = crate::live::score_lineup(&state.nfl.snapshot(), slate, &lineup, observed);
    assert_eq!(score.minutes_remaining, 7.0 * 60.0 + 2.0 * 55.0);

    let page = router
        .clone()
        .oneshot(
            Request::get(format!("/entries/{entry_id}"))
                .header("cookie", cookie.clone())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("entry page");
    let page = axum::body::to_bytes(page.into_body(), usize::MAX)
        .await
        .unwrap();
    let page = String::from_utf8_lossy(&page);
    assert!(
        page.contains(">29.00</div>"),
        "the entry summary shows the live projection: {page}"
    );
    assert!(
        !page.contains("m left") && !page.contains("proj 29.00"),
        "the entry summary has no minutes left or PROJ label: {page}"
    );
    let rb1_points = page
        .split_once(&format!("entry-{entry_id}-rb1-points"))
        .and_then(|(_, rest)| rest.split_once("</div>"))
        .map(|(points, _)| points)
        .expect("rb1 points region");
    assert!(
        rb1_points.contains("pick-pts-proj") && rb1_points.contains("19.00"),
        "the player projection sits under the actual score: {rb1_points}"
    );
    assert!(
        rb1_points.contains("pick-pts-meta"),
        "the projection and delta share one meta line: {rb1_points}"
    );

    // An unchanged box score renders the same fragment, so no frame is sent;
    // the next change still arrives.
    state.nfl.apply_live_box_score_for_test(snapshot.clone());
    let repeated = tokio::time::timeout(Duration::from_millis(400), first_body.frame()).await;
    assert!(repeated.is_err(), "an unchanged score sends no frame");
    let mut projected = snapshot.clone();
    if let Some(players) = projected.players.as_mut() {
        players[0].fantasy_points_projection = Some(26.0);
    }
    state.nfl.apply_live_box_score_for_test(projected);
    let mut projected_text = String::new();
    next_fragment(&mut first_body, &mut projected_text, ">31.00</div>").await;
    assert!(
        projected_text.contains("<span data-ranking-points>23.00</span>"),
        "a projection-only change sends a frame with the points unchanged"
    );
    let mut faster = snapshot;
    if let Some(players) = faster.players.as_mut() {
        players[0].rushing_yards = 150;
    }
    state.nfl.apply_live_box_score_for_test(faster);
    let mut next_text = String::new();
    next_fragment(&mut first_body, &mut next_text, "28.00").await;
}

#[sqlx::test]
async fn player_stream_filters_by_position_and_spaces_its_frames(pool: sqlx::SqlitePool) {
    let nfl = Arc::new(NflData::in_memory().await.unwrap());
    let now = datetime!(2026-09-13 18:00 UTC);
    let app = TestApp::from_pool_with_nfl_at(pool.clone(), nfl, now).await;
    let team = factories::team(&pool, TeamOptions::default()).await;
    let game = game("2026_01_BUF_KC", week(1), datetime!(2026-09-13 17:00 UTC));
    let slate = publish_slate(
        &app,
        week(1),
        std::slice::from_ref(&game),
        &[
            factories::player_at("00-A", "Alpha Runner", "RB"),
            factories::player_at("00-B", "Bravo Catcher", "WR"),
        ],
    )
    .await;

    let (session_layer, sessions) = crate::sessions::layer_in_memory().await.unwrap();
    let mut state = app.state();
    state.sessions = sessions;
    let mut snapshot = box_score(&game, state.now_eastern());
    if let Some(players) = snapshot.players.as_mut() {
        players.push(LivePlayerStats {
            name: Some("Bravo Catcher".into()),
            position: Some("WR".into()),
            ..players[0].clone()
        });
    }
    state.nfl.apply_live_box_score_for_test(snapshot.clone());
    let mut rush_for = |yards| {
        if let Some(players) = snapshot.players.as_mut() {
            players[0].rushing_yards = yards;
        }
        state.nfl.apply_live_box_score_for_test(snapshot.clone());
    };
    let router = crate::router::build(state.clone(), session_layer);
    let cookie = login(router.clone(), team.owner.id).await;
    let get = |uri: String| {
        let request = Request::get(uri)
            .header("cookie", cookie.clone())
            .body(Body::empty())
            .unwrap();
        router.clone().oneshot(request)
    };
    let page = async |query: &str| {
        let page = get(format!("/contests/{}/players{query}", slate.0))
            .await
            .expect("players page");
        let page = page.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8_lossy(&page).into_owned()
    };
    assert!(page("").await.contains("Bravo Catcher"));
    let page = page("?position=RB").await;
    let events_url = page
        .split_once("hx-sse:connect=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(url, _)| url.replace("&#38;", "&"))
        .expect("the live page subscribes to its stream");
    let response = get(events_url).await.expect("SSE response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let mut initial = String::new();
    next_fragment(&mut body, &mut initial, "Alpha Runner").await;
    assert!(
        initial.contains(&format!(
            "<template data-rankings-snapshot=\"contest-{}-players\">",
            slate.0
        )),
        "{initial}"
    );
    let points = |html: &str| card_points(list_item_containing(html, "Alpha Runner"));
    assert_eq!(points(&initial), "13.00");
    assert!(
        !initial.contains("Bravo Catcher"),
        "only the filtered position streams: {initial}"
    );
    let filtered = format!("/contests/{}/players?position=RB", slate.0);
    let back = urlencoding::encode(&filtered);
    assert!(
        list_item_containing(&initial, "Alpha Runner").contains(&format!(
            "href=\"/contests/{}/players/00-A?back={back}\"",
            slate.0
        )),
        "a refreshed card still closes back to the filtered list: {initial}"
    );

    let skip_ten_seconds = || async {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::time::resume();
    };
    for (first, latest, total) in [(150, 170, "20.00"), (180, 190, "22.00")] {
        rush_for(first);
        skip_ten_seconds().await;
        rush_for(latest);
        let early = tokio::time::timeout(Duration::from_millis(400), body.frame()).await;
        assert!(early.is_err(), "updates wait 20 seconds after a frame");
        skip_ten_seconds().await;
        let mut update = String::new();
        next_fragment(&mut body, &mut update, "Alpha Runner").await;
        assert_eq!(
            points(&update),
            total,
            "one frame carries the latest of the waiting scores"
        );
    }
}
