//! Snapshot build tests.

use crate::salaries;
use sqlx::{AssertSqlSafe, Error as SqlxError};
use std::collections::HashSet;
use std::slice;
use std::str::FromStr;
use std::sync::Arc;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;
use utils::background::RunnerState;

use super::{BaseSnapshot, SalariedPlayers, select_current_slate_id, select_live_slate_id};
use crate::salaried_players::{SalariedPlayer, SalariedPlayersBySlot, WeeklyStats};
use crate::scoring::{score_defense, score_player};
use crate::slates::{self, Slate, SlateId};
use crate::store::player_link::{self, PlayerLink};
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

fn seeded_games() -> Vec<Game> {
    vec![
        Game {
            game_id: "2026_05_BUF_KC".into(),
            season_week: SEASON_WEEK_5,
            kickoff: Some(datetime!(2026-10-04 17:00 UTC)),
            home_team: TeamAbbr::BUF,
            away_team: TeamAbbr::KC,
            home_score: None,
            away_score: None,
        },
        Game {
            game_id: "2025_05_BUF_KC".into(),
            season_week: PREVIOUS_WEEK_5,
            kickoff: Some(datetime!(2025-10-05 17:00 UTC)),
            home_team: TeamAbbr::BUF,
            away_team: TeamAbbr::KC,
            home_score: None,
            away_score: None,
        },
    ]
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

fn player_stats(gsis_id: &str, week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        season_week: SeasonWeek::new(SEASON, Week(week)).unwrap(),
        gsis_id: gsis_id.into(),
        team: TeamAbbr::KC,
        opponent: Some(TeamAbbr::BUF),
        completions: 0,
        attempts: 0,
        passing_yards: 0,
        passing_tds: 0,
        passing_interceptions: 0,
        rushing_attempts: 0,
        rushing_yards: 0,
        rushing_tds: 0,
        targets: 0,
        receptions: 0,
        receiving_yards: 0,
        receiving_tds: 0,
        fumbles_lost: 0,
        two_point_conversions: 0,
        special_teams_tds: 0,
        fumble_recovery_tds: 0,
    }
}

fn buf_player_stats(week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        team: TeamAbbr::BUF,
        opponent: Some(TeamAbbr::KC),
        ..player_stats("00-BUF", week)
    }
}

fn mack_week_stats(week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        rushing_attempts: 1,
        rushing_yards: 150,
        rushing_tds: 1,
        ..player_stats("00-MACK", week)
    }
}

