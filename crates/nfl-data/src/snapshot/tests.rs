//! Snapshot build tests.

use crate::salaries;
use sqlx::{AssertSqlSafe, Error as SqlxError};
use std::collections::HashSet;
use std::str::FromStr;
use std::sync::Arc;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use time::OffsetDateTime;
use time::macros::datetime;
use utils::background::RunnerState;

use super::{BaseSnapshot, SalariedPlayers, select_current_slate_id};
use crate::salaried_players::{SalariedPlayer, SalariedPlayersBySlot, WeeklyStats};
use crate::scoring::{score_defense, score_player};
use crate::slates::{self, Slate, SlateId, SlateStatus};
use crate::store::player_link::{self, PlayerLink};
use crate::test::factories::{buf_player_stats, player_stats, team_stats};
use crate::test::test_support::TestNfl;
use crate::{
    Game, NflData, NflDataConfig, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr,
    TeamWeekStats, Week,
};
use nfl_model::{
    DfsPosition, DfsPositionSlotType, EspnPlayerId, InjuryDesignation, InjuryEntry, InjuryReport,
    NflPlayerId, PlayerOrDefenseId,
};

const SEASON: Season = Season(2026);
const PREVIOUS_SEASON: Season = Season(2025);
const SEASON_WEEK_5: SeasonWeek = SeasonWeek {
    season: SEASON,
    week: Week(5),
};
const PREVIOUS_WEEK_5: SeasonWeek = SeasonWeek {
    season: PREVIOUS_SEASON,
    week: Week(5),
};
/// Before the season's opening Monday, so the seeded slates stay tentative.
const PINNED_NOW: OffsetDateTime = datetime!(2026-09-01 12:00 UTC);

const SALARIES_CSV: &str = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX
9002-2,RB,Zack,Zack Back,Backer,,0,9000,KC@BUF,BUF,KC,,,,,,RB/FLEX
9003-3,WR,Gamma,Gamma Catch,Catcher,,0,12000,KC@BUF,KC,BUF,,,,,,WR/FLEX
9004-4,D,Buffalo,Buffalo Bills,Bills,,0,4900,KC@BUF,BUF,KC,,,,,,DEF
9005-5,D,Kansas,Kansas City Chiefs,Chiefs,,0,4800,KC@BUF,KC,BUF,,,,,,DEF
";

/// The previous season carries one resolvable DST salary: its slate would
/// qualify if the build ignored the configured season.
const PREVIOUS_SEASON_SALARIES_CSV: &str = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9006-6,D,Kansas,Kansas City Chiefs,Chiefs,,0,4900,KC@BUF,KC,BUF,,,,,,DEF
";

fn week_5(season: Season) -> SeasonWeek {
    SeasonWeek {
        season,
        week: Week(5),
    }
}

fn main_slate_id(season: Season) -> SlateId {
    SlateId(i64::from(week_5(season).encode()) * 10 + 1)
}

/// KC at BUF.
fn game(season_week: SeasonWeek, kickoff: OffsetDateTime) -> Game {
    Game {
        game_id: format!("{}_{:02}_BUF_KC", season_week.season, season_week.week.0),
        season_week,
        kickoff: Some(kickoff),
        home_team: TeamAbbr::BUF,
        away_team: TeamAbbr::KC,
        home_score: None,
        away_score: None,
    }
}

fn week_5_game() -> Game {
    game(SEASON_WEEK_5, datetime!(2026-10-04 17:00 UTC))
}

fn player(gsis_id: &str, name: &str, position: &str, team: TeamAbbr) -> Player {
    Player {
        gsis_id: gsis_id.into(),
        espn_id: None,
        full_name: name.into(),
        first_name: None,
        last_name: None,
        position: Some(position.into()),
        latest_team: Some(team),
        headshot_url: None,
    }
}

fn seeded_players() -> Vec<Player> {
    vec![
        player("00-MACK", "Mack Runner", "RB", TeamAbbr::KC),
        player("00-ZACK", "Zack Back", "RB", TeamAbbr::BUF),
        player("00-GAMMA", "Gamma Catch", "WR", TeamAbbr::KC),
    ]
}

fn seeded_links() -> Vec<PlayerLink> {
    vec![
        PlayerLink {
            fd_player_id: 1,
            gsis_player_id: "00-MACK".into(),
            espn_player_id: None,
        },
        PlayerLink {
            fd_player_id: 2,
            gsis_player_id: "00-ZACK".into(),
            espn_player_id: None,
        },
        PlayerLink {
            fd_player_id: 3,
            gsis_player_id: "00-GAMMA".into(),
            espn_player_id: None,
        },
    ]
}

fn mack_week_stats(week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        rushing_attempts: 1,
        rushing_yards: 150,
        rushing_tds: 1,
        ..player_stats("00-MACK", week)
    }
}

fn kc_week_stats(week: u8) -> TeamWeekStats {
    TeamWeekStats {
        sacks: 3,
        interceptions: 1,
        points_allowed: 10,
        ..team_stats(TeamAbbr::KC, TeamAbbr::BUF, week)
    }
}

fn buf_week_stats(week: u8) -> TeamWeekStats {
    TeamWeekStats {
        points_allowed: 24,
        ..team_stats(TeamAbbr::BUF, TeamAbbr::KC, week)
    }
}

