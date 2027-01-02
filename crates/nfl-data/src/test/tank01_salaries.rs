use axum::http::StatusCode;
use nfl_fakes::{FakeEspn, FakeSleeper, FakeTank01, Projections, Tank01Salary};
use nfl_model::{
    EspnPlayerId, Game, InjuryDesignation, InjuryEntry, InjuryReport, NflPlayerId, Player, Season,
    SeasonWeek, TeamAbbr, Week,
};
use nflverse_data::SyncEvent;
use time::OffsetDateTime;
use time::macros::datetime;
use utils::Secret;

use crate::Tank01Config;
use crate::slates::SlateId;
use crate::store::player_link;
use crate::test::factories::{buf_player_stats, game_at, player, player_stats, team_stats};
use crate::test::test_support::{TestNfl, espn_config, poll_until, sleeper_config};
use crate::web::tests::salary_fixture::{admin_server, page_text, salary_upload_form};

const TUESDAY: OffsetDateTime = datetime!(2026-10-06 15:00 UTC);
const WEDNESDAY: OffsetDateTime = datetime!(2026-10-07 15:00 UTC);
const ADMIN: &str = "/nfl-data-admin/salary-imports";

const MACK: Tank01Salary = Tank01Salary {
    espn_id: "4242",
    name: "Mack Runner",
    team: TeamAbbr::KC,
    position: "RB",
    salary: 9000,
};
const BILLS: Tank01Salary = Tank01Salary {
    espn_id: "",
    name: "Buffalo Bills Defense",
    team: TeamAbbr::BUF,
    position: "DEF",
    salary: 4000,
};
const SAM: Tank01Salary = Tank01Salary {
    espn_id: "5555",
    name: "Sam Catcher Jr.",
    team: TeamAbbr::KC,
    position: "WR",
    salary: 5000,
};

const UPLOAD: &str = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
1-1,RB,Mack,,Runner,,0,8000,BUF@KC,KC,BUF,,,,,,RB/FLEX
1-2,WR,Samuel,,Catcher,,0,5100,BUF@KC,KC,BUF,,,,,,WR/FLEX
";

/// Weeks 5 and 6 of 2026, both BUF at KC on a Sunday. Mack has an ESPN ID in nflverse and
/// Samuel Catcher, Tank01's Sam Catcher Jr., has none.
struct Server {
    nfl: TestNfl,
    tank01: FakeTank01,
    espn: FakeEspn,
    _sleeper: FakeSleeper,
}

impl Server {
    async fn start() -> Self {
        let (tank01, espn, sleeper) =
            tokio::join!(FakeTank01::start(), FakeEspn::start(), FakeSleeper::start());
        let nfl = TestNfl::new_with(Season(2026), |config| {
            config.tank01 = Some(Tank01Config::new(Secret::new("key")).with_base_url(tank01.uri()));
            config.espn = Some(espn_config(&espn));
            config.sleeper = Some(sleeper_config(&sleeper));
        })
        .await;
        let mack = Player {
            espn_id: Some("4242".into()),
            position: Some("RB".into()),
            ..player("00-MACK", "Mack Runner")
        };
        let sam = Player {
            position: Some("WR".into()),
            ..player("00-SAM", "Samuel Catcher")
        };
        nfl.import(
            &[mack, sam],
            &[
                game(5, datetime!(2026-10-04 17:00 UTC)),
                game(6, datetime!(2026-10-11 17:00 UTC)),
            ],
        )
        .await;
        tank01.list_salaries(&[MACK, BILLS]);
        Self {
            nfl,
            tank01,
            espn,
            _sleeper: sleeper,
        }
    }

    async fn with_week_5_stats() -> Self {
        let server = Self::start().await;
        server.publish_week_5_stats().await;
        server
    }

    async fn publish_week_5_stats(&self) {
        self.nfl
            .import_stats(
                &[player_stats("00-MACK", 5), buf_player_stats(5)],
                &[
                    team_stats(TeamAbbr::KC, TeamAbbr::BUF, 5),
                    team_stats(TeamAbbr::BUF, TeamAbbr::KC, 5),
                ],
            )
            .await;
    }

