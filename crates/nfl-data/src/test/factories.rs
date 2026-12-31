//! Game, player and stats fixtures.

use nfl_model::{Game, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, TeamWeekStats, Week};

/// A KC home game against BUF kicking off at `kickoff`.
pub(crate) fn game_at(id: &str, week: u8, kickoff: time::OffsetDateTime) -> Game {
    Game {
        game_id: id.into(),
        season_week: SeasonWeek {
            season: Season(2025),
            week: Week(week),
        },
        kickoff: Some(kickoff),
        home_team: TeamAbbr::KC,
        away_team: TeamAbbr::BUF,
        home_score: None,
        away_score: None,
    }
}

/// A KC player in the `players` release.
pub(crate) fn player(gsis: &str, name: &str) -> Player {
    Player {
        gsis_id: gsis.into(),
        espn_id: None,
        full_name: name.into(),
        first_name: None,
        last_name: None,
        position: None,
        latest_team: Some(TeamAbbr::KC),
        headshot_url: None,
    }
}

/// A KC player's line without a single stat, in the 2026 season.
pub(crate) fn player_stats(gsis_id: &str, week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        season_week: SeasonWeek::new(Season(2026), Week(week)).unwrap(),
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

pub(crate) fn buf_player_stats(week: u8) -> PlayerWeekStats {
    PlayerWeekStats {
        team: TeamAbbr::BUF,
        opponent: Some(TeamAbbr::KC),
        ..player_stats("00-BUF", week)
    }
}

/// A defense's line without a single stat, in the 2026 season.
pub(crate) fn team_stats(team: TeamAbbr, opponent: TeamAbbr, week: u8) -> TeamWeekStats {
    TeamWeekStats {
        season_week: SeasonWeek::new(Season(2026), Week(week)).unwrap(),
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