async fn save_salaries(nfl: &NflData, week: SeasonWeek, csv: &str) {
    let rows =
        salaries::parse_fanduel_csv(&nfl.fanduel, week, csv.as_bytes()).expect("parse salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");
}

async fn populate_slates(nfl: &NflData, now: OffsetDateTime) {
    slates::populate_at(&nfl.nflverse, &nfl.store, nfl.season(), now)
        .await
        .expect("populate slates");
}

/// The week 5 slate with its salaried players, their links, and the stats of the week before.
async fn fixture() -> TestNfl {
    let nfl = TestNfl::new(SEASON).await;
    let week_4 = SeasonWeek {
        week: Week(4),
        ..SEASON_WEEK_5
    };
    let games = [game(week_4, datetime!(2026-09-27 17:00 UTC)), week_5_game()];
    nfl.import(&seeded_players(), &games).await;
    save_salaries(&nfl, SEASON_WEEK_5, SALARIES_CSV).await;
    player_link::save_links(&nfl.store, &seeded_links())
        .await
        .expect("save links");
    nfl.import_stats(
        &[mack_week_stats(4)],
        &[kc_week_stats(4), buf_week_stats(4)],
    )
    .await;
    populate_slates(&nfl, PINNED_NOW).await;
    nfl
}

fn names(players: &[SalariedPlayer]) -> Vec<&str> {
    players.iter().map(|player| player.name.as_str()).collect()
}

/// A raw connection to a database file the handle's pools do not own.
async fn raw_pool(url: &str) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::from_str(url)
                .expect("valid url")
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await
        .expect("raw connection")
}

async fn drop_table(url: &str, table: &'static str) {
    let pool = raw_pool(url).await;
    sqlx::query(AssertSqlSafe(format!("DROP TABLE {table}")))
        .execute(&pool)
        .await
        .expect("drop table");
    pool.close().await;
}

async fn table_definition(url: &str, table: &'static str) -> String {
    let pool = raw_pool(url).await;
    let sql: String =
        sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("table definition");
    pool.close().await;
    sql
}

async fn recreate_table(url: &str, definition: &str) {
    let pool = raw_pool(url).await;
    sqlx::raw_sql(AssertSqlSafe(definition.to_owned()))
        .execute(&pool)
        .await
        .expect("recreate table");
    pool.close().await;
}

#[tokio::test]
async fn build_uses_the_configured_seasons_salaried_slates() {
    let last_season = TestNfl::new(PREVIOUS_SEASON).await;
    last_season
        .import(
            &[],
            &[game(PREVIOUS_WEEK_5, datetime!(2025-10-05 17:00 UTC))],
        )
        .await;
    save_salaries(&last_season, PREVIOUS_WEEK_5, PREVIOUS_SEASON_SALARIES_CSV).await;
    populate_slates(&last_season, PINNED_NOW).await;
    let previous_id = main_slate_id(PREVIOUS_SEASON);
    let snapshot = BaseSnapshot::build(&last_season).await.expect("build");
    assert!(snapshot.slate(&previous_id).is_some());
    assert_eq!(snapshot.games_for_slate(&previous_id).len(), 1);

    // The next sync would delete last season's game, so check before it.
    let nfl = NflData::connect(NflDataConfig {
        season: SEASON,
        ..last_season.config.clone()
    })
    .await
    .expect("connect in the new season");
    assert!(
        slates::by_id(&nfl, &previous_id)
            .await
            .expect("by id")
            .is_some()
    );
    let snapshot = nfl.snapshot();
    assert_eq!(snapshot.slates().count(), 0);
    assert!(
        snapshot.games_for_slate(&previous_id).is_empty(),
        "a stored slate outside the configured season has no games"
    );
}

#[tokio::test]
async fn build_sorts_and_describes_a_slates_salaried_players() {
    let nfl = fixture().await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    let main_id = main_slate_id(SEASON);

    assert_eq!(
        snapshot.slates().map(|slate| slate.id).collect::<Vec<_>>(),
        [main_id]
    );
    let slate = snapshot.slate(&main_id).expect("week 5 slate");
    assert_eq!(slate.name, "Week 5");
    assert_eq!(slate.kickoff, Some(datetime!(2026-10-04 17:00 UTC)));

    // Buckets sort by salary descending, then name.
    let rb = snapshot
        .salaried_players_for_position(&main_id, &DfsPositionSlotType::Position(DfsPosition::Rb));
    assert_eq!(names(rb), ["Mack Runner", "Zack Back"]);
    let flex = snapshot.salaried_players_for_position(&main_id, &DfsPositionSlotType::Flex);
    assert_eq!(names(flex), ["Gamma Catch", "Mack Runner", "Zack Back"]);
    let dst = snapshot
        .salaried_players_for_position(&main_id, &DfsPositionSlotType::Position(DfsPosition::Dst));
    assert_eq!(names(dst), ["BUF DST", "KC DST"]);

    // Lookups carry salary, the resolved game, and the preceding averages.
    let mack = snapshot
        .player(&main_id, &NflPlayerId("00-MACK".into()))
        .expect("mack is built");
    assert_eq!((mack.salary, mack.games_played), (9000, 1));
    assert_eq!(mack.fppg, score_player(&mack_week_stats(4)).total);
    assert_eq!(mack.game.game_id, "2026_05_BUF_KC");
    assert_eq!(
        (mack.game.home_team, mack.game.away_team),
        (TeamAbbr::BUF, TeamAbbr::KC)
    );
    let kc = snapshot.defense(&main_id, &TeamAbbr::KC).expect("kc dst");
    assert_eq!(kc.salary, 4800);
    assert_eq!(kc.fppg, score_defense(&kc_week_stats(4)).total);
    let buf = snapshot
        .salaried_player(&main_id, &PlayerOrDefenseId::Defense(TeamAbbr::BUF))
        .expect("buf dst");
    assert_eq!((buf.salary, buf.games_played, buf.fppg), (4900, 1, 0.0));
}

