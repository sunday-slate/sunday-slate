use nfl_fakes::{FakeEspn, FakeSleeper, FakeTank01, Projections};
use nfl_model::{
    DefenseProjection, EspnPlayerId, Game, NflPlayerId, Player, PlayerProjection,
    ProjectedDefenseStats, ProjectedPlayerStats, Season, Week,
};
use time::macros::datetime;

use super::*;
use crate::store::player_link::{self, PlayerLink};
use crate::test::factories;
use crate::test::test_support::{TestNfl, espn_config, poll_until, sleeper_config};
use crate::{NflDataConfig, salaries};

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

async fn fixture(configure: impl FnOnce(&mut NflDataConfig)) -> TestNfl {
    let nfl = TestNfl::new_with(WEEK.season, configure).await;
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
    nfl.import(
        &[
            player("00-MACK", "7001", "Mack Runner", TeamAbbr::KC),
            player("00-GIANT", "7002", "Giant Back", TeamAbbr::NYG),
            player("00-NOPROJ", "7003", "Nobody Projects", TeamAbbr::NYG),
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
    .await;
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
        fd_player_id: Some(fd_player_id),
        gsis_player_id: gsis.into(),
        espn_player_id: Some(espn.into()),
    };
    player_link::save_links(
        &nfl.store,
        &[
            link(1, "00-MACK", "7001"),
            link(2, "00-GIANT", "7002"),
            link(3, "00-NOPROJ", "7003"),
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

fn reports(rushing_yards: f64, sacks: f64) -> WeekReports {
    let rusher = |espn: &str, team| PlayerProjection {
        espn_id: EspnPlayerId(espn.into()),
        name: String::new(),
        team,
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
    let report = ProjectionReport {
        players: vec![
            // The report still lists Mack with the team he left; his salaried KC game decides.
            rusher("7001", Some(TeamAbbr::NYG)),
            rusher("7002", Some(TeamAbbr::NYG)),
            rusher("7004", None),
        ],
        defenses: vec![defense(TeamAbbr::BUF), defense(TeamAbbr::NYG)],
    };
    WeekReports {
        season_week: WEEK,
        by_espn_id: Some(report),
        sleeper: None,
    }
}

#[tokio::test]
async fn projections_attach_to_salaried_players_and_freeze_at_kickoff() {
    let nfl = fixture(|_| ()).await;
    let before_kickoff = datetime!(2026-10-04 12:00 UTC);
    let adrift = ProjectionSubject::Player {
        espn_id: "7004".into(),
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
            update(mack_subject(), 9.0),
            update(adrift.clone(), 3.0),
            update(ProjectionSubject::Defense(TeamAbbr::NYG), 5.0),
        ],
        before_kickoff,
    )
    .await
    .expect("seed the pregame rows");

    nfl.store_projections(&reports(120.0, 5.0), NOW)
        .await
        .expect("store the report");
    nfl.rebuild_snapshot().await.expect("rebuild");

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

fn mack() -> Player {
    Player {
        espn_id: Some("7001".into()),
        position: Some("RB".into()),
        ..factories::player("00-MACK", "Mack Runner")
    }
}

fn mack_subject() -> ProjectionSubject {
    ProjectionSubject::Player {
        espn_id: "7001".into(),
    }
}

/// Mack for a point per 10 yards, and Buffalo's defense for its sacks and the 4 points for
/// allowing 10.
fn projections_of(
    player: &Player,
    season_week: SeasonWeek,
    rushing_yards: f64,
    sacks: f64,
) -> Projections<'_> {
    Projections {
        season_week,
        player,
        rushing_yards,
        defense: TeamAbbr::BUF,
        sacks,
    }
}

#[tokio::test]
async fn the_projection_is_the_average_of_the_sources_that_answer() {
    for (espn_answers, sleeper_answers, expected) in [
        (true, true, (8.0, 6.0)),
        (true, false, (10.0, 7.0)),
        (false, true, (6.0, 5.0)),
    ] {
        let (espn, sleeper) = tokio::join!(FakeEspn::start(), FakeSleeper::start());
        if espn_answers {
            espn.project(&projections_of(&mack(), WEEK, 100.0, 3.0));
        }
        if sleeper_answers {
            sleeper.project(&projections_of(&mack(), WEEK, 60.0, 1.0));
        }
        let nfl = fixture(|config| {
            config.espn = Some(espn_config(&espn));
            config.sleeper = Some(sleeper_config(&sleeper));
        })
        .await;
        nfl.store
            .write_tx(async |conn| {
                sqlx::query(
                    "UPDATE player_links SET sleeper_player_id = 'sleeper-' || gsis_player_id",
                )
                .execute(conn)
                .await
            })
            .await
            .unwrap();

        nfl.start_background_tasks();
        let projected = || {
            let snapshot = nfl.snapshot();
            let slate = snapshot.slates().next().expect("a slate").id;
            let player = snapshot.player(&slate, &NflPlayerId("00-MACK".into()))?;
            let defense = snapshot.defense(&slate, &TeamAbbr::BUF)?;
            player.projected_points.zip(defense.projected_points)
        };
        poll_until("the projections are published", async || {
            projected().is_some()
        })
        .await;
        assert_eq!(projected(), Some(expected));
    }
}

mod backfill {
    use tank01_data::Tank01Config;
    use utils::Secret;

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
    const WILD_CARD: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(19),
    };

    struct Fakes {
        espn: FakeEspn,
        sleeper: FakeSleeper,
        tank01: FakeTank01,
    }

    impl Fakes {
        async fn start() -> Self {
            let (espn, sleeper, tank01) =
                tokio::join!(FakeEspn::start(), FakeSleeper::start(), FakeTank01::start());
            Self {
                espn,
                sleeper,
                tank01,
            }
        }
    }

    async fn handle(fakes: &Fakes, tank01_key: Option<&str>, weeks: &[SeasonWeek]) -> TestNfl {
        let nfl = TestNfl::new_with(WEEK.season, |config| {
            config.espn = Some(espn_config(&fakes.espn));
            config.sleeper = Some(sleeper_config(&fakes.sleeper));
            config.tank01 = tank01_key
                .map(|key| Tank01Config::new(Secret::new(key)).with_base_url(fakes.tank01.uri()));
        })
        .await;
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

    /// Mack's stored points in each week that has any.
    async fn stored(nfl: &TestNfl) -> Vec<(u8, f64)> {
        let mut weeks: Vec<_> = projections::for_season(nfl.store.reader(), Season(2026))
            .await
            .unwrap()
            .into_iter()
            .filter(|((_, subject), _)| *subject == mack_subject())
            .map(|((week, _), row)| (week.week.0, row.points))
            .collect();
        weeks.sort_by_key(|(week, _)| *week);
        weeks
    }

    #[tokio::test]
    async fn missing_weeks_of_the_season_are_fetched_once_and_stored_weeks_never() {
        let fakes = Fakes::start().await;
        fakes
            .espn
            .project(&projections_of(&mack(), FILLS, 100.0, 3.0));
        let nfl = handle(&fakes, None, &[PAST_SEASON, FILLS, STORED, EMPTY]).await;
        let old = ProjectionUpdate {
            subject: mack_subject(),
            points: 1.0,
            points_allowed: None,
            frozen: false,
        };
        projections::save(&nfl.store, STORED, &[old], NOW)
            .await
            .expect("seed a stored week");

        assert_eq!(
            nfl.backfill_projections(false).await.expect("backfill"),
            ProjectionFill {
                weeks: 2,
                rows: 2,
                failed: 0
            },
            "a week without projections still counts as fetched"
        );
        assert_eq!(stored(&nfl).await, [(2, 10.0), (3, 1.0)]);
        let requests = fakes.espn.request_count().await;
        assert_eq!(
            nfl.backfill_projections(true)
                .await
                .expect("second backfill"),
            ProjectionFill::default(),
        );
        assert_eq!(fakes.espn.request_count().await, requests);
    }

    #[tokio::test]
    async fn a_failed_week_is_retried_after_a_backoff() {
        let fakes = Fakes::start().await;
        let nfl = handle(&fakes, None, &[FILLS]).await;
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
    }

    #[tokio::test]
    async fn tank01_projects_the_playoffs_and_nothing_else() {
        let fakes = Fakes::start().await;
        fakes
            .espn
            .project(&projections_of(&mack(), FILLS, 100.0, 3.0));
        fakes
            .tank01
            .project(&projections_of(&mack(), WILD_CARD, 50.0, 3.0));

        let nfl = handle(&fakes, None, &[FILLS, WILD_CARD]).await;
        nfl.backfill_projections(false).await.unwrap();
        assert_eq!(stored(&nfl).await, [(2, 10.0)]);
        assert_eq!(fakes.espn.request_count().await, 1);
        assert!(nfl.weeks_without_projections().await.unwrap().is_empty());

        let nfl = handle(&fakes, Some("key"), &[FILLS, WILD_CARD]).await;
        nfl.backfill_projections(false).await.unwrap();
        assert_eq!(stored(&nfl).await, [(2, 10.0), (19, 5.0)]);
        assert_eq!(fakes.tank01.request_count().await, 1);
    }

    #[tokio::test]
    async fn the_admin_action_fills_missing_weeks() {
        let fakes = Fakes::start().await;
        fakes
            .espn
            .project(&projections_of(&mack(), FILLS, 100.0, 3.0));
        let nfl = handle(&fakes, None, &[PAST_SEASON, FILLS]).await;
        let admin = axum_test::TestServer::new(axum::Router::new().nest(
            "/nfl-data-admin",
            crate::web::router::<()>(std::sync::Arc::clone(&nfl)),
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

#[tokio::test]
async fn espn_projects_the_week() {
    let week = SeasonWeek::new(Season(2026), Week(16)).unwrap();
    let (espn, sleeper) = tokio::join!(FakeEspn::start(), FakeSleeper::start());
    espn.set_fantasy(include_str!("../espn/samples/fantasy.json"));
    let nfl = TestNfl::new_with(week.season, |config| {
        config.espn = Some(espn_config(&espn));
        config.sleeper = Some(sleeper_config(&sleeper));
    })
    .await;
    nfl.projections.set_week(Some(week));
    nfl.start_background_tasks();
    let stored = async || {
        projections::for_season(nfl.store.reader(), week.season)
            .await
            .unwrap()
    };
    poll_until("ESPN's projections are stored", async || {
        !stored().await.is_empty()
    })
    .await;
    let stored = stored().await;
    assert_eq!(stored.len(), 7);

    let points = |subject| {
        let stored = &stored[&(week, subject)];
        (
            (stored.points * 100.0).round() / 100.0,
            stored.points_allowed.map(f64::round),
        )
    };
    let henry = ProjectionSubject::Player {
        espn_id: "3043078".into(),
    };
    assert_eq!(points(henry), (14.21, None));
    let browns = ProjectionSubject::Defense(TeamAbbr::CLE);
    assert_eq!(points(browns), (6.59, Some(19.0)));
}
