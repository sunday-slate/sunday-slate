//! Sleeper's unofficial API. One response has every player's and defense's stats for a week, live
//! or final, or their projections.

use std::collections::HashMap;
use std::time::Duration;

use nfl_model::{
    DefenseProjection, EspnPlayerId, LiveGame, LivePlayerStats, LiveTeamStats, PlayerProjection,
    ProjectedDefenseStats, ProjectedPlayerStats, ProjectionReport, SeasonWeek, TeamAbbr,
};
use serde::Deserialize;

const POSITIONS: [&str; 5] = ["QB", "RB", "WR", "TE", "DEF"];
/// Sleeper numbers the playoff weeks from 1.
const REGULAR_SEASON_WEEKS: u8 = 18;

#[derive(Debug, Clone)]
pub struct SleeperConfig {
    pub api_base: String,
}

impl Default for SleeperConfig {
    fn default() -> Self {
        Self {
            api_base: "https://api.sleeper.app".into(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct SleeperClient {
    http: reqwest::Client,
    config: SleeperConfig,
}

pub(crate) struct WeekStats(Vec<Row>);

/// The stats of a player, or of a team's whole defense.
#[derive(Deserialize)]
struct Row {
    player_id: String,
    player: Player,
    team: Option<String>,
    stats: Stats,
}

#[derive(Deserialize)]
struct Player {
    first_name: String,
    last_name: String,
    position: String,
}

/// Amounts by Sleeper's name for the stat, which leaves out zeros.
#[derive(Deserialize)]
struct Stats(HashMap<String, f64>);

impl SleeperClient {
    pub(crate) fn new(config: SleeperConfig) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { http, config })
    }

    pub(crate) async fn week_stats(&self, week: SeasonWeek) -> Result<WeekStats, reqwest::Error> {
        self.week("stats", week).await
    }

    /// Sleeper has these for the regular season only.
    pub(crate) async fn week_projections(
        &self,
        week: SeasonWeek,
    ) -> Result<WeekStats, reqwest::Error> {
        self.week("projections", week).await
    }

    async fn week(&self, kind: &str, week: SeasonWeek) -> Result<WeekStats, reqwest::Error> {
        let (season_type, number) = if week.postseason() {
            ("post", week.week.0 - REGULAR_SEASON_WEEKS)
        } else {
            ("regular", week.week.0)
        };
        let url = format!(
            "{}/{kind}/nfl/{}/{number}",
            self.config.api_base.trim_end_matches('/'),
            week.season
        );
        let rows = self
            .http
            .get(url)
            .query(&[("season_type", season_type)])
            .query(&POSITIONS.map(|position| ("position[]", position)))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(WeekStats(rows))
    }
}

impl WeekStats {
    /// `None` until Sleeper has the game, a few minutes after kickoff.
    pub(crate) fn game(
        &self,
        game: &LiveGame,
    ) -> Option<(Vec<LivePlayerStats>, Vec<LiveTeamStats>)> {
        let defense = |team| {
            self.0
                .iter()
                .find(|row| row.is_defense() && row.team() == Some(team))
                .map(|row| &row.stats)
        };
        let (home, away) = (defense(game.home_team)?, defense(game.away_team)?);
        let players = self
            .active_players()
            .filter(|row| {
                row.team()
                    .is_some_and(|team| team == game.home_team || team == game.away_team)
            })
            .map(Row::player_stats)
            .collect();
        let defenses = vec![
            defense_stats(game.home_team, home, game.away_team, away),
            defense_stats(game.away_team, away, game.home_team, home),
        ];
        Some((players, defenses))
    }

    /// The rows as projections of the players in `espn_ids`, which has ESPN's id by Sleeper's,
    /// and of every defense.
    pub(crate) fn projections(&self, espn_ids: &HashMap<String, EspnPlayerId>) -> ProjectionReport {
        ProjectionReport {
            players: self
                .active_players()
                .filter_map(|row| {
                    Some(PlayerProjection {
                        espn_id: espn_ids.get(&row.player_id)?.clone(),
                        name: row.name(),
                        team: row.team(),
                        stats: row.stats.player(),
                    })
                })
                .collect(),
            defenses: self
                .0
                .iter()
                .filter(|row| row.is_defense())
                .filter_map(|row| {
                    Some(DefenseProjection {
                        team: row.team()?,
                        stats: row.stats.defense(),
                    })
                })
                .collect(),
        }
    }

    /// The players who play, or are expected to.
    fn active_players(&self) -> impl Iterator<Item = &Row> {
        self.0
            .iter()
            .filter(|row| !row.is_defense() && row.stats.sum(&["gp"]) > 0.0)
    }
}

impl Row {
    fn is_defense(&self) -> bool {
        self.player.position == "DEF"
    }

    fn team(&self) -> Option<TeamAbbr> {
        self.team.as_deref()?.parse().ok()
    }

    fn name(&self) -> String {
        format!("{} {}", self.player.first_name, self.player.last_name)
    }

    fn player_stats(&self) -> LivePlayerStats {
        let stats = &self.stats;
        let line = stats.player();
        LivePlayerStats {
            sleeper_id: Some(self.player_id.clone()),
            name: Some(self.name()),
            team: self.team(),
            position: Some(self.player.position.clone()),
            attempts: stats.sum(&["pass_att"]) as u32,
            completions: stats.sum(&["pass_cmp"]) as u32,
            passing_yards: line.passing_yards as i32,
            passing_tds: line.passing_tds as u32,
            passing_interceptions: line.passing_interceptions as u32,
            rushing_attempts: stats.sum(&["rush_att"]) as u32,
            rushing_yards: line.rushing_yards as i32,
            rushing_tds: line.rushing_tds as u32,
            targets: stats.sum(&["rec_tgt"]) as u32,
            receptions: line.receptions as u32,
            receiving_yards: line.receiving_yards as i32,
            receiving_tds: line.receiving_tds as u32,
            fumbles_lost: line.fumbles_lost as u32,
            two_point_conversions: line.two_point_conversions as u32,
            special_teams_tds: line.special_teams_tds as u32,
            fumble_recovery_tds: line.fumble_recovery_tds as u32,
            ..LivePlayerStats::default()
        }
    }
}

fn defense_stats(
    team: TeamAbbr,
    stats: &Stats,
    opponent: TeamAbbr,
    opposing: &Stats,
) -> LiveTeamStats {
    // Our rules do not charge a defense for touchdowns and conversions that the
    // opponent's special teams and defense scored.
    let not_charged = 6.0 * opposing.sum(&["def_st_td"]) + 2.0 * opposing.sum(&["def_2pt"]);
    let line = stats.defense();
    LiveTeamStats {
        team,
        opponent,
        sacks: line.sacks as u32,
        interceptions: line.interceptions as u32,
        fumble_recoveries: line.fumble_recoveries as u32,
        safeties: line.safeties as u32,
        touchdowns: line.touchdowns as u32,
        blocked_kicks: line.blocked_kicks as u32,
        conversion_returns: line.conversion_returns as u32,
        points_allowed: line
            .points_allowed
            .map(|allowed| (allowed - not_charged) as i32),
    }
}

impl Stats {
    fn sum(&self, names: &[&str]) -> f64 {
        names.iter().filter_map(|name| self.0.get(*name)).sum()
    }

    fn player(&self) -> ProjectedPlayerStats {
        ProjectedPlayerStats {
            passing_yards: self.sum(&["pass_yd"]),
            passing_tds: self.sum(&["pass_td"]),
            passing_interceptions: self.sum(&["pass_int"]),
            rushing_yards: self.sum(&["rush_yd"]),
            rushing_tds: self.sum(&["rush_td"]),
            receptions: self.sum(&["rec"]),
            receiving_yards: self.sum(&["rec_yd"]),
            receiving_tds: self.sum(&["rec_td"]),
            fumbles_lost: self.sum(&["fum_lost"]),
            two_point_conversions: self.sum(&["pass_2pt", "rush_2pt", "rec_2pt"]),
            special_teams_tds: self.sum(&["st_td"]),
            fumble_recovery_tds: self.sum(&["fum_rec_td"]),
        }
    }

    fn defense(&self) -> ProjectedDefenseStats {
        ProjectedDefenseStats {
            sacks: self.sum(&["sack"]),
            interceptions: self.sum(&["int"]),
            fumble_recoveries: self.sum(&["fum_rec", "def_st_fum_rec"]),
            touchdowns: self.sum(&["def_td", "def_st_td"]),
            safeties: self.sum(&["safe"]),
            blocked_kicks: self.sum(&["blk_kick"]),
            conversion_returns: self.sum(&["def_2pt"]),
            points_allowed: Some(self.sum(&["pts_allow"])),
        }
    }
}

#[cfg(test)]
mod tests {
    use nfl_fakes::FakeSleeper;
    use nfl_model::{Season, Week};

    use super::*;
    use crate::test::test_support::sleeper_config;

    /// The sample has CLE at BAL in its second quarter, and ATL at MIN from another week, in
    /// which the Vikings returned a kick for a touchdown.
    #[tokio::test]
    async fn recorded_games_have_their_stats() {
        let week = SeasonWeek::new(Season(2026), Week(16)).unwrap();
        let sleeper = FakeSleeper::start().await;
        sleeper.set_stats(week, include_str!("sleeper/samples/stats.json"));
        let client = SleeperClient::new(sleeper_config(&sleeper)).unwrap();
        let stats = client.week_stats(week).await.unwrap();
        let game = |away_team, home_team| {
            stats.game(&LiveGame {
                game_id: String::new(),
                season_week: week,
                kickoff: None,
                home_team,
                away_team,
            })
        };

        let (players, defenses) = game(TeamAbbr::CLE, TeamAbbr::BAL).unwrap();
        let mut names: Vec<_> = players
            .iter()
            .filter_map(|row| row.name.as_deref())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["Jacoby Brissett", "Justice Hill"],
            "Lamar Jackson has not played"
        );
        let hill = players
            .iter()
            .find(|row| row.sleeper_id.as_deref() == Some("5995"))
            .unwrap();
        assert_eq!((hill.rushing_yards, hill.rushing_tds), (30, 1));
        assert_eq!((defenses[0].team, defenses[0].sacks), (TeamAbbr::BAL, 1));

        let (_, defenses) = game(TeamAbbr::ATL, TeamAbbr::MIN).unwrap();
        let line = |row: &LiveTeamStats| {
            (
                row.team,
                row.interceptions,
                row.fumble_recoveries,
                row.touchdowns,
                row.points_allowed,
            )
        };
        assert_eq!(line(&defenses[0]), (TeamAbbr::MIN, 3, 1, 1, Some(14)));
        assert_eq!(
            line(&defenses[1]),
            (TeamAbbr::ATL, 1, 0, 0, Some(22)),
            "of the 28 points, the kick return's 6 are not charged to the defense"
        );

        assert!(game(TeamAbbr::BUF, TeamAbbr::KC).is_none());
    }

    /// The sample has Derrick Henry, the injured Lamar Jackson and the Ravens, before their game.
    #[tokio::test]
    async fn recorded_projections_leave_out_players_who_will_not_play() {
        let week = SeasonWeek::new(Season(2026), Week(16)).unwrap();
        let sleeper = FakeSleeper::start().await;
        sleeper.set_projections(week, include_str!("sleeper/samples/projections.json"));
        let client = SleeperClient::new(sleeper_config(&sleeper)).unwrap();
        let espn_ids = [("3198", "3043078"), ("4881", "3916387")]
            .map(|(sleeper, espn)| (sleeper.to_owned(), EspnPlayerId(espn.into())))
            .into();

        let report = client
            .week_projections(week)
            .await
            .unwrap()
            .projections(&espn_ids);

        let [henry] = &report.players[..] else {
            panic!("only Henry plays: {:?}", report.players);
        };
        assert_eq!(henry.espn_id, EspnPlayerId("3043078".into()));
        assert_eq!(
            (henry.stats.rushing_yards, henry.stats.rushing_tds),
            (64.67, 0.89)
        );
        let ravens = &report.defenses[0];
        assert_eq!(ravens.team, TeamAbbr::BAL);
        assert_eq!(
            (ravens.stats.sacks, ravens.stats.points_allowed),
            (2.49, Some(19.75))
        );
    }
}