#[tokio::test]
async fn games_for_slate_does_not_require_salaries() {
    let nfl = TestNfl::new(SEASON).await;
    // Games only: no players, links, or salaries.
    nfl.import(&[], &[week_5_game()]).await;
    populate_slates(&nfl, PINNED_NOW).await;

    nfl.rebuild_snapshot().await.expect("rebuild");
    let snapshot = nfl.snapshot();
    drop(nfl);

    let main_id = main_slate_id(SEASON);
    assert!(
        snapshot.slate(&main_id).is_none(),
        "without salaried players the slate is not exposed"
    );
    let games = snapshot.games_for_slate(&main_id);
    assert_eq!(games.len(), 1, "the stored membership resolves one game");
    let game = &games[0];
    assert_eq!(game.game_id, "2026_05_BUF_KC");
    assert_eq!(game.kickoff, Some(datetime!(2026-10-04 17:00 UTC)));
    assert_eq!(
        (game.home_team, game.away_team),
        (TeamAbbr::BUF, TeamAbbr::KC)
    );
}

#[tokio::test]
async fn games_for_slate_is_empty_for_absent_slates() {
    let nfl = fixture().await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");

    assert!(
        snapshot.games_for_slate(&main_slate_id(SEASON)).len() == 1,
        "the configured season's slate carries its game"
    );
    assert!(
        snapshot.games_for_slate(&SlateId(-1)).is_empty(),
        "an unknown id has no games"
    );
    assert!(!snapshot.stats_available(&SlateId(-1)));
    assert!(!BaseSnapshot::default().stats_available(&main_slate_id(SEASON)));
}

#[tokio::test]
async fn connect_populates_slates_before_the_initial_snapshot() {
    let first = fixture().await;
    let main_id = main_slate_id(SEASON);

    // Empty the slate tables: the next connect must repopulate before it
    // can build a snapshot containing this slate.
    first
        .store
        .write_tx(async |conn| {
            sqlx::query("DELETE FROM slate_games")
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM slates")
                .execute(&mut *conn)
                .await?;
            Ok::<(), SqlxError>(())
        })
        .await
        .expect("clear slate rows");
    assert!(
        slates::by_id(&first, &main_id)
            .await
            .expect("by id")
            .is_none(),
        "the slate rows are gone"
    );

    let nfl = NflData::connect(first.config.clone())
        .await
        .expect("reconnect");
    let snapshot = nfl.snapshot();
    assert!(
        snapshot.slate(&main_id).is_some(),
        "connect populated the slates before the initial build"
    );
    assert!(
        snapshot
            .player(&main_id, &NflPlayerId("00-MACK".into()))
            .is_some(),
        "the initial build resolved the stored salaries and links"
    );
    assert!(
        matches!(
            nfl.nflverse.refresh_status(),
            RunnerState::Idle { last: None }
        ),
        "construction started no background refresh"
    );
}

#[tokio::test]
async fn connect_propagates_population_and_build_errors() {
    // Population fails on the missing membership table.
    let nfl = TestNfl::new(SEASON).await;
    drop_table(&nfl.config.database_url, "slate_games").await;
    let Err(error) = NflData::connect(nfl.config.clone()).await else {
        panic!("population failure must be a connection error");
    };
    assert!(
        error.to_string().contains("slate_games"),
        "the failure is the broken slate store: {error}"
    );

    // The build fails on the missing players table.
    let nfl = fixture().await;
    drop_table(&nfl.config.nflverse_database_url, "players").await;
    let Err(error) = NflData::connect(nfl.config.clone()).await else {
        panic!("build failure must be a connection error");
    };
    assert!(
        error.to_string().contains("players"),
        "the failure is the broken nflverse source: {error}"
    );
}

#[tokio::test]
async fn a_failed_rebuild_keeps_the_published_snapshot() {
    let nfl = fixture().await;
    nfl.rebuild_snapshot().await.expect("rebuild");
    let published = nfl.snapshot();
    let main_id = main_slate_id(SEASON);
    assert!(
        published
            .player(&main_id, &NflPlayerId("00-MACK".into()))
            .is_some()
    );

    // Break a source the build reads: the rebuild fails and readers keep the
    // snapshot they already hold.
    let definition = table_definition(&nfl.config.nflverse_database_url, "players").await;
    drop_table(&nfl.config.nflverse_database_url, "players").await;
    assert!(nfl.rebuild_snapshot().await.is_err());
    assert!(
        Arc::ptr_eq(&published, &nfl.snapshot()),
        "the failed build left the publication alone"
    );

    // Repairing the source lets the next request publish again.
    recreate_table(&nfl.config.nflverse_database_url, &definition).await;
    nfl.rebuild_snapshot().await.expect("the next build");
    assert!(!Arc::ptr_eq(&published, &nfl.snapshot()));
}

