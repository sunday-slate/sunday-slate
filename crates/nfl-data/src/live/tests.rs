use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use nfl_fakes::{FakeTank01, LiveWeek, PlayerLine};
use nfl_model::{InjuryReport, NflPlayerId};
use tank01_data::{
    LiveProviderError, PollEvent, PollRequest, ProviderOutcome, ProviderResponse, Tank01Config,
};
use time::OffsetDateTime;
use time::macros::datetime;
use utils::Secret;

use super::identity::LiveIdentityIndex;
use super::reducer::{LiveSlateSnapshot, SnapshotReducer};
use super::{Coverage, PickScore, ScoreSource, ScoreStatus, live_game};
use crate::slates::SlateId;
use crate::test::factories;
use crate::test::test_support::{TestNfl, poll_until};
use crate::{
    EspnPlayerId, Game, InjuryDesignation, InjuryEntry, LiveGame, LiveGamePhase, LiveGameSnapshot,
    LivePlayerStats, LiveTeamStats, NflData, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr,
    TeamWeekStats, Week,
};

const SEASON: Season = Season(2026);
const HOUR: Duration = Duration::from_secs(60 * 60);

fn kc_rb(gsis: &str, espn: Option<&str>, name: &str) -> Player {
    Player {
        espn_id: espn.map(Into::into),
        position: Some("RB".into()),
        ..factories::player(gsis, name)
    }
}

fn runner_row(espn: Option<&str>, name: &str, rushing_yards: i32) -> LivePlayerStats {
    LivePlayerStats {
        espn_id: espn.map(|id| EspnPlayerId(id.into())),
        name: Some(name.into()),
        team: Some(TeamAbbr::KC),
        position: Some("RB".into()),
        opponent: Some(TeamAbbr::BUF),
        completions: 0,
        attempts: 0,
        passing_tds: 0,
        passing_interceptions: 0,
        rushing_attempts: 1,
        rushing_tds: 0,
        targets: 0,
        receptions: 0,
        receiving_tds: 0,
        fumbles_lost: 0,
        two_point_conversions: 0,
        special_teams_tds: 0,
        fumble_recovery_tds: 0,
        passing_yards: 0,
        rushing_yards,
        receiving_yards: 0,
        fantasy_points: None,
        fantasy_points_projection: None,
    }
}

fn kc_defense(interceptions: u32, points_allowed: Option<i32>) -> LiveTeamStats {
    LiveTeamStats {
        team: TeamAbbr::KC,
        opponent: TeamAbbr::BUF,
        sacks: 0,
        interceptions,
        fumble_recoveries: 0,
        safeties: 0,
        touchdowns: 0,
        blocked_kicks: 0,
        conversion_returns: 0,
        points_allowed,
        dst_present: true,
        team_stats_present: true,
    }
}

fn in_progress(
    game: &LiveGame,
    observed_at: OffsetDateTime,
    players: Option<Vec<LivePlayerStats>>,
    defenses: Option<Vec<LiveTeamStats>>,
) -> LiveGameSnapshot {
    LiveGameSnapshot {
        game: game.clone(),
        observed_at,
        phase: LiveGamePhase::InProgress,
        period: Some("1".into()),
        clock: Some("10:00".into()),
        home_score: Some(7),
        away_score: Some(0),
        players,
        defenses,
    }
}

fn response<T>(outcome: ProviderOutcome<T>, at: OffsetDateTime) -> ProviderResponse<T> {
    ProviderResponse {
        requested_at: at,
        received_at: at,
        elapsed_ms: 1,
        http_status: Some(200),
        headers: BTreeMap::new(),
        raw_body: None,
        outcome,
    }
}

fn box_event(
    game: &LiveGame,
    outcome: ProviderOutcome<LiveGameSnapshot>,
    at: OffsetDateTime,
) -> PollEvent {
    PollEvent::BoxScore {
        sequence: 1,
        game: game.clone(),
        request: PollRequest {
            endpoint: "box".into(),
            query: BTreeMap::new(),
        },
        play_by_play: false,
        changed: true,
        response: response(outcome, at),
    }
}

/// One KC-at-BUF game and a reducer over it, matching against `players`.
fn reducer(players: &[Player], now: OffsetDateTime) -> (SnapshotReducer, LiveGame) {
    let game = factories::game_at("live", 1, datetime!(2025-09-07 17:00 UTC));
    let live = live_game(&game).expect("fixture kickoff");
    let identity = Arc::new(LiveIdentityIndex::from_sources(players, &[]));
    (
        SnapshotReducer::new(SlateId(1), vec![game], identity, now),
        live,
    )
}

