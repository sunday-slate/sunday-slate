//! `GET /` dispatch and shell-level home behavior, exercised through HTTP.

use axum::http::StatusCode;
use nfl_fakes::LiveWeek;
use nfl_model::{Game, Season, SeasonWeek, TeamAbbr, Week};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

use crate::tests::TestApp;
use crate::tests::factories::{self, TeamOptions};
use crate::tests::utils::text_of;
use crate::tests::{publish_live_slate, publish_slate};

fn week(week: u8) -> SeasonWeek {
    SeasonWeek {
        season: Season(2026),
        week: Week(week),
    }
}

fn game(id: &str, week: SeasonWeek, kickoff: OffsetDateTime) -> Game {
    Game {
        season_week: week,
        ..factories::game_at(id, week.week.0, kickoff)
    }
}

/// The Saturday and Sunday games of a season's first playoff weekend.
fn wild_card(season: Season, saturday: OffsetDateTime, sunday: OffsetDateTime) -> [Game; 2] {
    let week = SeasonWeek {
        season,
        week: Week(19),
    };
    [
        game(&format!("{season}_19_BUF_KC"), week, saturday),
        Game {
            home_team: TeamAbbr::DET,
            away_team: TeamAbbr::GB,
            ..game(&format!("{season}_19_GB_DET"), week, sunday)
        },
    ]
}

/// Week 12's games on Thanksgiving and on the Sunday after it.
fn holiday_week(season: Season, thanksgiving: OffsetDateTime) -> [Game; 2] {
    let week = SeasonWeek {
        season,
        week: Week(12),
    };
    [
        Game {
            home_team: TeamAbbr::GB,
            away_team: TeamAbbr::DET,
            ..game(&format!("{season}_12_DET_GB"), week, thanksgiving)
        },
        game(
            &format!("{season}_12_BUF_KC"),
            week,
            thanksgiving + Duration::days(3),
        ),
    ]
}

#[tokio::test]
async fn a_contest_less_preseason_lands_on_standings() {
    let app = TestApp::new().await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;

    app.login_as(&team.owner).await;

    let resp = app.get("/").await;
    resp.assert_status(StatusCode::SEE_OTHER);
    assert_eq!(resp.header("location").to_str().unwrap(), "/standings");

    // No current slate means no Current navigation target.
    let standings = app.get("/standings").await;
    standings.assert_status_ok();
    assert!(
        !standings.text().contains("ph-football"),
        "the Current tab hides without a snapshot slate"
    );
}