fn team_stats(team: TeamAbbr, opponent: TeamAbbr, week: u8) -> TeamWeekStats {
    TeamWeekStats {
        season_week: SeasonWeek::new(SEASON, Week(week)).unwrap(),
        team,
        opponent,
        game_id: format!("2026_{week:02}_BUF_KC"),
        sacks: 0,
        interceptions: 0,
        fumble_recoveries: 0,
        safeties: 0,
        touchdowns: 0,
        blocked_kicks: 0,
        conversion_returns: 0,
        points_allowed: 0,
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

/// Seeds nflverse players and both seasons' games, the week-5 salaries, the
/// player links, and the preceding week's stats, then stores both seasons'
/// slates at the pinned clock.
async fn seed_sources(nfl: &NflData) {
    nfl.seed_for_test(&seeded_players(), &seeded_games())
        .await
        .expect("seed nflverse");
    for (week, csv) in [
        (SEASON_WEEK_5, SALARIES_CSV),
        (PREVIOUS_WEEK_5, PREVIOUS_SEASON_SALARIES_CSV),
    ] {
        let rows = salaries::parse_fanduel_csv(&nfl.fanduel, week, csv.as_bytes())
            .expect("parse salaries");
        salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
            .await
            .expect("save salaries");
    }
    player_link::save_links(&nfl.store, &seeded_links())
        .await
        .expect("save links");
    nfl.seed_week_stats_for_test(
        SEASON,
        &[mack_week_stats(4)],
        &[kc_week_stats(4), buf_week_stats(4)],
    )
    .await
    .expect("seed week stats");
    for season in [SEASON, PREVIOUS_SEASON] {
        slates::populate_at(&nfl.nflverse, &nfl.store, season, PINNED_NOW)
            .await
            .expect("populate slates");
    }
}

async fn in_memory_fixture() -> NflData {
    let nfl = NflData::in_memory().await.expect("in-memory handle");
    seed_sources(&nfl).await;
    nfl
}

fn names(players: &[SalariedPlayer]) -> Vec<&str> {
    players.iter().map(|player| player.name.as_str()).collect()
}

/// Temporary file databases; the directory outlives every connection opened
/// against it.
struct TempDatabases {
    config: NflDataConfig,
    _dir: TempDir,
}

impl TempDatabases {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = |name: &str| format!("sqlite:{}", dir.path().join(name).display());
        TempDatabases {
            config: NflDataConfig {
                nflverse_database_url: url("nflverse.db"),
                fanduel_database_url: url("fanduel.db"),
                database_url: url("store.db"),
                refresh_interval: None,
                season: SEASON,
                ..NflDataConfig::default()
            },
            _dir: dir,
        }
    }

    fn store_url(&self) -> String {
        format!("sqlite:{}", self._dir.path().join("store.db").display())
    }

    fn nflverse_url(&self) -> String {
        format!("sqlite:{}", self._dir.path().join("nflverse.db").display())
    }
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
    let nfl = in_memory_fixture().await;
    let previous_id = main_slate_id(PREVIOUS_SEASON);
    // the 2025 slate is stored with a resolvable salary; only the configured
    // season is built
    assert!(
        slates::by_id(&nfl, &previous_id)
            .await
            .expect("by id")
            .is_some()
    );

    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");
    let main_id = main_slate_id(SEASON);

    assert_eq!(
        snapshot.slates().map(|slate| slate.id).collect::<Vec<_>>(),
        [main_id]
    );
    assert!(
        snapshot.slate(&previous_id).is_none(),
        "the 2025 slate is outside the configured season"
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
    let nfl = NflData::in_memory().await.expect("in-memory handle");
    // Games only: no players, links, or salaries are seeded.
    nfl.seed_for_test(&[], &seeded_games())
        .await
        .expect("seed games");
    slates::populate_at(&nfl.nflverse, &nfl.store, SEASON, PINNED_NOW)
        .await
        .expect("populate slates");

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
    let nfl = in_memory_fixture().await;
    let snapshot = BaseSnapshot::build(&nfl).await.expect("build");

    assert!(
        snapshot.games_for_slate(&main_slate_id(SEASON)).len() == 1,
        "the configured season's slate carries its game"
    );
    assert!(
        snapshot.games_for_slate(&SlateId(-1)).is_empty(),
        "an unknown id has no games"
    );
    assert!(
        snapshot
            .games_for_slate(&main_slate_id(PREVIOUS_SEASON))
            .is_empty(),
        "a stored slate outside the configured season has no games"
    );
    assert!(!snapshot.stats_available(&SlateId(-1)));
    assert!(!BaseSnapshot::default().stats_available(&main_slate_id(SEASON)));
}

#[tokio::test]
async fn connect_populates_slates_before_the_initial_snapshot() {
    let dbs = TempDatabases::new();

    let main_id = {
        let nfl = NflData::connect(dbs.config.clone())
            .await
            .expect("first connect");
        seed_sources(&nfl).await;
        let main_id = main_slate_id(SEASON);

        // Empty the slate tables: the next connect must repopulate before it
        // can build a snapshot containing this slate.
        nfl.store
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
            slates::by_id(&nfl, &main_id)
                .await
                .expect("by id")
                .is_none(),
            "the slate rows are gone"
        );
        main_id
    };

    let nfl = NflData::connect(dbs.config.clone())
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
    let dbs = TempDatabases::new();
    drop(NflData::connect(dbs.config.clone()).await.expect("connect"));
    drop_table(&dbs.store_url(), "slate_games").await;
    let Err(error) = NflData::connect(dbs.config.clone()).await else {
        panic!("population failure must be a connection error");
    };
    assert!(
        error.to_string().contains("slate_games"),
        "the failure is the broken slate store: {error}"
    );

    // The build fails on the missing players table.
    let dbs = TempDatabases::new();
    {
        let nfl = NflData::connect(dbs.config.clone()).await.expect("connect");
        seed_sources(&nfl).await;
    }
    drop_table(&dbs.nflverse_url(), "players").await;
    let Err(error) = NflData::connect(dbs.config.clone()).await else {
        panic!("build failure must be a connection error");
    };
    assert!(
        error.to_string().contains("players"),
        "the failure is the broken nflverse source: {error}"
    );
}

#[tokio::test]
async fn a_failed_rebuild_keeps_the_published_snapshot() {
    let dbs = TempDatabases::new();
    let nfl = NflData::connect(dbs.config.clone()).await.expect("connect");
    seed_sources(&nfl).await;
    nfl.rebuild_snapshot().await.expect("rebuild the seed");
    let published = nfl.snapshot();
    let main_id = main_slate_id(SEASON);
    assert!(
        published
            .player(&main_id, &NflPlayerId("00-MACK".into()))
            .is_some()
    );

    // Break a source the build reads: the rebuild fails and readers keep the
    // snapshot they already hold.
    let definition = table_definition(&dbs.nflverse_url(), "players").await;
    drop_table(&dbs.nflverse_url(), "players").await;
    assert!(nfl.rebuild_snapshot().await.is_err());
    assert!(
        Arc::ptr_eq(&published, &nfl.snapshot()),
        "the failed build left the publication alone"
    );

    // Repairing the source lets the next request publish again.
    recreate_table(&dbs.nflverse_url(), &definition).await;
    nfl.rebuild_snapshot().await.expect("the next build");
    assert!(!Arc::ptr_eq(&published, &nfl.snapshot()));
}

#[tokio::test]
async fn published_snapshot_carries_multiday_and_eastern_status() {
    let nfl = NflData::in_memory().await.expect("in-memory handle");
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
    nfl.seed_for_test(&[], &games).await.expect("seed games");
    let csv = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9101-1,D,Kansas,Kansas City Chiefs,Chiefs,,0,4800,BUF@KC,KC,BUF,,,,,,DEF
9102-2,D,Detroit,Detroit Lions,Lions,,0,4700,GB@DET,DET,GB,,,,,,DEF
";
    let rows =
        salaries::parse_fanduel_csv(&nfl.fanduel, week, csv.as_bytes()).expect("parse salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");
    slates::populate_at(
        &nfl.nflverse,
        &nfl.store,
        SEASON,
        datetime!(2027-01-01 12:00 UTC),
    )
    .await
    .expect("populate slates");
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
    assert!(!slate.finished(datetime!(2027-01-10 20:00 UTC)));
    assert!(slate.finished(datetime!(2027-01-11 05:00 UTC)));
    assert!(!slate.live(datetime!(2027-01-11 05:00 UTC)));
}

#[tokio::test]
async fn player_attachments_distinguish_missing_and_zero_rows() {
    let nfl = in_memory_fixture().await;
    let row = mack_week_stats(5);
    nfl.seed_week_stats_for_test(
        SEASON,
        &[mack_week_stats(4), row.clone(), player_stats("00-GAMMA", 5)],
        &[kc_week_stats(4), buf_week_stats(4)],
    )
    .await
    .expect("seed stats");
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
async fn availability_requires_both_team_rows_but_not_every_player() {
    let nfl = in_memory_fixture().await;
    let main_id = main_slate_id(SEASON);
    let row = kc_week_stats(5);
    let players = [player_stats("00-OTHER-KC", 5), buf_player_stats(5)];
    nfl.seed_week_stats_for_test(SEASON, &players, slice::from_ref(&row))
        .await
        .expect("seed one side");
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
    assert!(
        snapshot
            .defense(&main_id, &TeamAbbr::BUF)
            .unwrap()
            .scored_stats
            .is_none()
    );

    nfl.seed_week_stats_for_test(SEASON, &players, &[row, buf_week_stats(5)])
        .await
        .expect("seed both sides");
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
    let nfl = NflData::in_memory().await.expect("in-memory handle");
    let wild_card = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    let mut games = seeded_games();
    games.retain(|game| game.season_week == SEASON_WEEK_5);
    games.push(Game {
        game_id: "2026_19_BUF_KC".into(),
        season_week: wild_card,
        kickoff: Some(datetime!(2027-01-09 21:00 UTC)),
        home_team: TeamAbbr::BUF,
        away_team: TeamAbbr::KC,
        home_score: None,
        away_score: None,
    });
    nfl.seed_for_test(&seeded_players(), &games)
        .await
        .expect("seed nflverse");
    for week in [SEASON_WEEK_5, wild_card] {
        let rows = salaries::parse_fanduel_csv(&nfl.fanduel, week, SALARIES_CSV.as_bytes())
            .expect("parse salaries");
        salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
            .await
            .expect("save salaries");
    }
    player_link::save_links(&nfl.store, &seeded_links())
        .await
        .expect("save links");
    let mack_wild_card = PlayerWeekStats {
        rushing_yards: 50,
        ..player_stats("00-MACK", 19)
    };
    nfl.seed_week_stats_for_test(
        SEASON,
        &[mack_week_stats(5), mack_wild_card],
        &[kc_week_stats(5)],
    )
    .await
    .expect("seed week stats");
    slates::populate_at(&nfl.nflverse, &nfl.store, SEASON, PINNED_NOW)
        .await
        .expect("populate slates");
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
async fn availability_rejects_wrong_game_and_season_independently() {
    let nfl = in_memory_fixture().await;
    let main_id = main_slate_id(SEASON);
    let teams = [kc_week_stats(5), buf_week_stats(5)];
    let previous = teams.clone().map(|row| TeamWeekStats {
        season_week: PREVIOUS_WEEK_5,
        ..row
    });
    nfl.seed_week_stats_for_test(PREVIOUS_SEASON, &[], &previous)
        .await
        .expect("seed previous season with matching game IDs");
    assert!(
        !BaseSnapshot::build(&nfl)
            .await
            .unwrap()
            .stats_available(&main_id)
    );

    for (game_id, expected) in [("another-game", false), ("2026_05_BUF_KC", true)] {
        let rows = teams.clone().map(|row| TeamWeekStats {
            game_id: game_id.into(),
            ..row
        });
        let players = [mack_week_stats(5), buf_player_stats(5)];
        nfl.seed_week_stats_for_test(SEASON, &players, &rows)
            .await
            .unwrap();
        assert_eq!(
            BaseSnapshot::build(&nfl)
                .await
                .unwrap()
                .stats_available(&main_id),
            expected
        );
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

    let nfl = NflData::in_memory().await.expect("in-memory handle");
    let mut games = seeded_games();
    games.retain(|game| game.season_week == SEASON_WEEK_5);
    games.extend([
        Game {
            game_id: "2026_12_BUF_KC".into(),
            season_week: WEEK_12,
            kickoff: Some(datetime!(2026-11-29 18:00 UTC)),
            home_team: TeamAbbr::BUF,
            away_team: TeamAbbr::KC,
            home_score: None,
            away_score: None,
        },
        Game {
            game_id: "2026_12_GB_DET".into(),
            season_week: WEEK_12,
            kickoff: Some(datetime!(2026-11-26 21:25 UTC)),
            home_team: TeamAbbr::DET,
            away_team: TeamAbbr::GB,
            home_score: Some(24),
            away_score: Some(17),
        },
        Game {
            game_id: "2026_13_BUF_KC".into(),
            season_week: WEEK_13,
            kickoff: Some(datetime!(2026-12-06 18:00 UTC)),
            home_team: TeamAbbr::KC,
            away_team: TeamAbbr::BUF,
            home_score: None,
            away_score: None,
        },
    ]);
    let players = [
        player("00-MACK", "Mack Runner", "RB", TeamAbbr::KC),
        player("00-HOLIDAY", "Holly Runner", "RB", TeamAbbr::DET),
    ];
    nfl.seed_for_test(&players, &games)
        .await
        .expect("seed nflverse");
    let week_5_id = main_slate_id(SEASON);
    let rows = salaries::parse_fanduel_csv(&nfl.fanduel, SEASON_WEEK_5, SALARIES_CSV.as_bytes())
        .expect("parse week 5 salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save week 5 salaries");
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
    slates::populate_at(&nfl.nflverse, &nfl.store, SEASON, PINNED_NOW)
        .await
        .expect("populate slates");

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
    let rows =
        salaries::parse_fanduel_csv(&nfl.fanduel, WEEK_12, csv.as_bytes()).expect("parse salaries");
    salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");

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
    nfl.seed_week_stats_for_test(SEASON, &players[..2], &teams)
        .await
        .expect("seed both box scores but only the Sunday player stats");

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

    nfl.seed_week_stats_for_test(SEASON, &players[..3], &teams)
        .await
        .expect("seed only one side of the Thanksgiving player stats");
    let partial = BaseSnapshot::build(&nfl).await.unwrap();
    assert!(partial.stats_available(&main_id));
    assert!(!partial.stats_available(&thanksgiving_id));
    assert_eq!(
        partial.current_slate().map(|slate| slate.id),
        Some(thanksgiving_id),
        "a slate stays current until its official stats publish"
    );

    nfl.seed_week_stats_for_test(SEASON, &players, &teams)
        .await
        .expect("seed player stats for both games");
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
    let nfl = in_memory_fixture().await;
    let main_id = main_slate_id(SEASON);
    let mack_id = NflPlayerId("00-MACK".into());
    let scored = |snapshot: &BaseSnapshot| {
        snapshot
            .player(&main_id, &mack_id)
            .and_then(|player| player.scored_stats.as_ref())
            .map(|scored| scored.score.total)
    };

    nfl.seed_week_stats_for_test(
        SEASON,
        &[mack_week_stats(4), mack_week_stats(5), buf_player_stats(5)],
        &[
            kc_week_stats(4),
            buf_week_stats(4),
            kc_week_stats(5),
            buf_week_stats(5),
        ],
    )
    .await
    .expect("seed week stats");
    nfl.rebuild_snapshot().await.expect("rebuild");
    let held = nfl.snapshot();
    assert!(held.stats_available(&main_id));
    assert_eq!(scored(&held), Some(24.0));

    nfl.seed_week_stats_for_test(
        SEASON,
        &[PlayerWeekStats {
            rushing_yards: 50,
            ..player_stats("00-MACK", 5)
        }],
        &[kc_week_stats(5)],
    )
    .await
    .expect("reseed week stats");
    assert!(
        Arc::ptr_eq(&held, &nfl.snapshot()),
        "seeding alone publishes nothing"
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
fn the_dev_feed_follows_the_latest_slate_kicked_off_by_its_clock() {
    let at = |id, kickoff| Slate {
        kickoff: Some(kickoff),
        ..accessor_slate(id, "Week")
    };
    let slates = std::collections::BTreeMap::from([
        (SlateId(1), at(1, datetime!(2026-10-04 17:00 UTC))),
        (SlateId(2), at(2, datetime!(2026-10-08 00:15 UTC))),
        (SlateId(3), at(3, datetime!(2026-10-11 17:00 UTC))),
    ]);
    let current = Some(SlateId(3));

    assert_eq!(
        select_live_slate_id(&slates, current, None),
        current,
        "production polls the current slate"
    );
    assert_eq!(
        select_live_slate_id(&slates, current, Some(datetime!(2026-10-08 01:00 UTC))),
        Some(SlateId(2)),
        "the dev feed replays the latest kicked-off slate, not the unplayed current one"
    );
    assert_eq!(
        select_live_slate_id(&slates, current, Some(datetime!(2026-10-01 12:00 UTC))),
        None,
        "nothing has kicked off yet"
    );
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

async fn two_populated_slates() -> NflData {
    let wild_card = SeasonWeek {
        season: SEASON,
        week: Week(19),
    };
    let nfl = NflData::in_memory().await.expect("in-memory handle");
    let mut games = seeded_games();
    games.retain(|game| game.season_week == SEASON_WEEK_5);
    games.push(Game {
        game_id: "2026_19_BUF_KC".into(),
        season_week: wild_card,
        kickoff: Some(datetime!(2027-01-09 21:00 UTC)),
        home_team: TeamAbbr::BUF,
        away_team: TeamAbbr::KC,
        home_score: None,
        away_score: None,
    });
    nfl.seed_for_test(&seeded_players(), &games)
        .await
        .expect("seed nflverse");
    for week in [SEASON_WEEK_5, wild_card] {
        let rows = salaries::parse_fanduel_csv(&nfl.fanduel, week, SALARIES_CSV.as_bytes())
            .expect("parse salaries");
        salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
            .await
            .expect("save salaries");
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
    slates::populate_at(&nfl.nflverse, &nfl.store, SEASON, PINNED_NOW)
        .await
        .expect("populate slates");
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
