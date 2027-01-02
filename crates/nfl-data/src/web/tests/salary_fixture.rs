use std::sync::Arc;

use axum::Router;
use axum_test::multipart::{MultipartForm, Part};
use axum_test::{TestResponse, TestServer};
use time::macros::datetime;

use crate::NflData;
use crate::store::player_link;
use crate::test::test_support::TestNfl;
use nfl_model::{Game, Player, Season, SeasonWeek, Week};

pub(crate) struct AdminFixture {
    pub(crate) server: TestServer,
    pub(crate) nfl: TestNfl,
}

/// The admin pages over two players, the BUF@NYJ week-1 game, and the
/// roster-only receiver, all in 2025.
pub(crate) async fn admin_state() -> AdminFixture {
    let nfl = TestNfl::new(Season(2025)).await;
    nfl.import(
        &[
            Player {
                gsis_id: "00-1".into(),
                espn_id: Some("3918298".into()),
                full_name: "Josh Allen".into(),
                first_name: Some("Josh".into()),
                last_name: Some("Allen".into()),
                position: Some("QB".into()),
                latest_team: Some("BUF".parse().unwrap()),
                headshot_url: None,
            },
            Player {
                gsis_id: "00-avery".into(),
                espn_id: Some("1111111".into()),
                full_name: "Avery Smith".into(),
                first_name: Some("Avery".into()),
                last_name: Some("Smith".into()),
                position: Some("WR".into()),
                latest_team: Some("ATL".parse().unwrap()),
                headshot_url: None,
            },
        ],
        &[Game {
            game_id: "2025_01_BUF_NYJ".into(),
            season_week: SeasonWeek {
                season: Season(2025),
                week: Week(1),
            },
            // Sunday 1pm Eastern: slate proposals cover only the Sunday
            // noon–6pm Eastern window.
            kickoff: Some(datetime!(2025-09-07 17:00 UTC)),
            home_team: "NYJ".parse().unwrap(),
            away_team: "BUF".parse().unwrap(),
            home_score: None,
            away_score: None,
        }],
    )
    .await;
    let rostered = |gsis_id: &str, sleeper_id: &str, name: &str| nfl_model::WeeklyRosterEntry {
        season_week: SeasonWeek::new(Season(2025), Week(1)).unwrap(),
        team: "BUF".parse().unwrap(),
        gsis_id: Some(gsis_id.into()),
        espn_id: None,
        sleeper_id: Some(sleeper_id.into()),
        rotowire_id: None,
        full_name: name.into(),
        last_name: None,
        position: Some("WR".into()),
    };
    nfl.import_rosters(&[
        rostered("00-1", "4984", "Josh Allen"),
        rostered("00-roster-only", "9001", "Roster Receiver"),
    ])
    .await;
    crate::slates::refresh(&nfl).await.unwrap();
    AdminFixture {
        server: admin_server(Arc::clone(&nfl)),
        nfl,
    }
}

pub(crate) fn admin_server(nfl: Arc<NflData>) -> TestServer {
    TestServer::new(Router::new().nest("/nfl-data-admin", crate::admin_router::<()>(nfl)))
}