#[tokio::test]
async fn current_redirects_to_the_latest_populated_week() {
    let app = TestApp::new().await;
    let pool = app.pool.clone();
    let team = factories::team(&pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;

    let week1 = week(1);
    let week2 = week(2);
    let wk1 = publish_slate(
        &app,
        week1,
        &[game(
            "2026_01_BUF_KC",
            week1,
            datetime!(2026-09-13 17:00 UTC),
        )],
        &[],
    )
    .await;
    let wk2 = publish_slate(
        &app,
        week2,
        &[game(
            "2026_02_BUF_KC",
            week2,
            datetime!(2099-09-20 17:00 UTC),
        )],
        &[],
    )
    .await;

    let resp = app.get("/").await;
    resp.assert_status(StatusCode::SEE_OTHER);
    assert_eq!(
        resp.header("location").to_str().unwrap(),
        format!("/contests/{}", wk2.0),
        "the started week does not displace the latest populated week"
    );

    let current = app.get(&format!("/contests/{}", wk2.0)).await;
    current.assert_status_ok();
    assert_eq!(
        text_of(&current.text(), r#"a[href="/"][aria-current="page"]"#),
        "Current",
        "the Current tab lights on the current slate's page"
    );

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    assert!(
        body.contains(&format!("/contests/{}", wk1.0)),
        "the started week remains listed: {body}"
    );
    assert!(
        body.contains(&format!("/contests/{}", wk2.0)),
        "the upcoming current week is listed: {body}"
    );
}

#[tokio::test]
async fn a_two_day_contest_in_progress_is_live_and_locked() {
    let app = TestApp::new().await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;
    let live = LiveWeek::new(app.nfl.season());
    let slate = publish_live_slate(&app, &live, &[]).await;
    let entry_id = factories::full_entry(&app.pool, slate, team.team.id, "00-A").await;

    let persisted = app
        .nfl
        .snapshot()
        .slate(&slate)
        .expect("the published slate")
        .clone();
    let now = OffsetDateTime::now_utc();
    assert!(persisted.multiday, "the games span two days");
    assert!(persisted.live(now));
    assert!(persisted.locked(now));

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    assert!(body.contains(&format!("/contests/{}", slate.0)), "{body}");

    let team_page = app.get(&format!("/teams/{}", team.team.id)).await;
    team_page.assert_status_ok();
    let body = team_page.text();
    assert!(
        body.contains(&format!("href=\"/contests/{}\"", slate.0)),
        "the owner's live row links to the contest: {body}"
    );
    assert!(
        !body.contains("Enter lineup") && !body.contains("Resume lineup"),
        "a live row offers no draft action: {body}"
    );

    let details = app.get(&format!("/contests/{}", slate.0)).await;
    details.assert_status_ok();
    let body = details.text();
    assert!(
        body.contains(&format!("contest-{}-entry-{entry_id}-score", slate.0)),
        "the entry score region renders: {body}"
    );
    assert!(body.contains(&team.team.name), "{body}");
    assert!(!body.contains("Kicks off"), "no upcoming header: {body}");
    assert!(
        !body.contains("Still to enter"),
        "no waiting section: {body}"
    );
}

/// Once its two days are over the owner's open row disappears, and the finished
/// contest awaits official stats instead of inventing zeros.
#[tokio::test]
async fn a_finished_two_day_contest_awaits_official_stats() {
    let season = Season(2025);
    let app = TestApp::in_season(season).await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;
    let games = wild_card(
        season,
        datetime!(2026-01-10 21:00 UTC),
        datetime!(2026-01-11 18:00 UTC),
    );
    let slate = publish_slate(&app, games[0].season_week, &games, &[]).await;
    factories::full_entry(&app.pool, slate, team.team.id, "00-A").await;

    let team_page = app.get(&format!("/teams/{}", team.team.id)).await;
    team_page.assert_status_ok();
    let body = team_page.text();
    assert!(
        !body.contains("Open Contests"),
        "the open row is gone: {body}"
    );
    assert!(
        !body.contains(&format!("href=\"/contests/{}\"", slate.0)),
        "no live or actionable row remains: {body}"
    );

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    assert!(body.contains("Jan 10–11"), "the two-day range: {body}");
    assert!(
        body.contains("Final · awaiting official stats"),
        "finished without official stats, not zero-scored: {body}"
    );
}

/// An upcoming slate's stored UTC kickoff renders as its Eastern wall clock in
/// both the details header and the owner's open row.
#[tokio::test]
async fn upcoming_utc_kickoff_renders_eastern_header_and_countdown() {
    let app = TestApp::new().await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;
    let week1 = week(1);
    let kickoff = datetime!(2099-09-13 17:00 UTC);
    let slate = publish_slate(&app, week1, &[game("2026_01_BUF_KC", week1, kickoff)], &[]).await;

    let details = app.get(&format!("/contests/{}", slate.0)).await;
    details.assert_status_ok();
    let body = details.text();
    assert!(
        body.contains("Kicks off Sun, Sep 13 · 1:00 PM ET"),
        "the header is Eastern, not 5:00 PM UTC: {body}"
    );
    assert!(body.contains("Entries lock at kickoff — in "), "{body}");

    let team_page = app.get(&format!("/teams/{}", team.team.id)).await;
    team_page.assert_status_ok();
    let body = team_page.text();
    assert!(
        body.contains("Kicks off Sun, Sep 13 · 1:00 PM ET — locks in "),
        "the open row is Eastern: {body}"
    );
}

#[tokio::test]
async fn catalog_shows_only_the_current_upcoming_week() {
    let season = Season(2099);
    let app = TestApp::in_season(season).await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;
    let week12 = holiday_week(season, datetime!(2099-11-26 18:00 UTC));
    publish_slate(&app, week12[0].season_week, &week12, &[]).await;

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    for name in ["Week 12", "Thanksgiving"] {
        assert!(
            body.contains(name),
            "{name} is in the upcoming catalog: {body}"
        );
    }

    let playoffs = wild_card(
        season,
        datetime!(2100-01-09 21:00 UTC),
        datetime!(2100-01-10 18:00 UTC),
    );
    publish_slate(&app, playoffs[0].season_week, &playoffs, &[]).await;

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    assert!(body.contains("Wild Card"), "the new current week is listed");
    for name in ["Week 12", "Thanksgiving"] {
        assert!(!body.contains(name), "{name} is still upcoming: {body}");
        assert!(
            app.nfl.snapshot().slates().any(
                |slate| slate.name == name && !slate.upcoming(datetime!(2100-01-20 12:00 UTC))
            ),
            "the app keeps {name} and its kickoff"
        );
    }
}

#[tokio::test]
async fn catalog_keeps_started_contests() {
    let season = Season(2025);
    let app = TestApp::in_season(season).await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    app.login_as(&team.owner).await;
    let week12 = holiday_week(season, datetime!(2025-11-27 18:00 UTC));
    publish_slate(&app, week12[0].season_week, &week12, &[]).await;
    let playoffs = wild_card(
        season,
        datetime!(2026-01-10 21:00 UTC),
        datetime!(2026-01-11 18:00 UTC),
    );
    publish_slate(&app, playoffs[0].season_week, &playoffs, &[]).await;

    let list = app.get("/contests").await;
    list.assert_status_ok();
    let body = list.text();
    for name in ["Week 12", "Thanksgiving", "Wild Card"] {
        assert!(body.contains(name), "{name} is in the catalog: {body}");
    }
}
