//! nflverse-backed reads.

use nflverse_data::NflverseData;

use crate::{NflData, NflDataError};
use nfl_model::{
    Game, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, TeamWeekStats, WeeklyRosterEntry,
};

/// All cached games for a season, ordered by week.
pub(crate) async fn games(
    nflverse: &NflverseData,
    season: Season,
) -> Result<Vec<Game>, NflDataError> {
    nflverse.games(season).await.map_err(NflDataError::Nflverse)
}

impl NflData {
    /// The season's games, scores included once final.
    pub async fn season_games(&self, season: Season) -> Result<Vec<Game>, NflDataError> {
        games(&self.nflverse, season).await
    }

    /// All cached players, ordered by name.
    pub async fn players(&self) -> Result<Vec<Player>, NflDataError> {
        self.nflverse
            .players()
            .await
            .map_err(NflDataError::Nflverse)
    }

    /// A team's cached roster for one week, ordered by player name.
    pub async fn weekly_roster(
        &self,
        season_week: SeasonWeek,
        team: &TeamAbbr,
    ) -> Result<Vec<WeeklyRosterEntry>, NflDataError> {
        self.nflverse
            .weekly_roster(season_week, team)
            .await
            .map_err(NflDataError::Nflverse)
    }

    /// All players' cached stat lines for one week, ordered by player GSIS id.
    pub async fn player_week_stats(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<PlayerWeekStats>, NflDataError> {
        self.nflverse
            .player_week_stats(season_week)
            .await
            .map_err(NflDataError::Nflverse)
    }

    /// One player's cached stat lines for a season, ordered by week.
    /// The team a player was rostered on in each week, trades included.
    pub async fn player_season_teams(
        &self,
        id: &nfl_model::NflPlayerId,
        season: Season,
    ) -> Result<std::collections::HashMap<nfl_model::Week, TeamAbbr>, NflDataError> {
        self.nflverse
            .player_season_teams(id.as_ref(), season)
            .await
            .map_err(NflDataError::Nflverse)
    }

    pub async fn player_season_stats(
        &self,
        id: &nfl_model::NflPlayerId,
        season: Season,
    ) -> Result<Vec<PlayerWeekStats>, NflDataError> {
        self.nflverse
            .player_season_stats(id.as_ref(), season)
            .await
            .map_err(NflDataError::Nflverse)
    }

    /// All teams' pbp-derived DST lines for one week (sacks, takeaways, TDs,
    /// blocks, conversion returns, and points_allowed = the opponent's
    /// offensive points). Ordered by team.
    pub async fn team_week_stats(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<TeamWeekStats>, NflDataError> {
        self.nflverse
            .team_week_stats(season_week)
            .await
            .map_err(NflDataError::Nflverse)
    }
}
