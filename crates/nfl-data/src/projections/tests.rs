use nfl_model::{
    DefenseProjection, EspnPlayerId, NflPlayerId, PlayerProjection, ProjectedDefenseStats,
    ProjectedPlayerStats,
};
use time::macros::datetime;

use super::*;
use crate::salaries;
use crate::store::player_link::{self, PlayerLink};
use crate::{Game, Player, Season, Week};

const WEEK: SeasonWeek = SeasonWeek {
    season: Season(2026),
    week: Week(5),
};
const SALARIES_HEADER: &str = "Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position\n";
/// After the 1:00 KC@BUF kickoff, before the 4:25 DAL@NYG one.
const NOW: OffsetDateTime = datetime!(2026-10-04 18:00 UTC);

fn game(id: &str, away: TeamAbbr, home: TeamAbbr, kickoff: OffsetDateTime) -> Game {
    Game {
        game_id: id.into(),
        season_week: WEEK,
        kickoff: Some(kickoff),
        home_team: home,
        away_team: away,
        home_score: None,
        away_score: None,
    }
}

async fn fixture() -> NflData {
    let nfl = NflData::in_memory_at(NOW).await.expect("in-memory handle");
    let player = |gsis: &str, espn: &str, name: &str, team| Player {
        gsis_id: gsis.into(),
        espn_id: Some(espn.into()),
        full_name: name.into(),
        first_name: None,
        last_name: None,
        position: Some("RB".into()),
        latest_team: Some(team),
        headshot_url: None,
    };
    nfl.seed_for_test(
        &[
            player("00-MACK", "ESPN-MACK", "Mack Runner", TeamAbbr::KC),
            player("00-GIANT", "ESPN-GIANT", "Giant Back", TeamAbbr::NYG),
            player("00-NOPROJ", "ESPN-NOPROJ", "Nobody Projects", TeamAbbr::NYG),
        ],
        &[
            game(
                "2026_05_KC_BUF",
                TeamAbbr::KC,
                TeamAbbr::BUF,
                datetime!(2026-10-04 17:00 UTC),
            ),
            game(
                "2026_05_DAL_NYG",
                TeamAbbr::DAL,
                TeamAbbr::NYG,
                datetime!(2026-10-04 20:25 UTC),
            ),
        ],
    )
    .await
    .expect("seed nflverse");
    let csv = format!(
        "{SALARIES_HEADER}\
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX
9002-2,RB,Giant,Giant Back,Back,,0,7000,DAL@NYG,NYG,DAL,,,,,,RB/FLEX
9003-3,RB,Nobody,Nobody Projects,Projects,,0,5000,DAL@NYG,NYG,DAL,,,,,,RB/FLEX
9004-4,D,Buffalo,Buffalo Bills,Bills,,0,4900,KC@BUF,BUF,KC,,,,,,DEF
9005-5,D,New York,New York Giants,Giants,,0,4500,DAL@NYG,NYG,DAL,,,,,,DEF
"
    );
    let rows =
        salaries::parse_fanduel_csv(&nfl.fanduel, WEEK, csv.as_bytes()).expect("parse salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");
    let link = |fd_player_id, gsis: &str, espn: &str| PlayerLink {
        fd_player_id,
        gsis_player_id: gsis.into(),
        espn_player_id: Some(espn.into()),
    };
    player_link::save_links(
        &nfl.store,
        &[
            link(1, "00-MACK", "ESPN-MACK"),
            link(2, "00-GIANT", "ESPN-GIANT"),
            link(3, "00-NOPROJ", "ESPN-NOPROJ"),
        ],
    )
    .await
    .expect("save links");
    crate::slates::populate_at(
        &nfl.nflverse,
        &nfl.store,
        WEEK.season,
        datetime!(2026-09-01 12:00 UTC),
    )
    .await
    .expect("populate slates");
    nfl.rebuild_snapshot().await.expect("rebuild");
    nfl
}

fn report(rushing_yards: f64, sacks: f64) -> ProjectionReport {
    let rusher = |espn: &str, team| PlayerProjection {
        espn_id: EspnPlayerId(espn.into()),
        name: String::new(),
        team,
        position: Some("RB".into()),
        stats: ProjectedPlayerStats {
            rushing_yards,
            ..Default::default()
        },
    };
    let defense = |team| DefenseProjection {
        team,
        stats: ProjectedDefenseStats {
            sacks,
            points_allowed: Some(21.9),
            ..Default::default()
        },
    };
    ProjectionReport {
        season_week: WEEK,
        players: vec![
            // Tank01 still lists Mack with the team he left; his salaried KC game decides.
            rusher("ESPN-MACK", Some(TeamAbbr::NYG)),
            rusher("ESPN-GIANT", Some(TeamAbbr::NYG)),
            rusher("ESPN-ADRIFT", None),
        ],
        defenses: vec![defense(TeamAbbr::BUF), defense(TeamAbbr::NYG)],
    }
}