/// The reducer's snapshot with the game's phase, period and clock overridden.
fn at_clock(
    reducer: &SnapshotReducer,
    phase: LiveGamePhase,
    period: Option<&str>,
    clock: Option<&str>,
) -> LiveSlateSnapshot {
    let mut snapshot = reducer.snapshot();
    let state = snapshot.game_states.get_mut("live").expect("live game");
    state.phase = phase;
    state.period = period.map(Into::into);
    state.clock = clock.map(Into::into);
    snapshot
}

fn runner() -> NflPlayerId {
    NflPlayerId("p1".into())
}

#[test]
fn live_defense_keeps_interception_points_while_points_allowed_is_pending() {
    let now = datetime!(2025-09-07 18:00 UTC);
    let (mut reducer, game) = reducer(&[], now);
    for (allowed, points, coverage) in [
        (Some(7), 10.0, Coverage::Complete),
        (None, 6.0, Coverage::Partial),
        (Some(7), 10.0, Coverage::Complete),
    ] {
        let snapshot = in_progress(&game, now, None, Some(vec![kc_defense(3, allowed)]));
        reducer.apply(
            &box_event(&game, ProviderOutcome::Value(snapshot), now),
            std::slice::from_ref(&game),
        );
        let score = reducer
            .snapshot()
            .defense_score(&TeamAbbr::KC, None, None, now);
        assert_eq!((score.points, score.coverage), (Some(points), coverage));
        assert_eq!(score.opponent, Some(TeamAbbr::BUF));
        assert!(score.has_stats);
    }
}

#[test]
fn omitted_sections_preserve_last_good_data_and_errors_mark_it_stale() {
    let first_at = datetime!(2025-09-07 18:00 UTC);
    let (mut reducer, game) = reducer(&[kc_rb("p1", Some("e1"), "A Runner")], first_at);
    let first = in_progress(
        &game,
        first_at,
        Some(vec![runner_row(Some("e1"), "A Runner", 100)]),
        Some(vec![kc_defense(0, Some(7))]),
    );
    reducer.apply(
        &box_event(&game, ProviderOutcome::Value(first), first_at),
        std::slice::from_ref(&game),
    );

    let second_at = datetime!(2025-09-07 18:00:20 UTC);
    let second = LiveGameSnapshot {
        away_score: Some(3),
        ..in_progress(&game, second_at, None, None)
    };
    reducer.apply(
        &box_event(&game, ProviderOutcome::Value(second), second_at),
        std::slice::from_ref(&game),
    );
    let snapshot = reducer.snapshot();
    let player = snapshot.player_score(&runner(), None, None, second_at);
    assert_eq!(
        player.points,
        Some(13.0),
        "the omitted player section keeps its rows"
    );
    assert!(!player.stale);
    assert_eq!(
        snapshot
            .defense_score(&TeamAbbr::KC, None, None, second_at)
            .points,
        Some(4.0)
    );
    assert_eq!(snapshot.scored_games()[0].home_score, Some(7));

    let error_at = datetime!(2025-09-07 18:01 UTC);
    let error = ProviderOutcome::Error(LiveProviderError::Transport {
        message: "timeout".into(),
    });
    reducer.apply(
        &box_event(&game, error, error_at),
        std::slice::from_ref(&game),
    );
    let snapshot = reducer.snapshot();
    let player = snapshot.player_score(&runner(), None, None, error_at);
    assert_eq!(
        player.points,
        Some(13.0),
        "a failure keeps the last good rows"
    );
    assert!(player.stale, "and marks them stale");
    assert!(
        snapshot
            .defense_score(&TeamAbbr::KC, None, None, error_at)
            .stale
    );
    assert!(snapshot.is_delayed(error_at));
}

#[test]
fn scheduled_picks_are_zero_but_a_missing_live_defense_is_unavailable() {
    let scheduled_at = datetime!(2025-09-07 16:00 UTC);
    let (mut reducer, game) = reducer(&[kc_rb("p1", Some("e1"), "A Runner")], scheduled_at);
    let scheduled = reducer
        .snapshot()
        .player_score(&runner(), None, None, scheduled_at);
    assert_eq!(
        (scheduled.points, scheduled.coverage),
        (Some(0.0), Coverage::Complete)
    );
    assert!(scheduled.is_scheduled());

    let observed_at = datetime!(2025-09-07 18:00 UTC);
    let live = in_progress(
        &game,
        observed_at,
        Some(vec![runner_row(Some("e1"), "A Runner", 10)]),
        Some(Vec::new()),
    );
    reducer.apply(
        &box_event(&game, ProviderOutcome::Value(live), observed_at),
        std::slice::from_ref(&game),
    );
    let defense = reducer
        .snapshot()
        .defense_score(&TeamAbbr::KC, None, None, observed_at);
    assert_eq!(
        (defense.points, defense.coverage),
        (None, Coverage::Unavailable)
    );
}

