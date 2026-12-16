//! Pregame projected stat lines: fractional expected counts for one week.

use serde::{Deserialize, Serialize};

use crate::live::{EspnPlayerId, LivePlayerStats, LiveTeamStats};
use crate::{PlayerWeekStats, SeasonWeek, TeamAbbr, TeamWeekStats};

/// A player's scoring stats for one game as reals: a projection's expected
/// counts, or an observed line converted for scoring.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectedPlayerStats {
    pub passing_yards: f64,
    pub passing_tds: f64,
    pub passing_interceptions: f64,
    pub rushing_yards: f64,
    pub rushing_tds: f64,
    pub receptions: f64,
    pub receiving_yards: f64,
    pub receiving_tds: f64,
    pub fumbles_lost: f64,
    pub two_point_conversions: f64,
    pub special_teams_tds: f64,
    pub fumble_recovery_tds: f64,
}

/// A team defense's scoring stats for one game as reals.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectedDefenseStats {
    pub sacks: f64,
    pub interceptions: f64,
    pub fumble_recoveries: f64,
    /// Defensive and return touchdowns together.
    pub touchdowns: f64,
    pub safeties: f64,
    pub blocked_kicks: f64,
    pub conversion_returns: f64,
    /// `None` when the projection has no points-allowed estimate.
    pub points_allowed: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerProjection {
    pub espn_id: EspnPlayerId,
    pub name: String,
    pub team: Option<TeamAbbr>,
    pub position: Option<String>,
    pub stats: ProjectedPlayerStats,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefenseProjection {
    pub team: TeamAbbr,
    pub stats: ProjectedDefenseStats,
}

/// One week's pregame projections for the whole league.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectionReport {
    pub season_week: SeasonWeek,
    pub players: Vec<PlayerProjection>,
    pub defenses: Vec<DefenseProjection>,
}

macro_rules! player_line_from {
    ($source:ty) => {
        impl From<&$source> for ProjectedPlayerStats {
            fn from(s: &$source) -> Self {
                Self {
                    passing_yards: f64::from(s.passing_yards),
                    passing_tds: f64::from(s.passing_tds),
                    passing_interceptions: f64::from(s.passing_interceptions),
                    rushing_yards: f64::from(s.rushing_yards),
                    rushing_tds: f64::from(s.rushing_tds),
                    receptions: f64::from(s.receptions),
                    receiving_yards: f64::from(s.receiving_yards),
                    receiving_tds: f64::from(s.receiving_tds),
                    fumbles_lost: f64::from(s.fumbles_lost),
                    two_point_conversions: f64::from(s.two_point_conversions),
                    special_teams_tds: f64::from(s.special_teams_tds),
                    fumble_recovery_tds: f64::from(s.fumble_recovery_tds),
                }
            }
        }
    };
}
player_line_from!(PlayerWeekStats);
player_line_from!(LivePlayerStats);

macro_rules! defense_line_from {
    ($source:ty, $points_allowed:expr) => {
        impl From<&$source> for ProjectedDefenseStats {
            fn from(t: &$source) -> Self {
                Self {
                    sacks: f64::from(t.sacks),
                    interceptions: f64::from(t.interceptions),
                    fumble_recoveries: f64::from(t.fumble_recoveries),
                    touchdowns: f64::from(t.touchdowns),
                    safeties: f64::from(t.safeties),
                    blocked_kicks: f64::from(t.blocked_kicks),
                    conversion_returns: f64::from(t.conversion_returns),
                    points_allowed: $points_allowed(t),
                }
            }
        }
    };
}
defense_line_from!(TeamWeekStats, |t: &TeamWeekStats| Some(f64::from(
    t.points_allowed
)));
defense_line_from!(LiveTeamStats, |t: &LiveTeamStats| t
    .points_allowed
    .map(f64::from));