#[tokio::test]
async fn projections_attach_to_salaried_players_and_freeze_at_kickoff() {
    let nfl = fixture().await;
    let before_kickoff = datetime!(2026-10-04 12:00 UTC);
    let mack = ProjectionSubject::Player {
        espn_id: "ESPN-MACK".into(),
    };
    let adrift = ProjectionSubject::Player {
        espn_id: "ESPN-ADRIFT".into(),
    };
    let update = |subject, points| ProjectionUpdate {
        subject,
        points,
        points_allowed: None,
        frozen: false,
    };
    projections::save(
        &nfl.store,
        WEEK,
        &[
            update(mack, 9.0),
            update(adrift.clone(), 3.0),
            update(ProjectionSubject::Defense(TeamAbbr::NYG), 5.0),
        ],
        before_kickoff,
    )
    .await
    .expect("seed the pregame rows");

    nfl.accept_projection_report(&report(120.0, 5.0)).await;

    let snapshot = nfl.snapshot();
    let slate = snapshot.slates().next().expect("a slate").id;
    let player = |gsis: &str| {
        snapshot
            .player(&slate, &NflPlayerId(gsis.into()))
            .expect("salaried")
            .projected_points
    };
    let defense = |team| snapshot.defense(&slate, &team).expect("salaried");
    assert_eq!(player("00-MACK"), Some(9.0), "KC kicked off: frozen");
    assert_eq!(player("00-GIANT"), Some(12.0), "NYG has not: refreshed");
    assert_eq!(player("00-NOPROJ"), None, "no projection, no number");
    assert_eq!(
        defense(TeamAbbr::BUF).projected_points,
        Some(5.0),
        "a kicked-off game still fills a missing row"
    );
    assert_eq!(
        defense(TeamAbbr::NYG).projected_points_allowed,
        Some(21.9),
        "refreshed when only the points allowed change"
    );
    let stored = projections::for_season(nfl.store.reader(), WEEK.season)
        .await
        .expect("stored projections");
    assert_eq!(
        stored.get(&(WEEK, adrift)).map(|row| row.points),
        Some(3.0),
        "a row with no scheduled team is never refreshed"
    );
    assert_eq!(nfl.projections.week.borrow().map(|w| w.week), Some(Week(5)));

    let pick = snapshot.player_score(&slate, &NflPlayerId("00-GIANT".into()), before_kickoff);
    assert_eq!(pick.points, None);
    assert_eq!(
        pick.projected_points,
        Some(12.0),
        "upcoming picks project pregame"
    );
}

mod backfill {
    use std::time::Duration;