#[test]
fn absent_player_scores_zero_unless_an_unmatched_row_could_be_them() {
    struct Case {
        label: &'static str,
        players: Vec<Player>,
        row: LivePlayerStats,
        expected: Option<f64>,
    }
    let now = datetime!(2025-09-07 18:00 UTC);
    // Tank01 omits players without stats, so p1 never has a row of their own here.
    let row = |espn: Option<&str>, name: &str, position: Option<&str>| LivePlayerStats {
        position: position.map(Into::into),
        ..runner_row(espn, name, 10)
    };
    let cases = [
        Case {
            label: "row with a foreign ESPN ID",
            players: vec![kc_rb("p1", Some("e1"), "A Runner")],
            row: row(Some("e9"), "Someone Else", None),
            expected: Some(0.0),
        },
        Case {
            label: "row without an ESPN ID",
            players: vec![kc_rb("p1", Some("e1"), "A Runner")],
            row: row(None, "Someone Else", None),
            expected: None,
        },
        Case {
            label: "rostered player without an ESPN ID",
            players: vec![kc_rb("p1", None, "A Runner")],
            row: row(Some("e9"), "Someone Else", None),
            expected: None,
        },
        Case {
            label: "row sharing the player's name under a stale ESPN ID",
            players: vec![kc_rb("p1", Some("e1"), "A Runner")],
            row: row(Some("e9"), "A. Runner", Some("FB")),
            expected: None,
        },
        Case {
            label: "ambiguous row naming the player",
            players: vec![
                kc_rb("p1", Some("e5"), "A Runner"),
                kc_rb("p2", Some("e5"), "B Back"),
            ],
            row: row(Some("e5"), "Someone Else", None),
            expected: None,
        },
        Case {
            label: "ambiguous row naming only others",
            players: vec![
                kc_rb("p1", Some("e1"), "A Runner"),
                kc_rb("p2", Some("e5"), "B Back"),
                kc_rb("p3", Some("e5"), "C Back"),
            ],
            row: row(Some("e5"), "Someone Else", None),
            expected: Some(0.0),
        },
        Case {
            label: "player missing from the identity index",
            players: vec![kc_rb("p2", Some("e2"), "B Back")],
            row: row(Some("e2"), "B Back", Some("RB")),
            expected: None,
        },
    ];
    for case in cases {
        let (mut reducer, game) = reducer(&case.players, now);
        let live = in_progress(&game, now, Some(vec![case.row]), None);
        reducer.apply(
            &box_event(&game, ProviderOutcome::Value(live), now),
            std::slice::from_ref(&game),
        );
        let score = reducer.snapshot().player_score(&runner(), None, None, now);
        assert_eq!(score.points, case.expected, "{}", case.label);
        assert_eq!(score.stats, None, "{}: no row of their own", case.label);
    }
}

#[test]
fn delay_tracks_missing_observations_but_not_final_games() {
    let observed_at = datetime!(2025-09-07 18:00 UTC);
    let (mut reducer, game) = reducer(&[kc_rb("p1", Some("e1"), "A Runner")], observed_at);
    let live = in_progress(
        &game,
        observed_at,
        Some(vec![runner_row(Some("e1"), "A Runner", 10)]),
        Some(vec![kc_defense(0, Some(7))]),
    );
    reducer.apply(
        &box_event(&game, ProviderOutcome::Value(live), observed_at),
        std::slice::from_ref(&game),
    );
    assert!(
        reducer
            .snapshot()
            .is_delayed(observed_at + time::Duration::seconds(1)),
        "the BUF defense was never observed"
    );

    reducer.fail(std::slice::from_ref(&game));
    let mut finished = reducer.snapshot();
    finished
        .game_states
        .values_mut()
        .for_each(|state| state.phase = LiveGamePhase::Final);
    assert!(!finished.is_delayed(observed_at + time::Duration::minutes(5)));
    assert!(finished.all_games_final());
}