    /// A sync with nflverse loads the day's list.
    async fn load(&self, now: OffsetDateTime) {
        let nothing_new = SyncEvent {
            all_ok: true,
            updates: Vec::new(),
        };
        self.nfl.apply_sync_event(nothing_new, now).await;
    }

    /// The salary lineups use in week 6.
    fn salary(&self, gsis_id: &str) -> Option<u32> {
        self.salary_in(6, gsis_id)
    }

    fn salary_in(&self, week: u8, gsis_id: &str) -> Option<u32> {
        let id = NflPlayerId(gsis_id.into());
        let snapshot = self.nfl.snapshot();
        Some(snapshot.player(&slate_in(week), &id)?.salary)
    }
}

fn season_week(week: u8) -> SeasonWeek {
    SeasonWeek::new(Season(2026), Week(week)).unwrap()
}

fn slate() -> SlateId {
    slate_in(6)
}

fn slate_in(week: u8) -> SlateId {
    SlateId(i64::from(season_week(week).encode()) * 10 + 1)
}

fn game(week: u8, kickoff: OffsetDateTime) -> Game {
    Game {
        season_week: season_week(week),
        ..game_at(&format!("2026_{week:02}_BUF_KC"), week, kickoff)
    }
}

#[tokio::test]
async fn the_first_load_waits_for_the_previous_weeks_official_stats() {
    let server = Server::start().await;
    server.load(TUESDAY).await;
    assert_eq!(server.tank01.request_count().await, 0);

    server.publish_week_5_stats().await;
    server.load(TUESDAY).await;
    assert_eq!(server.salary("00-MACK"), Some(9000));
    let snapshot = server.nfl.snapshot();
    let defense = snapshot.defense(&slate(), &TeamAbbr::BUF);
    assert_eq!(defense.map(|defense| defense.salary), Some(4000));
}

#[tokio::test]
async fn lists_are_loaded_from_tuesday_to_saturday_eastern_time() {
    let server = Server::with_week_5_stats().await;
    for too_late_or_early in [
        datetime!(2026-10-05 15:00 UTC),
        datetime!(2026-10-06 03:59 UTC),
        datetime!(2026-10-11 04:00 UTC),
    ] {
        server.load(too_late_or_early).await;
        assert_eq!(server.tank01.request_count().await, 0);
    }
    server.load(datetime!(2026-10-11 03:59 UTC)).await;
    assert_eq!(server.salary("00-MACK"), Some(9000));
}

#[tokio::test]
async fn a_later_list_adds_and_moves_players_and_keeps_the_first_salary() {
    let server = Server::with_week_5_stats().await;
    server.load(TUESDAY).await;
    let mack = Tank01Salary {
        team: TeamAbbr::BUF,
        salary: 9500,
        ..MACK
    };
    let new = Tank01Salary {
        name: "Samuel Catcher",
        ..SAM
    };
    server.tank01.list_salaries(&[mack, BILLS, new]);

    server.load(TUESDAY).await;
    assert_eq!(server.salary("00-SAM"), None);

    server.load(WEDNESDAY).await;
    assert_eq!(server.salary("00-SAM"), Some(5000));
    assert_eq!(server.salary("00-MACK"), Some(9000));
    let snapshot = server.nfl.snapshot();
    let mack = snapshot.player(&slate(), &NflPlayerId("00-MACK".into()));
    assert_eq!(mack.unwrap().team, TeamAbbr::BUF);
}

#[tokio::test]
async fn a_day_without_a_list_is_asked_for_again() {
    let server = Server::with_week_5_stats().await;
    server.tank01.list_salaries(&[]);
    server.load(TUESDAY).await;
    server.tank01.list_salaries(&[MACK]);
    server.load(TUESDAY).await;
    assert_eq!(server.salary("00-MACK"), Some(9000));
}