#[tokio::test]
async fn published_snapshot_carries_multiday_and_eastern_status() {
    let nfl = TestNfl::new(SEASON).await;
    let week = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    let games = vec![
        Game {
            game_id: "2026_19_BUF_KC".into(),
            season_week: week,
            kickoff: Some(datetime!(2027-01-09 21:00 UTC)),
            home_team: TeamAbbr::KC,
            away_team: TeamAbbr::BUF,
            home_score: None,
            away_score: None,
        },
        Game {
            game_id: "2026_19_GB_DET".into(),
            season_week: week,
            kickoff: Some(datetime!(2027-01-10 18:00 UTC)),
            home_team: TeamAbbr::DET,
            away_team: TeamAbbr::GB,
            home_score: None,
            away_score: None,
        },
    ];
    nfl.import(&[], &games).await;
    let csv = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9101-1,D,Kansas,Kansas City Chiefs,Chiefs,,0,4800,BUF@KC,KC,BUF,,,,,,DEF
9102-2,D,Detroit,Detroit Lions,Lions,,0,4700,GB@DET,DET,GB,,,,,,DEF
";
    save_salaries(&nfl, week, csv).await;
    populate_slates(&nfl, datetime!(2027-01-01 12:00 UTC)).await;
    nfl.rebuild_snapshot().await.expect("rebuild");

    let main_id = SlateId(i64::from(week.encode()) * 10 + 1);
    let snapshot = nfl.snapshot();
    let slate = snapshot.slate(&main_id).expect("the salaried week's slate");
    assert_eq!(slate.kickoff, Some(datetime!(2027-01-09 21:00 UTC)));
    assert!(slate.multiday, "Saturday and Sunday span two Eastern dates");
    assert!(
        snapshot.slates().any(|candidate| candidate.id == main_id),
        "the published slate set resolves the same id"
    );
    assert_eq!(
        snapshot.current_slate().map(|candidate| candidate.id),
        Some(main_id),
        "the multiday slate is the current one"
    );

    assert!(slate.upcoming(datetime!(2027-01-09 20:00 UTC)));
    assert!(!slate.locked(datetime!(2027-01-09 20:00 UTC)));
    assert!(slate.live(datetime!(2027-01-10 20:00 UTC)));
    assert_eq!(
        slate.status(datetime!(2027-01-11 05:00 UTC)),
        SlateStatus::Finished
    );
}

#[tokio::test]
async fn player_attachments_distinguish_missing_and_zero_rows() {
    let nfl = fixture().await;
    let row = mack_week_stats(5);
    nfl.import_stats(
        &[mack_week_stats(4), row.clone(), player_stats("00-GAMMA", 5)],
        &[kc_week_stats(4), buf_week_stats(4)],
    )
    .await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    let main_id = main_slate_id(SEASON);
    let attachment = |id: &str| {
        snapshot
            .player(&main_id, &NflPlayerId(id.into()))
            .expect("salaried player")
            .scored_stats
            .as_ref()
    };

    let scored = attachment("00-MACK").expect("week 5 row");
    assert_eq!(scored.stats, WeeklyStats::Player(row.clone()));
    assert_eq!(scored.score, score_player(&row));
    let zero = attachment("00-GAMMA").expect("zero row still attaches");
    assert_eq!(zero.score.total, 0.0);
    assert!(zero.score.lines.is_empty());
    assert!(attachment("00-ZACK").is_none());
    for team in [TeamAbbr::KC, TeamAbbr::BUF] {
        assert!(
            snapshot
                .defense(&main_id, &team)
                .unwrap()
                .scored_stats
                .is_none()
        );
    }
}

#[tokio::test]
async fn availability_requires_both_teams_but_not_every_player() {
    let nfl = fixture().await;
    let main_id = main_slate_id(SEASON);
    let row = kc_week_stats(5);
    let players = [player_stats("00-OTHER-KC", 5), buf_player_stats(5)];
    let teams = [row.clone(), buf_week_stats(5)];
    nfl.import_stats(&players[..1], &teams).await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    assert!(!snapshot.stats_available(&main_id));
    let scored = snapshot
        .defense(&main_id, &TeamAbbr::KC)
        .unwrap()
        .scored_stats
        .as_ref()
        .unwrap();
    assert_eq!(scored.stats, WeeklyStats::Defense(row.clone()));
    assert_eq!(scored.score, score_defense(&row));

    nfl.import_stats(&players, &teams).await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    assert!(snapshot.stats_available(&main_id));
    assert!(
        snapshot
            .player(&main_id, &NflPlayerId("00-MACK".into()))
            .unwrap()
            .scored_stats
            .is_none()
    );
}