#[test]
fn live_projections_correct_tank01_for_bonuses_and_fall_back_to_pregame() {
    const PLAYER_PREGAME: Option<f64> = Some(12.0);
    const DEFENSE_PREGAME: Option<f64> = Some(8.0);
    let players = [
        kc_rb("p1", Some("e1"), "A Runner"),
        kc_rb("p2", Some("e2"), "B Back"),
    ];
    let back = NflPlayerId("p2".into());
    let kickoff = datetime!(2025-09-07 17:00 UTC);
    let (mut reducer, game) = reducer(&players, kickoff - time::Duration::hours(1));
    let scheduled = reducer.snapshot();
    let at = kickoff - time::Duration::minutes(5);
    assert_eq!(
        scheduled
            .player_score(&runner(), PLAYER_PREGAME, None, at)
            .projected_points,
        PLAYER_PREGAME,
        "before kickoff a player projects their pregame line"
    );
    assert_eq!(
        scheduled
            .defense_score(&TeamAbbr::KC, DEFENSE_PREGAME, None, at)
            .projected_points,
        DEFENSE_PREGAME
    );

    // Q1 10:00 leaves 55 of 60 minutes.
    let now = datetime!(2025-09-07 17:10 UTC);
    let projected = |row: LivePlayerStats, reducer: &mut SnapshotReducer| {
        let live = in_progress(
            &game,
            now,
            Some(vec![row, runner_row(Some("e2"), "B Back", 0)]),
            Some(vec![kc_defense(1, Some(7))]),
        );
        reducer.apply(
            &box_event(&game, ProviderOutcome::Value(live), now),
            std::slice::from_ref(&game),
        );
        reducer
            .snapshot()
            .player_score(&runner(), PLAYER_PREGAME, None, now)
            .projected_points
            .expect("projected")
    };
    let tank01 = LivePlayerStats {
        fantasy_points: Some(15.0),
        fantasy_points_projection: Some(20.0),
        ..runner_row(Some("e1"), "A Runner", 150)
    };
    assert!(
        (projected(tank01, &mut reducer) - 23.0).abs() < 1e-9,
        "our 18 points, with the 100-yard bonus, plus Tank01's 5 still to come"
    );
    assert!(
        (projected(runner_row(Some("e1"), "A Runner", 90), &mut reducer) - 20.0).abs() < 1e-9,
        "without Tank01's numbers: 9 points plus 55/60 of the pregame line"
    );

    let live = in_progress(
        &game,
        now,
        Some(vec![runner_row(Some("e2"), "B Back", 0)]),
        Some(vec![kc_defense(1, Some(7))]),
    );
    reducer.apply(
        &box_event(&game, ProviderOutcome::Value(live), now),
        std::slice::from_ref(&game),
    );
    let snapshot = reducer.snapshot();
    assert_eq!(
        snapshot
            .player_score(&runner(), PLAYER_PREGAME, None, now)
            .points,
        Some(0.0)
    );
    assert_eq!(
        snapshot
            .player_score(&back, None, None, now)
            .projected_points,
        Some(0.0),
        "an unprojected player projects their points so far"
    );
    let defense = snapshot.defense_score(&TeamAbbr::KC, DEFENSE_PREGAME, None, now);
    assert!(
        (defense.projected_points.expect("projected") - (6.0 + 8.0 * 55.0 / 60.0)).abs() < 1e-9,
        "a defense adds the remaining minutes' share of its pregame line"
    );

    let mut finished = reducer.snapshot();
    finished
        .game_states
        .values_mut()
        .for_each(|state| state.phase = LiveGamePhase::Final);
    let back_score = finished.player_score(&back, PLAYER_PREGAME, None, now);
    assert_eq!(back_score.projected_points, back_score.points);
    let defense = finished.defense_score(&TeamAbbr::KC, DEFENSE_PREGAME, None, now);
    assert_eq!(
        defense.projected_points,
        Some(6.0),
        "a final game projects its actual points"
    );
}

#[test]
fn a_live_defense_projects_the_tier_of_the_expected_points_allowed() {
    // 21 points allowed is worth 0, so all 8 points are for sacks and other plays.
    let projected = |period: &str, clock: &str, allowed| {
        let now = datetime!(2025-09-07 18:00 UTC);
        let (mut reducer, game) = reducer(&[], now);
        let live = LiveGameSnapshot {
            period: Some(period.into()),
            clock: Some(clock.into()),
            ..in_progress(&game, now, None, Some(vec![kc_defense(0, Some(allowed))]))
        };
        reducer.apply(
            &box_event(&game, ProviderOutcome::Value(live), now),
            std::slice::from_ref(&game),
        );
        let score = reducer
            .snapshot()
            .defense_score(&TeamAbbr::KC, Some(8.0), Some(21.0), now);
        (score.points.unwrap(), score.projected_points.unwrap())
    };

    assert_eq!(
        projected("1st", "15:00", 0),
        (10.0, 8.0),
        "at kickoff: the pregame projection"
    );
    assert_eq!(
        projected("Halftime", "", 0),
        (10.0, 8.0),
        "half of 8 + the tier for 10.5 allowed"
    );
    assert_eq!(
        projected("Halftime", "", 17),
        (1.0, 3.0),
        "half of 8 + the tier for 27.5 allowed"
    );
    assert_eq!(projected("4th", "0:00", 17), (1.0, 1.0));
}

