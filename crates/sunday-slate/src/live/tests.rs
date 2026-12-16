use nfl_data::scoring::Score;
use nfl_data::{GameClock, LiveGamePhase, PickScore, ScoreSource};

use super::*;

fn pick(points: Option<f64>, coverage: Coverage, phase: Option<LiveGamePhase>) -> PickScore {
    PickScore {
        points,
        coverage,
        score: Score::default(),
        team: None,
        opponent: None,
        stats: None,
        has_stats: false,
        game: phase.map(|phase| GameClock {
            phase,
            period: None,
            clock: None,
        }),
        stale: false,
        minutes_remaining: 38.0,
        source: Some(ScoreSource::Provisional),
    }
}

fn observed(points: f64) -> PickScore {
    pick(
        Some(points),
        Coverage::Complete,
        Some(LiveGamePhase::InProgress),
    )
}

fn scheduled() -> PickScore {
    pick(
        Some(0.0),
        Coverage::Complete,
        Some(LiveGamePhase::Scheduled),
    )
}

fn unavailable() -> PickScore {
    pick(None, Coverage::Unavailable, Some(LiveGamePhase::Unknown))
}

fn nine(first: PickScore, rest: PickScore) -> Vec<PickScore> {
    std::iter::once(first)
        .chain(std::iter::repeat_n(rest, 8))
        .collect()
}

#[test]
fn lineup_totals_combine_pick_coverage() {
    let total = |picks: Vec<PickScore>| {
        let score = sum_picks(&picks);
        (score.points, score.coverage)
    };
    assert_eq!(
        total(nine(observed(10.0), observed(1.0))),
        (Some(18.0), Coverage::Complete)
    );
    assert_eq!(
        total(nine(scheduled(), scheduled())),
        (Some(0.0), Coverage::Complete),
        "a scheduled lineup is a known zero"
    );
    assert_eq!(
        total(nine(
            pick(
                Some(6.0),
                Coverage::Partial,
                Some(LiveGamePhase::InProgress)
            ),
            observed(1.0)
        )),
        (Some(14.0), Coverage::Partial),
        "a defense with points allowed pending keeps its points"
    );
    assert_eq!(
        total(nine(unavailable(), observed(1.0))),
        (Some(8.0), Coverage::Partial),
        "a gap leaves the observed points partial"
    );
    assert_eq!(
        total(nine(unavailable(), scheduled())),
        (None, Coverage::Unavailable),
        "with nothing observed the total is unknown"
    );
}

#[test]
fn lineup_minutes_sum_all_nine_slots() {
    assert_eq!(
        sum_picks(&nine(observed(0.0), observed(0.0))).minutes_remaining,
        342.0,
        "nine slots x 38 minutes each"
    );
    let full = PickScore {
        minutes_remaining: GAME_REGULATION_MINUTES,
        ..unavailable()
    };
    assert_eq!(
        sum_picks(&nine(full.clone(), full)).minutes_remaining,
        LINEUP_REGULATION_MINUTES,
        "nine unresolvable slots fill the bar to the full mark"
    );
}