#[tokio::test]
async fn scored_stats_use_each_slates_own_week() {
    let nfl = TestNfl::new(SEASON).await;
    let wild_card = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    let games = [
        week_5_game(),
        game(wild_card, datetime!(2027-01-09 21:00 UTC)),
    ];
    nfl.import(&seeded_players(), &games).await;
    for week in [SEASON_WEEK_5, wild_card] {
        save_salaries(&nfl, week, SALARIES_CSV).await;
    }
    player_link::save_links(&nfl.store, &seeded_links())
        .await
        .expect("save links");
    let mack_wild_card = PlayerWeekStats {
        rushing_yards: 50,
        ..player_stats("00-MACK", 19)
    };
    nfl.import_stats(&[mack_week_stats(5), mack_wild_card], &[kc_week_stats(5)])
        .await;
    populate_slates(&nfl, PINNED_NOW).await;
    nfl.rebuild_snapshot().await.expect("rebuild");

    let snapshot = nfl.snapshot();
    let mack_id = NflPlayerId("00-MACK".into());
    for (week, yards, total) in [(SEASON_WEEK_5, 150, 24.0), (wild_card, 50, 5.0)] {
        let slate_id = SlateId(i64::from(week.encode()) * 10 + 1);
        let mack = snapshot
            .player(&slate_id, &mack_id)
            .expect("mack is on both slates");
        let scored = mack.scored_stats.as_ref().expect("mack's own week row");
        let WeeklyStats::Player(row) = &scored.stats else {
            panic!("a player salary attaches a player row");
        };
        assert_eq!(
            (row.season_week.week, row.rushing_yards),
            (week.week, yards)
        );
        assert!((scored.score.total - total).abs() < 1e-9, "{scored:?}");
    }
}

#[tokio::test]
async fn same_week_slates_become_available_independently() {
    const WEEK_12: SeasonWeek = SeasonWeek {
        season: SEASON,
        week: Week(12),
    };
    const WEEK_13: SeasonWeek = SeasonWeek {
        season: SEASON,
        week: Week(13),
    };

    let nfl = TestNfl::new(SEASON).await;
    let games = [
        week_5_game(),
        game(WEEK_12, datetime!(2026-11-29 18:00 UTC)),
        Game {
            game_id: "2026_12_GB_DET".into(),
            home_team: TeamAbbr::DET,
            away_team: TeamAbbr::GB,
            home_score: Some(24),
            away_score: Some(17),
            ..game(WEEK_12, datetime!(2026-11-26 21:25 UTC))
        },
        Game {
            home_team: TeamAbbr::KC,
            away_team: TeamAbbr::BUF,
            ..game(WEEK_13, datetime!(2026-12-06 18:00 UTC))
        },
    ];
    let players = [
        player("00-MACK", "Mack Runner", "RB", TeamAbbr::KC),
        player("00-HOLIDAY", "Holly Runner", "RB", TeamAbbr::DET),
    ];
    nfl.import(&players, &games).await;
    let week_5_id = main_slate_id(SEASON);
    save_salaries(&nfl, SEASON_WEEK_5, SALARIES_CSV).await;
    player_link::save_links(
        &nfl.store,
        &[
            PlayerLink {
                fd_player_id: 1,
                gsis_player_id: "00-MACK".into(),
                espn_player_id: Some("ESPN-MACK".into()),
            },
            PlayerLink {
                fd_player_id: 6,
                gsis_player_id: "00-HOLIDAY".into(),
                espn_player_id: Some("ESPN-HOLIDAY".into()),
            },
        ],
    )
    .await
    .expect("save links");
    populate_slates(&nfl, PINNED_NOW).await;

    let snapshot = BaseSnapshot::build(&nfl)
        .await
        .expect("build before week 12 salaries");
    assert_eq!(
        snapshot
            .current_week_slates()
            .map(|slate| slate.id)
            .collect::<Vec<_>>(),
        [week_5_id],
        "a lone finished week is still the latest populated week"
    );
    assert_eq!(
        snapshot.current_slate().map(|slate| slate.id),
        Some(week_5_id)
    );

    let csv = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,KC@BUF,KC,BUF,,,,,,RB/FLEX
9205-6,RB,Holly,Holly Runner,Runner,,0,9000,GB@DET,DET,GB,,,,,,RB/FLEX
";
    save_salaries(&nfl, WEEK_12, csv).await;

    nfl.retain_injury_report_for_test(injury_report(vec![
        injury_entry(Some("ESPN-MACK"), "Mack Runner", InjuryDesignation::Out),
        injury_entry(Some("ESPN-HOLIDAY"), "Holly Runner", InjuryDesignation::Out),
    ]));

    let main_id = SlateId(i64::from(WEEK_12.encode()) * 10 + 1);
    let thanksgiving_id = SlateId(i64::from(WEEK_12.encode()) * 10);
    let week_13_id = SlateId(i64::from(WEEK_13.encode()) * 10 + 1);

    let week_12 = |team, opponent, game_id: &str| TeamWeekStats {
        game_id: game_id.into(),
        ..team_stats(team, opponent, 12)
    };
    let teams = [
        kc_week_stats(12),
        buf_week_stats(12),
        week_12(TeamAbbr::DET, TeamAbbr::GB, "2026_12_GB_DET"),
        week_12(TeamAbbr::GB, TeamAbbr::DET, "2026_12_GB_DET"),
    ];
    let players = [
        mack_week_stats(12),
        buf_player_stats(12),
        PlayerWeekStats {
            team: TeamAbbr::DET,
            opponent: Some(TeamAbbr::GB),
            ..player_stats("00-HOLIDAY", 12)
        },
        PlayerWeekStats {
            team: TeamAbbr::GB,
            opponent: Some(TeamAbbr::DET),
            ..player_stats("00-GB", 12)
        },
    ];
    // Both box scores, but only the Sunday player stats.
    nfl.import_stats(&players[..2], &teams).await;

    let thursday = BaseSnapshot::build(&nfl).await.expect("thanksgiving build");
    assert!(thursday.stats_available(&main_id));
    assert!(!thursday.stats_available(&thanksgiving_id));
    assert_eq!(
        thursday
            .current_week_slates()
            .map(|slate| slate.id)
            .collect::<Vec<_>>(),
        [thanksgiving_id, main_id],
        "the latest week's slates come back in ascending id order"
    );
    assert_eq!(
        thursday.current_slate().map(|slate| slate.id),
        Some(thanksgiving_id),
        "the first slate without official stats is current"
    );
    assert!(
        thursday.slate(&week_5_id).is_some(),
        "earlier populated weeks stay accessible"
    );
    assert!(
        thursday.slate(&week_13_id).is_none(),
        "the unpopulated main slate is not exposed"
    );
    assert_eq!(
        thursday.games_for_slate(&week_13_id).len(),
        1,
        "its stored games are still captured"
    );

    let mack = NflPlayerId("00-MACK".into());
    let holly = NflPlayerId("00-HOLIDAY".into());
    for (slate_id, id) in [(thanksgiving_id, &holly), (main_id, &mack)] {
        assert_eq!(
            thursday.player(&slate_id, id).unwrap().injury,
            Some(InjuryDesignation::Out)
        );
        let flex = thursday.salaried_players_for_position(&slate_id, &DfsPositionSlotType::Flex);
        assert_eq!(
            flex.iter()
                .find(|row| row.id.as_ref() == Some(id))
                .unwrap()
                .injury,
            Some(InjuryDesignation::Out)
        );
    }
    assert_eq!(
        thursday.player(&week_5_id, &mack).unwrap().injury,
        None,
        "an earlier week is not annotated"
    );

    // Only one side of the Thanksgiving player stats.
    nfl.import_stats(&players[..3], &teams).await;
    let partial = BaseSnapshot::build(&nfl).await.unwrap();
    assert!(partial.stats_available(&main_id));
    assert!(!partial.stats_available(&thanksgiving_id));
    assert_eq!(
        partial.current_slate().map(|slate| slate.id),
        Some(thanksgiving_id),
        "a slate stays current until its official stats publish"
    );

    // Player stats for both games.
    nfl.import_stats(&players, &teams).await;
    let scored = BaseSnapshot::build(&nfl)
        .await
        .expect("thanksgiving build with stats");
    assert!(scored.stats_available(&main_id));
    assert!(scored.stats_available(&thanksgiving_id));
    assert_eq!(
        scored.current_slate().map(|slate| slate.id),
        Some(main_id),
        "once every slate has official stats the week's last slate is current"
    );
    assert_eq!(
        thursday.current_slate().map(|slate| slate.id),
        Some(thanksgiving_id),
        "an earlier snapshot keeps the selection it published"
    );
}