#[test]
fn players_without_a_row_project_the_unplayed_share_of_their_pregame_line() {
    const PREGAME: Option<f64> = Some(12.0);
    const OUT: Option<InjuryDesignation> = Some(InjuryDesignation::Out);
    let players = [
        kc_rb("p1", Some("e1"), "A Runner"),
        kc_rb("p2", Some("e2"), "B Back"),
    ];
    let back = NflPlayerId("p2".into());
    let kickoff = datetime!(2025-09-07 17:00 UTC);
    let (mut reducer, game) = reducer(&players, kickoff - time::Duration::hours(1));
    let now = kickoff + time::Duration::minutes(10);
    let before_any_box_score = |phase, injury, at| {
        at_clock(&reducer, phase, None, None)
            .player_score(&back, PREGAME, injury, at)
            .projected_points
    };
    use LiveGamePhase::{Final, InProgress, Scheduled, Unknown};
    for phase in [Scheduled, Unknown] {
        assert_eq!(
            before_any_box_score(phase, OUT, kickoff - time::Duration::minutes(5)),
            PREGAME,
            "before kickoff even an Out player keeps the pregame line ({phase:?})"
        );
    }
    assert_eq!(
        before_any_box_score(Scheduled, OUT, now),
        Some(0.0),
        "with no status ever seen, the scheduled kickoff starts the game"
    );
    for injury in [OUT, None] {
        assert_eq!(
            before_any_box_score(Final, injury, now),
            Some(0.0),
            "a final game with no player section leaves nothing to score ({injury:?})"
        );
    }

    let tank01 = LivePlayerStats {
        fantasy_points: Some(1.0),
        fantasy_points_projection: Some(4.0),
        ..runner_row(Some("e1"), "A Runner", 10)
    };
    reducer.apply(
        &box_event(
            &game,
            ProviderOutcome::Value(in_progress(&game, now, Some(vec![tank01]), None)),
            now,
        ),
        std::slice::from_ref(&game),
    );
    let projected = |phase, period, clock, id: &NflPlayerId, injury| {
        at_clock(&reducer, phase, Some(period), clock)
            .player_score(id, PREGAME, injury, now)
            .projected_points
    };
    assert_eq!(
        projected(InProgress, "1", Some("15:00"), &back, OUT),
        Some(0.0),
        "Out once kicked off"
    );
    assert_eq!(
        projected(InProgress, "Halftime", None, &back, None),
        Some(6.0),
        "half the pregame line at halftime, whatever the wall clock"
    );
    assert_eq!(
        projected(InProgress, "5", Some("08:00"), &back, None),
        Some(0.0),
        "nothing left in overtime"
    );
    assert_eq!(
        projected(Final, "4", Some("00:00"), &back, None),
        Some(0.0),
        "nothing left once final"
    );
    assert_eq!(
        at_clock(&reducer, Final, None, None)
            .player_score(&back, None, None, now)
            .projected_points,
        Some(0.0),
        "a final game projects its known zero even without a pregame line"
    );
    assert_eq!(
        projected(InProgress, "2", Some("00:00"), &runner(), OUT),
        Some(4.0),
        "a player with a row keeps Tank01's projection, Out or not"
    );
}

#[test]
fn a_due_game_without_any_status_is_unavailable() {
    let now = datetime!(2025-09-07 18:00 UTC);
    let (reducer, _) = reducer(&[kc_rb("p1", Some("e1"), "A Runner")], now);
    let score = reducer.snapshot().player_score(&runner(), None, None, now);
    assert_eq!(
        (score.points, score.coverage),
        (None, Coverage::Unavailable)
    );
    assert_eq!(
        score.game.map(|game| game.phase),
        Some(LiveGamePhase::Unknown)
    );
}