#[tokio::test]
async fn an_earlier_week_gets_its_saturdays_list_and_is_asked_for_once_a_day() {
    let server = Server::with_week_5_stats().await;
    let saturday = "20261003";
    server.tank01.list_salaries_on(saturday, &[]);
    server.load(TUESDAY).await;
    server.load(TUESDAY).await;
    assert_eq!(server.tank01.request_count().await, 2);

    let mack = Tank01Salary {
        salary: 8800,
        ..MACK
    };
    server.tank01.list_salaries_on(saturday, &[mack]);
    server.load(WEDNESDAY).await;
    assert_eq!(server.salary_in(5, "00-MACK"), Some(8800));
    assert_eq!(server.salary("00-MACK"), Some(9000));

    server.load(datetime!(2026-10-08 15:00 UTC)).await;
    assert_eq!(server.tank01.request_count().await, 5);
}

#[tokio::test]
async fn an_uploaded_file_replaces_the_list_and_shares_its_matches() {
    let server = Server::with_week_5_stats().await;
    server.load(TUESDAY).await;
    admin_server(server.nfl.clone())
        .post(ADMIN)
        .multipart(salary_upload_form(6, UPLOAD))
        .await
        .assert_status_see_other();

    assert_eq!(server.salary("00-MACK"), Some(8000));
    let snapshot = server.nfl.snapshot();
    assert!(
        snapshot.defense(&slate(), &TeamAbbr::BUF).is_none(),
        "the file has no defenses, and the lists are not mixed"
    );
    let uploaded = player_link::links(server.nfl.store.reader()).await.unwrap();
    assert_eq!(uploaded.get(&1).map(String::as_str), Some("00-MACK"));

    server.load(WEDNESDAY).await;
    assert_eq!(server.salary("00-MACK"), Some(8000));
}

#[tokio::test]
async fn injuries_need_no_upload() {
    let server = Server::with_week_5_stats().await;
    server.nfl.retain_injury_report_for_test(InjuryReport {
        entries: vec![InjuryEntry {
            espn_id: EspnPlayerId("4242".into()),
            designation: InjuryDesignation::Doubtful,
        }],
    });
    server.load(TUESDAY).await;
    let snapshot = server.nfl.snapshot();
    let mack = snapshot.player(&slate(), &NflPlayerId("00-MACK".into()));
    assert_eq!(mack.unwrap().injury, Some(InjuryDesignation::Doubtful));
}

#[tokio::test]
async fn projected_points_need_no_upload() {
    let server = Server::with_week_5_stats().await;
    server.espn.project(&Projections {
        season_week: season_week(6),
        player: &Player {
            espn_id: Some("4242".into()),
            ..player("00-MACK", "Mack Runner")
        },
        rushing_yards: 100.0,
        defense: TeamAbbr::BUF,
        sacks: 2.0,
    });
    server.nfl.start_background_tasks();
    server.load(TUESDAY).await;
    poll_until("the projected points are published", async || {
        let snapshot = server.nfl.snapshot();
        let mack = snapshot.player(&slate(), &NflPlayerId("00-MACK".into()));
        mack.unwrap().projected_points == Some(10.0)
    })
    .await;
}

#[tokio::test]
async fn an_unmatched_player_is_linked_by_hand_even_if_an_upload_matched_them_before() {
    let server = Server::with_week_5_stats().await;
    let admin = admin_server(server.nfl.clone());
    admin
        .post(ADMIN)
        .multipart(salary_upload_form(5, UPLOAD))
        .await
        .assert_status_see_other();
    server.tank01.list_salaries(&[MACK, SAM]);
    server.load(TUESDAY).await;

    assert!(page_text(&admin.get(ADMIN).await).contains("Week 6 2 1 Week 5"));
    let week = format!("{ADMIN}/2026006");
    let player = format!("{week}/players/espn-5555");
    admin.get(&week).await.assert_text_contains(&player);
    admin
        .get(&player)
        .await
        .assert_text_contains("Samuel Catcher (WR)");
    admin
        .post(&format!("{player}/resolve"))
        .form(&[("gsis_player_id", "00-MACK")])
        .await
        .assert_status(StatusCode::CONFLICT);
    admin
        .post(&format!("{player}/resolve"))
        .form(&[("gsis_player_id", "00-SAM")])
        .await
        .assert_status_see_other();

    assert_eq!(server.salary("00-SAM"), Some(5000));
    let links = player_link::links(server.nfl.store.reader()).await.unwrap();
    assert_eq!(links.get(&2).map(String::as_str), Some("00-SAM"));
}

