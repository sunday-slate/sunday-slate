use nfl_data::scoring::Score;
use nfl_data::{GameClock, PickScore, ScoreSource};
use nfl_model::LiveGamePhase;

use super::*;

fn pick(points: Option<f64>, coverage: Coverage, phase: Option<LiveGamePhase>) -> PickScore {
    PickScore {
        points,
        projected_points: None,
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

#[test]
fn lineup_projection_sums_pick_projections_falling_back_to_points() {
    let projected = |points, projected_points| PickScore {
        projected_points,
        ..observed(points)
    };
    assert_eq!(
        sum_picks(&nine(projected(4.0, Some(20.0)), projected(1.0, None))).projected,
        Some(28.0),
        "a projected pick counts its projection; the rest count their points"
    );
    assert_eq!(
        sum_picks(&nine(unavailable(), unavailable())).projected,
        None,
        "with nothing to count there is no projection"
    );
}

#[test]
fn projection_tone_uses_display_precision() {
    assert_eq!(projection_tone(Some(20.0), Some(18.0)), "over");
    assert_eq!(projection_tone(Some(15.0), Some(18.0)), "under");
    assert_eq!(projection_tone(Some(18.0), Some(18.0)), "");
    assert_eq!(projection_tone(Some(18.004), Some(18.0)), "");
    assert_eq!(projection_tone(Some(18.0), None), "");
    assert_eq!(projection_tone(None, Some(18.0)), "");
}

#[test]
fn lineup_projection_tone_compares_against_original_lineup_projection() {
    let mut score = sum_picks(&nine(observed(10.0), observed(1.0)));
    assert_eq!(score.projected_tone(), "");

    score.projected = Some(55.0);
    score.original_projected = Some(50.0);
    assert_eq!(score.projected_tone(), "over");

    score.projected = Some(45.0);
    assert_eq!(score.projected_tone(), "under");

    score.projected = Some(50.0);
    assert_eq!(score.projected_tone(), "");
}

#[test]
fn pregame_projection_sums_the_picks_that_have_one() {
    let full = PregameProjection::sum([Some(20.0); 9]).expect("projected");
    assert_eq!(full.caption(), "Proj 180.00");
    assert_eq!(full.total_str(), "180.0");
    assert_eq!(full.title(), "Pregame projection");
    assert_eq!(full.complete(), Some(180.0));

    let partial = PregameProjection::sum([Some(12.5), None, Some(7.25)]).expect("projected");
    assert_eq!(partial.caption(), "Proj 19.75*");
    assert_eq!(partial.total_str(), "19.8*");
    assert_eq!(partial.title(), "Pregame projection for 2 of 3 picks");
    assert_eq!(partial.complete(), None, "the live tone needs every pick");

    let picked_so_far = PregameProjection::sum([Some(10.0); 4]).expect("projected");
    assert_eq!(
        picked_so_far.total_str(),
        "40.0",
        "open positions are not unprojected picks"
    );

    assert_eq!(PregameProjection::sum([None; 9]), None);
}