#[test]
fn minutes_remaining_follow_phase_and_clock() {
    let now = datetime!(2025-09-07 18:00 UTC);
    let (reducer, _) = reducer(&[kc_rb("p1", Some("e1"), "A Runner")], now);
    let minutes = |phase, period, clock, at| {
        at_clock(&reducer, phase, period, clock)
            .player_score(&runner(), None, None, at)
            .minutes_remaining
    };
    use LiveGamePhase::{Final, InProgress, Scheduled, Unknown};
    let cases = [
        (Scheduled, None, None, now, 60.0, "scheduled"),
        (
            Unknown,
            Some("3"),
            Some("05:00"),
            now,
            60.0,
            "unknown is a data gap",
        ),
        (Final, Some("4"), Some("00:00"), now, 0.0, "final"),
        (
            InProgress,
            Some("2"),
            Some("08:00"),
            now,
            38.0,
            "quarter and clock",
        ),
        (
            InProgress,
            Some("Q2"),
            Some("08:00"),
            now,
            38.0,
            "decorated quarter",
        ),
        (
            InProgress,
            Some("2"),
            Some("00:00"),
            now,
            30.0,
            "end of the half",
        ),
        (InProgress, Some("5"), Some("10:00"), now, 0.0, "overtime"),
        (InProgress, Some("3"), None, now, 30.0, "missing clock"),
        (
            InProgress,
            Some("1"),
            Some("99:00"),
            now,
            60.0,
            "clock caps at a quarter",
        ),
        (
            InProgress,
            None,
            None,
            datetime!(2025-09-07 18:30 UTC),
            30.0,
            "wall clock",
        ),
        (
            InProgress,
            None,
            None,
            datetime!(2025-09-07 16:50 UTC),
            60.0,
            "never overdrains",
        ),
    ];
    for (phase, period, clock, at, expected, label) in cases {
        assert_eq!(minutes(phase, period, clock, at), expected, "{label}");
    }
    let unknown = reducer
        .snapshot()
        .player_score(&NflPlayerId("nobody".into()), None, None, now);
    assert_eq!(
        unknown.minutes_remaining, 60.0,
        "a pick without a game has it all"
    );
}

/// A KC runner in `live`'s contest, whose games are scheduled by each of `schedules` in
/// turn. A poll interval of an hour means one report from `tank01` per start.
async fn fixture(
    live: &LiveWeek,
    schedules: &[&[Game]],
    tank01: &FakeTank01,
    poll_interval: Duration,
) -> TestNfl {
    let nfl = TestNfl::new_with(SEASON, |config| {
        let mut tank01 = Tank01Config::new(Secret::new("fake-key")).with_base_url(tank01.uri());
        tank01.poll_interval = poll_interval;
        config.tank01 = Some(tank01);
    })
    .await;
    let csv = "\
Id,Position,First Name,Nickname,Last Name,FPPG,Played,Salary,Game,Team,Opponent,Injury Indicator,Injury Details,Tier,,,Roster Position
9001-1,RB,Mack,Mack Runner,Runner,,0,9000,BUF@KC,KC,BUF,,,,,,RB/FLEX
9002-2,D,Kansas City,Kansas City Chiefs,Chiefs,,0,4500,BUF@KC,KC,BUF,,,,,,DEF
";
    let rows = crate::salaries::parse_fanduel_csv(&nfl.fanduel, live.season_week, csv.as_bytes())
        .expect("parse salaries");
    crate::salaries::save_fanduel_salaries(&nfl.fanduel, &rows)
        .await
        .expect("save salaries");
    crate::store::player_link::save_links(
        &nfl.store,
        &[crate::store::PlayerLink {
            fd_player_id: 1,
            gsis_player_id: "00-MACK".into(),
            espn_player_id: Some("4242".into()),
        }],
    )
    .await
    .expect("save link");
    for games in schedules {
        reschedule(&nfl, games).await;
    }
    nfl
}

async fn live_fixture(live: &LiveWeek, tank01: &FakeTank01, poll_interval: Duration) -> TestNfl {
    fixture(
        live,
        &[&live.scheduled, &live.current],
        tank01,
        poll_interval,
    )
    .await
}

async fn reschedule(nfl: &TestNfl, games: &[Game]) {
    nfl.import(&[mack()], games).await;
    crate::slates::refresh(nfl).await.expect("refresh slates");
    nfl.rebuild_snapshot().await.expect("rebuild");
}

fn mack() -> Player {
    kc_rb("00-MACK", Some("4242"), "Mack Runner")
}

fn rushing<'a>(player: &'a Player, rushing_yards: u32) -> PlayerLine<'a> {
    PlayerLine {
        player,
        rushing_yards,
        points: 4.0,
        projected_points: 11.5,
    }
}

fn slate_id() -> SlateId {
    SlateId(i64::from(SeasonWeek::new(SEASON, Week(19)).unwrap().encode()) * 10 + 1)
}

