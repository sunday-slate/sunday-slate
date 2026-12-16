//! Lineup scores summed over `nfl-data`'s per-pick scores, whatever their
//! source, and the gate for live score streams.

use nfl_data::slates::SlateId;
use nfl_data::{GAME_REGULATION_MINUTES, PickScore, ScoreStatus, Snapshot};
use time::OffsetDateTime;

use crate::AppState;
use crate::entries::{Lineup, RosterSlot};

pub use nfl_data::Coverage;

/// Full mark for one entry's meter: DEF counts and duplicate-game picks each
/// count their game's minutes (9 slots × 60 regulation minutes).
pub const LINEUP_REGULATION_MINUTES: f64 = 9.0 * GAME_REGULATION_MINUTES;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineupScore {
    pub points: Option<f64>,
    pub coverage: Coverage,
    pub minutes_remaining: f64,
}

/// One pick per roster slot, in roster order with the defense last.
pub fn lineup_picks(
    snapshot: &Snapshot,
    slate: SlateId,
    lineup: &Lineup,
    now: OffsetDateTime,
) -> Vec<(RosterSlot, PickScore)> {
    let mut picks = lineup
        .player_slots()
        .into_iter()
        .map(|(slot, id)| (slot, snapshot.player_score(&slate, id, now)))
        .collect::<Vec<_>>();
    picks.push((
        RosterSlot::Def,
        snapshot.defense_score(&slate, &lineup.def, now),
    ));
    picks
}

pub fn score_lineup(
    snapshot: &Snapshot,
    slate: SlateId,
    lineup: &Lineup,
    now: OffsetDateTime,
) -> LineupScore {
    sum_picks(
        lineup_picks(snapshot, slate, lineup, now)
            .iter()
            .map(|(_, pick)| pick),
    )
}

/// A total with a gap is partial; with nothing yet observed it is unknown.
/// Scheduled picks add a known zero but observe nothing.
pub fn sum_picks<'a>(picks: impl IntoIterator<Item = &'a PickScore>) -> LineupScore {
    let mut points = 0.0;
    let mut incomplete = false;
    let mut observed = 0;
    let mut minutes = 0.0;
    for pick in picks {
        points += pick.points.unwrap_or_default();
        incomplete |= pick.coverage != Coverage::Complete;
        if pick.points.is_some() && !pick.is_scheduled() {
            observed += 1;
        }
        minutes += pick.minutes_remaining;
    }
    let (points, coverage) = match (incomplete, observed) {
        (true, 0) => (None, Coverage::Unavailable),
        (true, _) => (Some(points), Coverage::Partial),
        (false, _) => (Some(points), Coverage::Complete),
    };
    LineupScore {
        points,
        coverage,
        minutes_remaining: f64::clamp(minutes, 0.0, LINEUP_REGULATION_MINUTES),
    }
}

/// Whether a page for `contest` should open a live score stream.
pub(crate) fn stream_eligible(state: &AppState, snapshot: &Snapshot, contest: SlateId) -> bool {
    let now = state.now();
    state.nfl.live_enabled()
        && snapshot.score_status(&contest, now) != ScoreStatus::Official
        && snapshot
            .slate(&contest)
            .is_some_and(|slate| slate.locked(now))
}

#[cfg(test)]
mod tests;