#[tokio::test]
async fn availability_and_scores_move_together_only_on_rebuild() {
    let nfl = fixture().await;
    let main_id = main_slate_id(SEASON);
    let mack_id = NflPlayerId("00-MACK".into());
    let scored = |snapshot: &BaseSnapshot| {
        snapshot
            .player(&main_id, &mack_id)
            .and_then(|player| player.scored_stats.as_ref())
            .map(|scored| scored.score.total)
    };

    nfl.import_stats(
        &[mack_week_stats(4), mack_week_stats(5), buf_player_stats(5)],
        &[
            kc_week_stats(4),
            buf_week_stats(4),
            kc_week_stats(5),
            buf_week_stats(5),
        ],
    )
    .await;
    nfl.rebuild_snapshot().await.expect("rebuild");
    let held = nfl.snapshot();
    assert!(held.stats_available(&main_id));
    assert_eq!(scored(&held), Some(24.0));

    nfl.import_stats(
        &[PlayerWeekStats {
            rushing_yards: 50,
            ..player_stats("00-MACK", 5)
        }],
        &[kc_week_stats(5)],
    )
    .await;
    assert!(
        Arc::ptr_eq(&held, &nfl.snapshot()),
        "an import alone publishes nothing"
    );
    assert!(nfl.snapshot().stats_available(&main_id));
    assert_eq!(scored(&nfl.snapshot()), Some(24.0));

    nfl.rebuild_snapshot().await.expect("rebuild");
    let rebuilt = nfl.snapshot();
    assert!(
        !rebuilt.stats_available(&main_id),
        "one game side is gone, so the slate is no longer official"
    );
    assert_eq!(scored(&rebuilt), Some(5.0));

    assert!(held.stats_available(&main_id));
    assert_eq!(scored(&held), Some(24.0));
}