fn mack_score(nfl: &NflData) -> PickScore {
    nfl.snapshot().player_score(
        &slate_id(),
        &NflPlayerId("00-MACK".into()),
        OffsetDateTime::now_utc(),
    )
}

fn score_status(nfl: &NflData) -> ScoreStatus {
    nfl.snapshot()
        .score_status(&slate_id(), OffsetDateTime::now_utc())
}

async fn wait_for_points(nfl: &NflData, points: f64) {
    poll_until("the box score reaches the published snapshot", async || {
        mack_score(nfl).points == Some(points)
    })
    .await;
}

#[tokio::test]
async fn a_base_rebuild_during_a_live_slate_publishes_live_state_for_the_moved_games() {
    let live = LiveWeek::new(SEASON);
    let tank01 = FakeTank01::start().await;
    tank01.report(&live.current[0], &[rushing(&mack(), 100)]);
    let nfl = live_fixture(&live, &tank01, HOUR).await;
    nfl.start_live_polling();
    wait_for_points(&nfl, 13.0).await;
    let before = nfl.snapshot();
    assert_eq!(score_status(&nfl), ScoreStatus::Live);

    nfl.rebuild_snapshot().await.expect("rebuild");
    assert!(!std::ptr::eq(&**before, &**nfl.snapshot()));
    assert_eq!(
        mack_score(&nfl).points,
        Some(13.0),
        "the retained box score replays against the rebuilt base"
    );

    // A restarted poller numbers its events from 1 again; the newer box score
    // must still win the replay.
    tank01.report(&live.current[0], &[rushing(&mack(), 150)]);
    nfl.stop_live_polling();
    nfl.start_live_polling();
    wait_for_points(&nfl, 18.0).await;
    nfl.rebuild_snapshot().await.expect("rebuild");
    assert_eq!(
        mack_score(&nfl).points,
        Some(18.0),
        "the latest box score replays, whatever its poller sequence"
    );

    let [first, second] = live.current;
    let moved = [
        first.clone(),
        Game {
            kickoff: first.kickoff.map(|kickoff| kickoff + 3 * HOUR),
            ..second
        },
    ];
    reschedule(&nfl, &moved).await;

    let changed = nfl.snapshot();
    let games = changed.games_for_slate(&slate_id());
    assert_eq!(games, moved, "the second game moved");
    let live = changed
        .live
        .as_ref()
        .expect("the live slate survives the rebuild");
    assert_eq!(live.slate, slate_id());
    assert_eq!(live.games, games, "live state tracks the rebuilt games");
    assert!(live.game_states.contains_key("2026_19_GB_DET"));
    assert_eq!(score_status(&nfl), ScoreStatus::Live);
}

#[tokio::test]
async fn live_picks_project_from_the_stored_pregame_line() {
    let live = LiveWeek::new(SEASON);
    let tank01 = FakeTank01::start().await;
    tank01.report(&live.current[0], &[]);
    let nfl = live_fixture(&live, &tank01, Duration::from_millis(10)).await;
    crate::store::projections::save(
        &nfl.store,
        live.season_week,
        &[
            crate::store::projections::ProjectionUpdate {
                subject: crate::store::projections::ProjectionSubject::Player {
                    espn_id: "4242".into(),
                },
                points: 14.0,
                points_allowed: None,
                frozen: false,
            },
            crate::store::projections::ProjectionUpdate {
                subject: crate::store::projections::ProjectionSubject::Defense(TeamAbbr::KC),
                points: 8.0,
                points_allowed: Some(21.0),
                frozen: false,
            },
        ],
        OffsetDateTime::now_utc(),
    )
    .await
    .expect("store the pregame line");
    nfl.rebuild_snapshot().await.expect("rebuild");

    nfl.start_live_polling();
    poll_until("no box-score row yet at Q1 10:00", async || {
        let score = mack_score(&nfl);
        score.points == Some(0.0) && score.projected_points == Some(14.0 * 55.0 / 60.0)
    })
    .await;
    let defense =
        nfl.snapshot()
            .defense_score(&slate_id(), &TeamAbbr::KC, OffsetDateTime::now_utc());
    assert!(
        (defense.projected_points.unwrap() - (8.0 * 55.0 / 60.0 + 1.0)).abs() < 1e-9,
        "55/60 of the pregame line plus the tier for 19.25 allowed"
    );
    nfl.retain_injury_report_for_test(InjuryReport {
        report_date: None,
        entries: vec![InjuryEntry {
            espn_id: Some(EspnPlayerId("4242".into())),
            name: "Mack Runner".into(),
            team: None,
            position: None,
            designation: InjuryDesignation::Out,
        }],
    });
    nfl.rebuild_snapshot()
        .await
        .expect("rebuild with the report");
    assert_eq!(
        mack_score(&nfl).projected_points,
        Some(0.0),
        "the report's Out reaches the pick"
    );

    tank01.report(&live.current[0], &[rushing(&mack(), 40)]);
    poll_until("Tank01 takes over once he plays", async || {
        mack_score(&nfl).projected_points == Some(11.5)
    })
    .await;
}