    use serde_json::json;
    use tank01_data::Tank01Config;
    use utils::Secret;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const PAST_SEASON: SeasonWeek = SeasonWeek {
        season: Season(2025),
        week: Week(14),
    };
    const FILLS: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(2),
    };
    const STORED: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(3),
    };
    const EMPTY: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(4),
    };
    const MISLABELLED: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(6),
    };

    async fn handle(server: &MockServer, weeks: &[SeasonWeek]) -> NflData {
        let mut nfl = NflData::in_memory_at(NOW).await.expect("in-memory handle");
        let client = tank01_data::Tank01Client::new(
            Tank01Config::new(Secret::new("key"))
                .with_base_url(server.uri())
                .with_timeout(Duration::from_secs(5)),
        )
        .expect("client");
        nfl.projections = ProjectionState::configured(client);
        for week in weeks {
            let csv = format!(
                "{SALARIES_HEADER}9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX\n"
            );
            let rows = salaries::parse_fanduel_csv(&nfl.fanduel, *week, csv.as_bytes())
                .expect("parse salaries");
            salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
                .await
                .expect("save salaries");
        }
        nfl
    }

    fn body(label: SeasonWeek, rushing_yards: &str) -> serde_json::Value {
        json!({"statusCode": 200, "body": {
            "season": label.season.0.to_string(),
            "week": label.week.0.to_string(),
            "playerProjections": {"ESPN-MACK": {
                "playerID": "ESPN-MACK", "team": "KC", "Rushing": {"rushYds": rushing_yards}
            }},
            "teamDefenseProjections": {"BUF": {"teamAbv": "BUF", "sacks": "3"}}
        }})
    }

    async fn respond(server: &MockServer, week: SeasonWeek, body: serde_json::Value, times: u64) {
        Mock::given(method("GET"))
            .and(path("/getNFLProjections"))
            .and(query_param("week", week.week.0.to_string()))
            .and(query_param("archiveSeason", week.season.0.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(times)
            .mount(server)
            .await;
    }

    fn mack() -> ProjectionSubject {
        ProjectionSubject::Player {
            espn_id: "ESPN-MACK".into(),
        }
    }

    #[tokio::test]
    async fn missing_weeks_of_the_season_are_fetched_once_and_stored_weeks_never() {
        let server = MockServer::start().await;
        respond(&server, FILLS, body(FILLS, "100"), 1).await;
        respond(&server, PAST_SEASON, body(PAST_SEASON, "100"), 0).await;
        respond(&server, STORED, body(STORED, "50"), 0).await;
        let no_rows = json!({"body": {"playerProjections": {}, "teamDefenseProjections": {}}});
        respond(&server, EMPTY, no_rows, 1).await;
        let nfl = handle(&server, &[PAST_SEASON, FILLS, STORED, EMPTY]).await;
        let stored = ProjectionUpdate {
            subject: mack(),
            points: 1.0,
            points_allowed: None,
            frozen: false,
        };
        projections::save(&nfl.store, STORED, &[stored], NOW)
            .await
            .expect("seed a stored week");

        assert_eq!(
            nfl.backfill_projections(false).await.expect("backfill"),
            ProjectionFill {
                weeks: 2,
                rows: 2,
                failed: 0
            },
            "a week Tank01 has no rows for still counts as fetched"
        );
        let season = projections::for_season(nfl.store.reader(), Season(2026))
            .await
            .unwrap();
        assert_eq!(
            season.get(&(FILLS, mack())).map(|row| row.points),
            Some(10.0),
            "a missing week fills"
        );
        assert_eq!(
            season.get(&(STORED, mack())).map(|row| row.points),
            Some(1.0),
            "a week with rows is never refetched"
        );

        assert_eq!(
            nfl.backfill_projections(true)
                .await
                .expect("second backfill"),
            ProjectionFill::default(),
            "nothing is fetched twice"
        );
    }

    #[tokio::test]
    async fn a_mislabelled_week_is_rejected_and_retried_after_a_backoff() {
        let server = MockServer::start().await;
        respond(&server, MISLABELLED, body(PAST_SEASON, "100"), 2).await;
        let nfl = handle(&server, &[MISLABELLED]).await;
        let failed = ProjectionFill {
            weeks: 0,
            rows: 0,
            failed: 1,
        };

        assert_eq!(nfl.backfill_projections(false).await.unwrap(), failed);
        assert_eq!(
            nfl.backfill_projections(false).await.unwrap(),
            ProjectionFill::default(),
            "an automatic run right after a failure waits out the backoff"
        );
        assert_eq!(
            nfl.backfill_projections(true).await.unwrap(),
            failed,
            "a manual run retries at once"
        );
        assert!(
            projections::weeks(nfl.store.reader())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn the_admin_action_fills_missing_weeks() {
        let server = MockServer::start().await;
        respond(&server, FILLS, body(FILLS, "100"), 1).await;
        let nfl = std::sync::Arc::new(handle(&server, &[PAST_SEASON, FILLS]).await);
        let admin = axum_test::TestServer::new(axum::Router::new().nest(
            "/nfl-data-admin",
            crate::web::router::<()>(
                std::sync::Arc::clone(&nfl),
                crate::AdminConfig {
                    season: nfl.season(),
                    now_override: None,
                },
            ),
        ));

        let page = admin.get("/nfl-data-admin/nflverse").await.text();
        assert!(page.contains("<span>Weeks without projections: 1</span>"));
        let response = admin
            .post("/nfl-data-admin/nflverse/fill-missing-projections")
            .add_header("HX-Request", "true")
            .await;
        assert_eq!(
            response.text().trim(),
            "<span>Weeks without projections: 0</span> <span>Filled: 1 weeks, 2 rows</span>"
        );
    }
}