fn accessor_slate(id: i64, name: &str) -> Slate {
    Slate {
        id: SlateId(id),
        season_week: SEASON_WEEK_5,
        name: name.into(),
        kickoff: Some(datetime!(2026-10-04 17:00 UTC)),
        multiday: false,
    }
}

fn salaried(
    nfl_player_id: Option<NflPlayerId>,
    name: &str,
    position: DfsPosition,
    team: TeamAbbr,
    salary: u32,
) -> SalariedPlayer {
    SalariedPlayer {
        id: nfl_player_id,
        game: Arc::new(Game {
            game_id: "2026_05_BUF_KC".into(),
            season_week: SEASON_WEEK_5,
            kickoff: Some(datetime!(2026-10-04 17:00 UTC)),
            home_team: TeamAbbr::BUF,
            away_team: TeamAbbr::KC,
            home_score: None,
            away_score: None,
        }),
        name: name.into(),
        position,
        team,
        salary,
        games_played: 0,
        fppg: 0.0,
        injury: None,
        projected_points: None,
        projected_points_allowed: None,
        scored_stats: None,
    }
}

#[test]
fn default_snapshot_has_no_current_week_or_current_slate() {
    let snapshot = BaseSnapshot::default();
    assert_eq!(snapshot.current_week_slates().count(), 0);
    assert!(snapshot.current_slate().is_none());
}

#[test]
fn current_slate_selection_scans_the_latest_week_in_id_order() {
    let none = HashSet::new();
    let first_scored = HashSet::from([SlateId(1)]);
    let both_scored = HashSet::from([SlateId(1), SlateId(2)]);
    let select = |slates: &[Slate], scored: &HashSet<SlateId>| {
        select_current_slate_id(slates.iter(), scored)
    };
    let unknown = |id| Slate {
        kickoff: None,
        ..accessor_slate(id, "Unknown")
    };
    let known = |id| accessor_slate(id, "Week 5");

    assert_eq!(
        select_current_slate_id(std::iter::empty(), &none),
        None,
        "an empty index has no current slate"
    );

    assert_eq!(select(&[unknown(1)], &none), Some(SlateId(1)));

    assert_eq!(
        select(&[unknown(1), unknown(2)], &none),
        Some(SlateId(2)),
        "two unknown kickoffs keep the greater id"
    );

    assert_eq!(
        select(&[unknown(1), known(2)], &none),
        Some(SlateId(2)),
        "an earlier unknown does not displace a known slate"
    );

    assert_eq!(
        select(&[known(1), unknown(2)], &none),
        Some(SlateId(1)),
        "a later unknown does not displace a known slate"
    );
    assert_eq!(
        select(&[known(1), unknown(2)], &first_scored),
        Some(SlateId(1)),
        "an unknown kickoff never takes over"
    );

    assert_eq!(
        select(&[known(1), known(2)], &none),
        Some(SlateId(1)),
        "the first slate without official stats is current"
    );
    assert_eq!(
        select(&[known(1), known(2)], &first_scored),
        Some(SlateId(2)),
        "official stats hand the week to the next slate"
    );
    assert_eq!(
        select(&[known(1), known(2)], &both_scored),
        Some(SlateId(2)),
        "once every slate has official stats the last id stays current"
    );
}

#[test]
fn players_for_slate_is_player_only_and_position_independent() {
    let slate_id = SlateId(1);
    let mack = salaried(
        Some(NflPlayerId("00-MACK".into())),
        "Mack Runner",
        DfsPosition::Rb,
        TeamAbbr::KC,
        9000,
    );
    let gamma = salaried(
        Some(NflPlayerId("00-GAMMA".into())),
        "Gamma Catch",
        DfsPosition::Wr,
        TeamAbbr::KC,
        12000,
    );
    let kc_dst = salaried(None, "KC DST", DfsPosition::Dst, TeamAbbr::KC, 4800);

    let mut by_slot = SalariedPlayersBySlot::new();
    by_slot.insert(
        DfsPositionSlotType::Position(DfsPosition::Rb),
        vec![mack.clone()],
    );
    by_slot.insert(
        DfsPositionSlotType::Position(DfsPosition::Wr),
        vec![gamma.clone()],
    );
    by_slot.insert(DfsPositionSlotType::Flex, vec![gamma.clone(), mack.clone()]);
    by_slot.insert(
        DfsPositionSlotType::Position(DfsPosition::Dst),
        vec![kc_dst],
    );
    let mut snapshot = BaseSnapshot::default();
    snapshot
        .slates
        .insert(slate_id, accessor_slate(slate_id.0, "Week 5"));
    snapshot
        .salaried_players
        .insert(slate_id, SalariedPlayers::new(by_slot));

    let players = snapshot
        .players_for_slate(&slate_id)
        .expect("populated slate");
    let mut ids: Vec<&str> = players.keys().map(NflPlayerId::as_ref).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["00-GAMMA", "00-MACK"], "no flex duplicates, no DST");
    assert_eq!(players[&NflPlayerId("00-MACK".into())].salary, 9000);
    assert_eq!(players[&NflPlayerId("00-MACK".into())].name, "Mack Runner");
    assert_eq!(players[&NflPlayerId("00-GAMMA".into())].salary, 12000);
    assert_eq!(players[&NflPlayerId("00-GAMMA".into())].name, "Gamma Catch");

    assert!(
        snapshot.players_for_slate(&SlateId(99)).is_none(),
        "an unknown slate has no player map"
    );
}

