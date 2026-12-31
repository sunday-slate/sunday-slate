use std::fmt;

use time::{Date, OffsetDateTime};

use crate::{SeasonWeek, TeamAbbr};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EspnPlayerId(pub String);

#[derive(Debug, Clone, PartialEq)]
pub struct LiveSlate {
    pub date: Date,
    pub games: Vec<LiveGame>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveGame {
    pub game_id: String,
    pub season_week: SeasonWeek,
    pub kickoff: Option<OffsetDateTime>,
    pub home_team: TeamAbbr,
    pub away_team: TeamAbbr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveGamePhase {
    Scheduled,
    InProgress,
    Final,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveGameSnapshot {
    pub game: LiveGame,
    pub observed_at: OffsetDateTime,
    pub phase: LiveGamePhase,
    pub period: Option<String>,
    pub clock: Option<String>,
    pub home_score: Option<i32>,
    pub away_score: Option<i32>,
    pub players: Option<Vec<LivePlayerStats>>,
    /// Every player who is ruled out, in any game, if the source has their status.
    pub ruled_out: Option<Vec<EspnPlayerId>>,
    pub defenses: Option<Vec<LiveTeamStats>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LivePlayerStats {
    pub espn_id: Option<EspnPlayerId>,
    pub sleeper_id: Option<String>,
    pub name: Option<String>,
    pub team: Option<TeamAbbr>,
    pub position: Option<String>,
    pub completions: u32,
    pub attempts: u32,
    pub passing_tds: u32,
    pub passing_interceptions: u32,
    pub rushing_attempts: u32,
    pub rushing_tds: u32,
    pub targets: u32,
    pub receptions: u32,
    pub receiving_tds: u32,
    pub fumbles_lost: u32,
    pub two_point_conversions: u32,
    pub special_teams_tds: u32,
    pub fumble_recovery_tds: u32,
    pub passing_yards: i32,
    pub rushing_yards: i32,
    pub receiving_yards: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveTeamStats {
    pub team: TeamAbbr,
    pub opponent: TeamAbbr,
    pub sacks: u32,
    pub interceptions: u32,
    pub fumble_recoveries: u32,
    pub safeties: u32,
    pub touchdowns: u32,
    pub blocked_kicks: u32,
    pub conversion_returns: u32,
    /// Points allowed, or `None` if the live feed has not established it.
    pub points_allowed: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjuryDesignation {
    Questionable,
    Doubtful,
    Out,
    InjuredReserve,
}

impl fmt::Display for InjuryDesignation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Questionable => "Q",
            Self::Doubtful => "D",
            Self::Out => "O",
            Self::InjuredReserve => "IR",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InjuryEntry {
    pub espn_id: EspnPlayerId,
    pub designation: InjuryDesignation,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InjuryReport {
    pub entries: Vec<InjuryEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designations_display_as_short_codes() {
        assert_eq!(InjuryDesignation::Questionable.to_string(), "Q");
        assert_eq!(InjuryDesignation::Doubtful.to_string(), "D");
        assert_eq!(InjuryDesignation::Out.to_string(), "O");
        assert_eq!(InjuryDesignation::InjuredReserve.to_string(), "IR");
    }
}