#[tokio::test]
async fn the_week_page_shows_what_changed_after_the_first_load() {
    let server = Server::with_week_5_stats().await;
    let admin = admin_server(server.nfl.clone());
    let week = format!("{ADMIN}/2026006");
    server.load(TUESDAY).await;
    let page = page_text(&admin.get(&week).await);
    assert!(
        page.contains(
            "Tank01 First load Tuesday, October 6, 11:00 AM Last load Tuesday, October 6, 11:00 AM"
        ),
        "{page}"
    );
    assert!(page.contains("Nothing has changed since the first load."));

    let mack = Tank01Salary {
        salary: 9500,
        ..MACK
    };
    let bills = Tank01Salary {
        salary: 3000,
        ..BILLS
    };
    server.tank01.list_salaries(&[mack, bills, SAM]);
    server.load(WEDNESDAY).await;
    let page = page_text(&admin.get(&week).await);
    for text in [
        "Last load Wednesday, October 7, 11:00 AM",
        "BUF DST BUF · DST $4,000 $3,000 −$1,000 Mack Runner KC · RB $9,000 $9,500 +$500",
        "Added after the first load 1 Player Salary Sam Catcher Jr. KC · WR $5,000",
    ] {
        assert!(page.contains(text), "{text} is not in {page}");
    }
}

#[tokio::test]
async fn a_failed_load_shows_until_the_next_one_works() {
    let server = Server::with_week_5_stats().await;
    let admin = admin_server(server.nfl.clone());
    let week = format!("{ADMIN}/2026006");
    let failed = "The last load from Tank01 failed.";
    server.tank01.refuse_salaries();
    assert!(server.nfl.load_tank01_salaries(TUESDAY).await.is_err());
    admin.get(ADMIN).await.assert_text_contains(&week);
    admin.get(&week).await.assert_text_contains(failed);

    server.tank01.list_salaries(&[MACK]);
    server.load(TUESDAY).await;
    assert!(!admin.get(&week).await.text().contains(failed));
}

#[tokio::test]
async fn an_uploaded_week_lists_where_tank01_disagrees() {
    let server = Server::with_week_5_stats().await;
    server
        .nfl
        .import(
            &[],
            &[Game {
                game_id: "2026_06_GB_DET".into(),
                home_team: TeamAbbr::DET,
                away_team: TeamAbbr::GB,
                ..game(6, datetime!(2026-10-11 17:00 UTC))
            }],
        )
        .await;
    let only_in_the_file = "1-3,TE,Long,,Snapper,,0,4200,BUF@KC,KC,BUF,,,,,,TE/FLEX\n";
    let admin = admin_server(server.nfl.clone());
    admin
        .post(ADMIN)
        .multipart(salary_upload_form(
            6,
            &format!("{UPLOAD}{only_in_the_file}"),
        ))
        .await
        .assert_status_see_other();
    let week = format!("{ADMIN}/2026006");
    assert!(!page_text(&admin.get(&week).await).contains("Tank01"));

    let not_in_the_files_games = Tank01Salary {
        espn_id: "7777",
        name: "Pat Packer",
        team: TeamAbbr::GB,
        ..MACK
    };
    let another_position_only = Tank01Salary {
        name: "Samuel Catcher",
        position: "TE",
        salary: 5100,
        ..SAM
    };
    server
        .tank01
        .list_salaries(&[MACK, BILLS, another_position_only, not_in_the_files_games]);
    server.load(TUESDAY).await;
    let later_price = Tank01Salary {
        salary: 9500,
        ..MACK
    };
    server.tank01.list_salaries(&[later_price]);
    server.load(WEDNESDAY).await;
    let page = page_text(&admin.get(&week).await);
    for text in [
        "Salaries in use FanDuel upload Uploaded",
        "Player FanDuel upload Tank01 Difference Mack Runner KC · RB $8,000 $9,500 +$1,500",
        "Listed by only one source Long Snapper KC · TE $4,200 Not listed BUF DST BUF · DST Not listed $4,000",
    ] {
        assert!(page.contains(text), "{text} is not in {page}");
    }
    assert!(!page.contains("Samuel Catcher"), "the lists agree");
    assert!(!page.contains("Pat Packer"));
}