async fn two_populated_slates() -> TestNfl {
    let wild_card = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    let nfl = TestNfl::new(SEASON).await;
    let games = [
        week_5_game(),
        game(wild_card, datetime!(2027-01-09 21:00 UTC)),
    ];
    nfl.import(&seeded_players(), &games).await;
    for week in [SEASON_WEEK_5, wild_card] {
        save_salaries(&nfl, week, SALARIES_CSV).await;
    }
    player_link::save_links(
        &nfl.store,
        &[
            PlayerLink {
                fd_player_id: 1,
                gsis_player_id: "00-MACK".into(),
                espn_player_id: Some("ESPN-MACK".into()),
            },
            PlayerLink {
                fd_player_id: 2,
                gsis_player_id: "00-ZACK".into(),
                espn_player_id: None,
            },
            PlayerLink {
                fd_player_id: 3,
                gsis_player_id: "00-GAMMA".into(),
                espn_player_id: Some("ESPN-GAMMA".into()),
            },
        ],
    )
    .await
    .expect("save links");
    populate_slates(&nfl, PINNED_NOW).await;
    nfl
}

fn injury_entry(espn_id: Option<&str>, name: &str, designation: InjuryDesignation) -> InjuryEntry {
    InjuryEntry {
        espn_id: espn_id.map(|id| EspnPlayerId(id.into())),
        name: name.into(),
        team: None,
        position: None,
        designation,
    }
}

fn injury_report(entries: Vec<InjuryEntry>) -> InjuryReport {
    InjuryReport {
        report_date: None,
        entries,
    }
}

#[tokio::test]
async fn latest_populated_week_uses_persisted_espn_links_for_injuries() {
    let nfl = two_populated_slates().await;
    let earlier = main_slate_id(SEASON);
    let current = SlateId(wild_card_slate());

    nfl.retain_injury_report_for_test(injury_report(vec![
        injury_entry(Some("ESPN-MACK"), "Mack Runner", InjuryDesignation::Out),
        injury_entry(Some("ESPN-ZACK"), "Zack Back", InjuryDesignation::Doubtful),
        injury_entry(None, "Gamma Catch", InjuryDesignation::Questionable),
    ]));
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    assert_eq!(
        snapshot
            .player(&current, &NflPlayerId("00-MACK".into()))
            .unwrap()
            .injury,
        Some(InjuryDesignation::Out)
    );
    for slot in [
        DfsPositionSlotType::Position(DfsPosition::Rb),
        DfsPositionSlotType::Flex,
    ] {
        let rows = snapshot.salaried_players_for_position(&current, &slot);
        let mack = rows
            .iter()
            .find(|row| row.name == "Mack Runner")
            .expect("mack fills the bucket");
        assert_eq!(mack.injury, Some(InjuryDesignation::Out));
    }

    assert_eq!(
        snapshot
            .player(&earlier, &NflPlayerId("00-MACK".into()))
            .unwrap()
            .injury,
        None,
        "players on earlier weeks are not annotated"
    );
    assert_eq!(
        snapshot
            .player(&current, &NflPlayerId("00-ZACK".into()))
            .unwrap()
            .injury,
        None,
        "no persisted ESPN link means no designation"
    );
    assert_eq!(
        snapshot
            .player(&current, &NflPlayerId("00-GAMMA".into()))
            .unwrap()
            .injury,
        None,
        "a report row without an ESPN id never matches by name"
    );
    assert_eq!(
        snapshot.defense(&current, &TeamAbbr::KC).unwrap().injury,
        None,
        "defenses are not annotated"
    );
}

fn wild_card_slate() -> i64 {
    let week = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    i64::from(week.encode()) * 10 + 1
}

#[tokio::test]
async fn conflicting_designations_leave_the_player_unset() {
    let nfl = two_populated_slates().await;
    let current = SlateId(wild_card_slate());
    let mack = NflPlayerId("00-MACK".into());
    let row = |designation| injury_entry(Some("ESPN-MACK"), "Mack Runner", designation);
    for entries in [
        vec![
            row(InjuryDesignation::Questionable),
            row(InjuryDesignation::Out),
        ],
        vec![
            row(InjuryDesignation::Out),
            row(InjuryDesignation::Questionable),
        ],
        vec![
            row(InjuryDesignation::Out),
            row(InjuryDesignation::Questionable),
            row(InjuryDesignation::Out),
        ],
    ] {
        nfl.retain_injury_report_for_test(injury_report(entries));
        let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
        assert_eq!(
            snapshot.player(&current, &mack).unwrap().injury,
            None,
            "a conflicting pair stays unresolved for the whole report"
        );
    }

    nfl.retain_injury_report_for_test(injury_report(vec![
        row(InjuryDesignation::Out),
        row(InjuryDesignation::Out),
    ]));
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    assert_eq!(
        snapshot.player(&current, &mack).unwrap().injury,
        Some(InjuryDesignation::Out),
        "identical duplicates keep the designation"
    );
}
