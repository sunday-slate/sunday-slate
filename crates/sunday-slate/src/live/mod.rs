//! Lineup scores summed over `nfl-data`'s per-pick scores, whatever their
//! source, and the gate for live score streams.

use nfl_data::slates::SlateId;
use nfl_data::{GAME_REGULATION_MINUTES, PickScore, ScoreStatus, Snapshot};
use time::OffsetDateTime;

use crate::AppState;
use crate::entries::{Lineup, PlayerOrDefenseId, RosterSlot};

pub use nfl_data::Coverage;

/// Full mark for one entry's meter: DEF counts and duplicate-game picks each
/// count their game's minutes (9 slots × 60 regulation minutes).
pub const LINEUP_REGULATION_MINUTES: f64 = 9.0 * GAME_REGULATION_MINUTES;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineupScore {
    pub points: Option<f64>,
    pub coverage: Coverage,
    pub minutes_remaining: f64,
    /// The sum of the picks' projected finals; a pick without a projection
    /// counts its points. `None` when no pick has either.
    pub projected: Option<f64>,
    /// The sum of every pick's original pregame projection, `None` when any
    /// pick has no stored projection.
    pub original_projected: Option<f64>,
}

/// `"over"` or `"under"` when the live projection differs from the original
/// at display precision, otherwise empty.
pub fn projection_tone(projected: Option<f64>, original: Option<f64>) -> &'static str {
    match (projected, original) {
        (Some(projected), Some(original)) if !crate::scoring::ties(projected, original) => {
            if projected > original {
                "over"
            } else {
                "under"
            }
        }
        _ => "",
    }
}

impl LineupScore {
    /// `"152.10"`, or `None` without a projection.
    pub fn projected_str(&self) -> Option<String> {
        self.projected.map(crate::scoring::format_points)
    }

    pub fn projected_tone(&self) -> &'static str {
        projection_tone(self.projected, self.original_projected)
    }
}

/// The lineup's stored pregame projections, summed over the picks that have one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PregameProjection {
    pub points: f64,
    pub projected_picks: usize,
    /// The picks summed over, projected or not; open positions are not picks.
    pub picks: usize,
}

impl PregameProjection {
    /// One item per pick. `None` when no pick has a projection.
    pub fn sum(projections: impl IntoIterator<Item = Option<f64>>) -> Option<Self> {
        let mut total = Self {
            points: 0.0,
            projected_picks: 0,
            picks: 0,
        };
        for projection in projections {
            total.picks += 1;
            if let Some(points) = projection {
                total.points += points;
                total.projected_picks += 1;
            }
        }
        (total.projected_picks > 0).then_some(total)
    }

    fn is_partial(&self) -> bool {
        self.projected_picks < self.picks
    }

    fn star(&self) -> &'static str {
        if self.is_partial() { "*" } else { "" }
    }

    /// `"Proj 112.40"`, starred when some picks have no projection.
    pub fn caption(&self) -> String {
        format!(
            "Proj {}{}",
            crate::scoring::format_points(self.points),
            self.star()
        )
    }

    /// `"142.6"` at the rows' precision, starred when some picks have no
    /// projection.
    pub fn total_str(&self) -> String {
        format!(
            "{}{}",
            crate::scoring::format_projection(self.points),
            self.star()
        )
    }

    pub fn title(&self) -> String {
        if self.is_partial() {
            format!(
                "Pregame projection for {} of {} picks",
                self.projected_picks, self.picks
            )
        } else {
            "Pregame projection".into()
        }
    }

    /// The total, only when every pick has a projection.
    pub fn complete(self) -> Option<f64> {
        (!self.is_partial()).then_some(self.points)
    }
}

/// The sum of every pick's original pregame projection, `None` when any pick
/// has no stored projection.
pub fn lineup_original_projection(
    snapshot: &Snapshot,
    slate: SlateId,
    lineup: &Lineup,
) -> Option<f64> {
    let projection = |pick: &PlayerOrDefenseId| {
        snapshot
            .salaried_player(&slate, pick)
            .and_then(|row| row.projected_points)
    };
    let mut total = 0.0;
    for (_, id) in lineup.player_slots() {
        total += projection(&PlayerOrDefenseId::Player(id.clone()))?;
    }
    total += projection(&PlayerOrDefenseId::Defense(lineup.def))?;
    Some(total)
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
    let mut score = sum_picks(
        lineup_picks(snapshot, slate, lineup, now)
            .iter()
            .map(|(_, pick)| pick),
    );
    score.original_projected = lineup_original_projection(snapshot, slate, lineup);
    score
}

/// A total with a gap is partial; with nothing yet observed it is unknown.
/// Scheduled picks add a known zero but observe nothing.
pub fn sum_picks<'a>(picks: impl IntoIterator<Item = &'a PickScore>) -> LineupScore {
    let mut points = 0.0;
    let mut incomplete = false;
    let mut observed = 0;
    let mut minutes = 0.0;
    let mut projected = None;
    for pick in picks {
        points += pick.points.unwrap_or_default();
        if let Some(pick_projected) = pick.projected_points.or(pick.points) {
            *projected.get_or_insert(0.0) += pick_projected;
        }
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
        projected,
        original_projected: None,
    }
}

/// Whether a page for `contest` should open a live score stream.
pub(crate) fn stream_eligible(
    state: &AppState,
    snapshot: &Snapshot,
    contest: SlateId,
    now: OffsetDateTime,
) -> bool {
    state.nfl.live_enabled()
        && snapshot.score_status(&contest, now) != ScoreStatus::Official
        && snapshot
            .slate(&contest)
            .is_some_and(|slate| slate.locked(now))
}

#[cfg(test)]
mod tests;
