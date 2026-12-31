//! Where a player stands at their position, and how hard the opponent is on it.

use std::collections::{HashMap, HashSet};

use nfl_model::{DfsPosition, Game, NflPlayerId, PlayerWeekStats, SeasonWeek, TeamAbbr, Week};

use crate::{NflData, NflDataError};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PositionRanks {
    /// By season fantasy points; 1 is the most.
    pub player: Option<usize>,
    pub matchup: Option<MatchupRank>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchupRank {
    /// 1 allows the fewest points per game to the position.
    pub fewest: usize,
    /// 1 allows the most.
    pub most: usize,
    pub allowed_per_game: f64,
}

impl NflData {
    /// Ranks over `before`'s season up to, and not including, that week.
    pub async fn position_ranks(
        &self,
        id: &NflPlayerId,
        position: DfsPosition,
        opponent: TeamAbbr,
        before: SeasonWeek,
    ) -> Result<PositionRanks, NflDataError> {
        let (rows, games) = tokio::try_join!(
            async {
                Ok(self
                    .nflverse
                    .position_stats_before(position, before)
                    .await?)
            },
            self.season_games(before.season),
        )?;
        Ok(rank(&rows, &games, id, opponent))
    }
}

fn rank(
    rows: &[PlayerWeekStats],
    games: &[Game],
    id: &NflPlayerId,
    opponent: TeamAbbr,
) -> PositionRanks {
    let mut scored: HashMap<&str, f64> = HashMap::new();
    // Every finished game in a week with stats counts, so a defense that gave
    // the position nothing is credited for it.
    let weeks: HashSet<Week> = rows.iter().map(|row| row.season_week.week).collect();
    let mut allowed: HashMap<(TeamAbbr, Week), f64> = games
        .iter()
        .filter(|game| game.is_final() && weeks.contains(&game.season_week.week))
        .flat_map(|game| [game.home_team, game.away_team].map(|team| (team, game.season_week.week)))
        .map(|played| (played, 0.0))
        .collect();
    for row in rows {
        let points = super::score_player(row).total;
        *scored.entry(&row.gsis_id).or_default() += points;
        if let Some(defense) = row.opponent {
            *allowed.entry((defense, row.season_week.week)).or_default() += points;
        }
    }
    let mut weekly: HashMap<TeamAbbr, Vec<f64>> = HashMap::new();
    for ((team, _), points) in allowed {
        weekly.entry(team).or_default().push(points);
    }
    let per_game: HashMap<TeamAbbr, f64> = weekly
        .into_iter()
        .map(|(team, points)| (team, points.iter().sum::<f64>() / points.len() as f64))
        .collect();
    PositionRanks {
        player: scored
            .get(id.as_ref())
            .map(|own| 1 + scored.values().filter(|other| above(**other, *own)).count()),
        matchup: per_game.get(&opponent).map(|own| MatchupRank {
            fewest: 1 + per_game
                .values()
                .filter(|other| above(*own, **other))
                .count(),
            most: 1 + per_game
                .values()
                .filter(|other| above(**other, *own))
                .count(),
            allowed_per_game: *own,
        }),
    }
}

/// Whether `a` beats `b` by more than summation error, so ties hold.
fn above(a: f64, b: f64) -> bool {
    a - b > 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfl_model::Season;

    fn row(id: &str, week: u8, opponent: TeamAbbr, yards: i32) -> PlayerWeekStats {
        PlayerWeekStats {
            season_week: SeasonWeek::new(Season(2025), Week(week)).unwrap(),
            gsis_id: id.into(),
            team: TeamAbbr::SF,
            opponent: Some(opponent),
            rushing_yards: yards,
            completions: 0,
            attempts: 0,
            passing_yards: 0,
            passing_tds: 0,
            passing_interceptions: 0,
            rushing_attempts: 0,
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

    #[test]
    fn matchups_rank_by_points_per_game_and_count_shutouts() {
        let rows = [
            row("A", 1, TeamAbbr::CIN, 50),
            row("B", 1, TeamAbbr::CIN, 30),
            row("A", 2, TeamAbbr::KC, 60),
            row("C", 2, TeamAbbr::BUF, 60),
        ];
        // Cincinnati held its second opponent's backs to nothing.
        let shutout = Game {
            game_id: "g".into(),
            season_week: rows[2].season_week,
            kickoff: None,
            home_team: TeamAbbr::CIN,
            away_team: TeamAbbr::NE,
            home_score: Some(20),
            away_score: Some(3),
        };

        let ranks = rank(&rows, &[shutout], &NflPlayerId("B".into()), TeamAbbr::CIN);

        assert_eq!(ranks.player, Some(3));
        assert_eq!(
            ranks.matchup,
            Some(MatchupRank {
                fewest: 2,
                most: 3,
                allowed_per_game: 4.0
            })
        );
        let tied = rank(&rows, &[], &NflPlayerId("Z".into()), TeamAbbr::KC);
        assert_eq!(tied.player, None);
        assert_eq!(
            tied.matchup.map(|rank| rank.most),
            Some(2),
            "level with Buffalo, behind only Cincinnati's 8"
        );
    }
}