/// Official stats for both of the live week's games: Mack runs for 150.
async fn import_official_stats(nfl: &TestNfl) {
    let mack = PlayerWeekStats {
        rushing_attempts: 1,
        rushing_yards: 150,
        ..factories::player_stats("00-MACK", 19)
    };
    let [gb, det] =
        [(TeamAbbr::GB, TeamAbbr::DET), (TeamAbbr::DET, TeamAbbr::GB)].map(|(team, opponent)| {
            let player = PlayerWeekStats {
                team,
                opponent: Some(opponent),
                ..factories::player_stats(&format!("00-{}", team.as_str()), 19)
            };
            let defense = TeamWeekStats {
                game_id: "2026_19_GB_DET".into(),
                ..factories::team_stats(team, opponent, 19)
            };
            (player, defense)
        });
    nfl.import_stats(
        &[mack, factories::buf_player_stats(19), gb.0, det.0],
        &[
            factories::team_stats(TeamAbbr::KC, TeamAbbr::BUF, 19),
            factories::team_stats(TeamAbbr::BUF, TeamAbbr::KC, 19),
            gb.1,
            det.1,
        ],
    )
    .await;
}

#[tokio::test]
async fn official_stats_switch_the_live_slate_in_one_publication() {
    let live = LiveWeek::new(SEASON);
    let tank01 = FakeTank01::start().await;
    tank01.report(&live.current[0], &[rushing(&mack(), 100)]);
    let nfl = live_fixture(&live, &tank01, HOUR).await;
    nfl.start_live_polling();
    wait_for_points(&nfl, 13.0).await;
    let revisions = nfl.subscribe();
    import_official_stats(&nfl).await;
    nfl.rebuild_snapshot().await.expect("rebuild");

    assert!(
        revisions.has_changed().unwrap(),
        "subscribers hear the switch"
    );
    assert_eq!(score_status(&nfl), ScoreStatus::Official);
    let score = mack_score(&nfl);
    assert_eq!(score.points, Some(18.0));
    assert_eq!(score.source, Some(ScoreSource::Official));
}

#[tokio::test]
async fn the_coordinator_polls_the_live_slate_until_its_official_stats_publish() {
    let live = LiveWeek::new(SEASON);
    let tank01 = FakeTank01::start().await;
    tank01.report(&live.current[0], &[rushing(&mack(), 100)]);
    let nfl = live_fixture(&live, &tank01, Duration::from_millis(10)).await;
    nfl.start_live_polling();

    wait_for_points(&nfl, 13.0).await;
    tank01.wait_for_polls().await;
    let (snapshot, now) = (nfl.snapshot(), OffsetDateTime::now_utc());
    assert_eq!(
        snapshot.scored_games(&slate_id(), now)[0].home_score,
        Some(7)
    );
    assert!(snapshot.slate_scores(&slate_id(), now).active);

    import_official_stats(&nfl).await;
    nfl.rebuild_snapshot().await.expect("rebuild");
    poll_until("polling stops once the slate is official", async || {
        let requests = tank01.request_count().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        tank01.request_count().await == requests
    })
    .await;
    assert_eq!(score_status(&nfl), ScoreStatus::Official);
}

#[tokio::test]
async fn the_coordinator_leaves_an_upcoming_slate_alone() {
    let live = LiveWeek::new(SEASON);
    let tank01 = FakeTank01::start().await;
    tank01.report(&live.current[0], &[rushing(&mack(), 100)]);
    let upcoming = live.scheduled.clone().map(|game| Game {
        kickoff: Some(datetime!(2099-01-11 18:00 UTC)),
        ..game
    });
    let nfl = fixture(
        &live,
        &[&live.scheduled, &upcoming],
        &tank01,
        Duration::from_millis(10),
    )
    .await;
    nfl.start_live_polling();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        nfl.snapshot().live.is_none(),
        "nothing starts before kickoff"
    );
    assert_eq!(tank01.request_count().await, 0);
    assert_eq!(score_status(&nfl), ScoreStatus::Upcoming);

    // The same coordinator polls once the games have moved to now.
    reschedule(&nfl, &live.current).await;
    wait_for_points(&nfl, 13.0).await;
}
