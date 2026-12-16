//! Game and player fixtures for live-scoring tests.

use crate::{Game, Player, Season, SeasonWeek, TeamAbbr, Week};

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