/// What a page says, without its markup.
pub(crate) fn page_text(page: &TestResponse) -> String {
    page.text()
        .split('<')
        .filter_map(|part| part.split_once('>'))
        .flat_map(|(_, text)| text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The main slate id for the fixture's 2025 REG week 1.
pub(crate) fn admin_slate_id() -> crate::slates::SlateId {
    crate::slates::SlateId(
        i64::from(
            SeasonWeek {
                season: Season(2025),
                week: Week(1),
            }
            .encode(),
        ) * 10
            + 1,
    )
}

pub(crate) const DASHBOARD_CSV: &str = r#""Id","Position","First Name","Nickname","Last Name","FPPG","Played","Salary","Game","Team","Opponent","Injury Indicator","Injury Details"
"1-100","QB","Josh","","Allen","0","0","8000","BUF@NYJ","BUF","NYJ","",""
"1-999","WR","Mystery","","Receiver","0","0","5000","BUF@NYJ","BUF","NYJ","",""
"1-888","WR","Second","","Receiver","0","0","4500","BUF@NYJ","BUF","NYJ","",""
"1-200","D","Buffalo","","Bills","0","0","4000","BUF@NYJ","BUF","NYJ","",""
"#;

pub(crate) const POST_CSV: &str = DASHBOARD_CSV;

/// FanDuel's representative export: Josh Allen on BUF@NYJ, a Giants DST,
/// Travis Etienne Jr. on JAC@HOU, and an unmatched rookie wideout on LAR@SEA.
pub(crate) const REPRESENTATIVE_CSV: &str =
    include_str!("../../../../fanduel-data/src/csv/fixtures/fanduel-export.csv");

/// The representative slate around `admin_state()`: the remaining week-1 and
/// week-2 games plus players 00-2 and 00-3.
pub(crate) async fn import_representative_slate(nfl: &TestNfl) {
    nfl.import(
        &[
            player("00-2", "Travis Etienne Jr.", "JAX"),
            player("00-3", "Slate Receiver", "LA"),
        ],
        &[
            game("2025_01_NYG_WAS", 1, "NYG", "WAS"),
            game("2025_01_JAX_HOU", 1, "JAX", "HOU"),
            game("2025_01_LA_SEA", 1, "LA", "SEA"),
            game("2025_02_BUF_MIA", 2, "BUF", "MIA"),
            game("2025_02_NYG_WAS", 2, "NYG", "WAS"),
            game("2025_02_JAX_HOU", 2, "JAX", "HOU"),
            game("2025_02_LA_SEA", 2, "LA", "SEA"),
        ],
    )
    .await;
}

/// Upload form for the representative slate: an absolute week and CSV body,
/// imported into the admin's configured season.
pub(crate) fn salary_upload_form(week: u8, csv: &str) -> MultipartForm {
    MultipartForm::new()
        .add_text("week", week.to_string())
        .add_part(
            "csv",
            Part::bytes(csv.as_bytes().to_vec()).file_name("salary.csv"),
        )
}

fn game(id: &str, week: u8, away: &str, home: &str) -> Game {
    Game {
        game_id: id.into(),
        season_week: SeasonWeek {
            season: Season(2025),
            week: Week(week),
        },
        kickoff: None,
        home_team: home.parse().unwrap(),
        away_team: away.parse().unwrap(),
        home_score: None,
        away_score: None,
    }
}

fn player(gsis: &str, name: &str, team: &str) -> Player {
    Player {
        gsis_id: gsis.into(),
        espn_id: None,
        full_name: name.into(),
        first_name: None,
        last_name: None,
        position: None,
        latest_team: Some(team.parse().unwrap()),
        headshot_url: None,
    }
}

pub(crate) fn upload_form() -> MultipartForm {
    MultipartForm::new().add_text("week", "1").add_part(
        "csv",
        Part::bytes(DASHBOARD_CSV.as_bytes().to_vec()).file_name("salary.csv"),
    )
}

#[tokio::test]
async fn every_salary_route_requires_authorization_in_the_host() {
    let state = admin_state().await;
    let page = state.server.get("/nfl-data-admin/salary-imports").await;
    page.assert_status_ok();
    let detail = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001")
        .await;
    detail.assert_status_ok();
}

#[tokio::test]
async fn dashboard_lists_source_counts_and_resolves_roster_only_players_directly() {
    let state = admin_state().await;
    state
        .server
        .post("/nfl-data-admin/salary-imports")
        .multipart(upload_form())
        .await
        .assert_status(axum::http::StatusCode::SEE_OTHER);
    let root = state.server.get("/nfl-data-admin/salary-imports").await;
    root.assert_status_ok();
    let text = page_text(&root);
    assert!(text.contains("Week 1 4 2"), "{text}");
    root.assert_text_contains("/nfl-data-admin/salary-imports/2025001");
    let detail = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001")
        .await;
    detail.assert_status_ok();
    detail.assert_text_contains("Mystery Receiver");
    detail.assert_text_contains("/nfl-data-admin/salary-imports/2025001/players/999");
    assert!(!detail.text().contains("Josh Allen"));
    let resolution = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001/players/999")
        .await;
    resolution.assert_status_ok();
    resolution.assert_text_contains("Confirm suggestion");
    let candidates = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001/players/999/search?q=Roster")
        .await;
    candidates.assert_status_ok();
    candidates.assert_text_contains("Roster Receiver (WR)");
    candidates.assert_text_contains("on BUF");
    assert!(!candidates.text().contains("week 1"));
    assert!(!candidates.text().contains(">00-roster-only<"));
    state
        .server
        .post("/nfl-data-admin/salary-imports/2025001/players/999/resolve")
        .form(&[("gsis_player_id", "00-roster-only")])
        .await
        .assert_status(axum::http::StatusCode::SEE_OTHER);
    let resolved = state
        .server
        .get("/nfl-data-admin/salary-imports/2025001")
        .await;
    resolved.assert_text_contains("Second Receiver");
    assert!(!resolved.text().contains("Every player is matched"));
    let links = player_link::links(state.nfl.store.reader()).await.unwrap();
    assert_eq!(links.get(&999).map(String::as_str), Some("00-roster-only"));
}

#[tokio::test]
async fn dashboard_and_week_routes_cover_only_the_configured_season() {
    let state = admin_state().await;
    for season_week in [
        SeasonWeek {
            season: Season(2025),
            week: Week(1),
        },
        SeasonWeek {
            season: Season(2025),
            week: Week(21),
        },
        SeasonWeek {
            season: Season(2026),
            week: Week(1),
        },
    ] {
        let salaries = crate::salaries::parse_fanduel_csv(
            &state.nfl.fanduel,
            season_week,
            DASHBOARD_CSV.as_bytes(),
        )
        .unwrap();
        crate::salaries::save_fanduel_salaries(&state.nfl.fanduel, &salaries)
            .await
            .unwrap();
    }
    let root = state.server.get("/nfl-data-admin/salary-imports").await;
    root.assert_status_ok();
    for encoded in [2025001, 2025121] {
        root.assert_text_contains(format!("/nfl-data-admin/salary-imports/{encoded}"));
    }
    assert!(
        !root
            .text()
            .contains("/nfl-data-admin/salary-imports/2026001")
    );
    let text = page_text(&root);
    assert!(text.contains("Week 21 Playoffs 4 3 Week 1 4 3"), "{text}");
    for route in ["", "/players/999", "/players/999/search?q=Allen"] {
        state
            .server
            .get(&format!("/nfl-data-admin/salary-imports/2026001{route}"))
            .await
            .assert_status_not_found();
    }
    state
        .server
        .post("/nfl-data-admin/salary-imports/2026001/players/999/resolve")
        .form(&[("gsis_player_id", "00-1")])
        .await
        .assert_status_not_found();
    let links = player_link::links(state.nfl.store.reader()).await.unwrap();
    assert!(!links.contains_key(&999));
}

#[tokio::test]
async fn dashboard_form_suggests_the_next_contest_week() {
    let state = admin_state().await;
    state
        .nfl
        .import(
            &[],
            &[Game {
                kickoff: Some(datetime!(2098-10-12 17:00 UTC)),
                ..game("upcoming", 6, "BUF", "NYJ")
            }],
        )
        .await;
    let root = state.server.get("/nfl-data-admin/salary-imports").await;
    root.assert_text_contains("value=\"6\"");
}
