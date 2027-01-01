//! ESPN's fantasy game answers one request with every player's and defense's projection and
//! stats for a week, and every player's injury status.

use std::collections::HashMap;

use nfl_model::{
    DefenseProjection, EspnPlayerId, InjuryDesignation, InjuryEntry, InjuryReport,
    PlayerProjection, ProjectedDefenseStats, ProjectedPlayerStats, ProjectionReport, SeasonWeek,
    TeamAbbr,
};
use serde::Deserialize;
use serde_json::json;

use super::EspnClient;

const DEFENSE: u8 = 16;
/// Quarterbacks, running backs, receivers, tight ends and defenses.
const LINEUP_SLOTS: [u8; 5] = [0, 2, 4, 6, 16];

#[derive(Deserialize)]
struct Response {
    players: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    player: FantasyPlayer,
}

/// A player, or a team's whole defense.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FantasyPlayer {
    id: i64,
    first_name: String,
    last_name: String,
    default_position_id: u8,
    pub(super) pro_team_id: u8,
    injury_status: Option<String>,
    #[serde(default)]
    stats: Vec<StatLine>,
}

impl FantasyPlayer {
    /// The team whose defense this is; `None` for a player.
    pub(super) fn defense(&self) -> Option<TeamAbbr> {
        if self.default_position_id == DEFENSE {
            pro_team(self.pro_team_id)
        } else {
            None
        }
    }

    /// The stats from the game with ESPN's id `event`, live or final.
    pub(super) fn game_stats(&self, event: &str) -> Option<&Stats> {
        self.stats
            .iter()
            .find(|line| line.id.strip_prefix("01") == Some(event))
            .map(|line| &line.stats)
    }

    pub(super) fn espn_id(&self) -> EspnPlayerId {
        EspnPlayerId(self.id.to_string())
    }

    pub(super) fn name(&self) -> String {
        format!("{} {}", self.first_name, self.last_name)
    }
}

#[derive(Deserialize)]
struct StatLine {
    id: String,
    stats: Stats,
}

/// Amounts by ESPN's stat number, which leaves out zeros.
#[derive(Deserialize)]
pub(super) struct Stats(HashMap<u16, f64>);

impl Stats {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn sum(&self, numbers: &[u16]) -> f64 {
        numbers.iter().filter_map(|number| self.0.get(number)).sum()
    }
}

impl EspnClient {
    pub(super) async fn fantasy_players(
        &self,
        week: SeasonWeek,
    ) -> Result<Vec<FantasyPlayer>, reqwest::Error> {
        let url = format!(
            "{}/apis/v3/games/ffl/seasons/{}/segments/0/leaguedefaults/3",
            self.config.fantasy_api_base.trim_end_matches('/'),
            week.season
        );
        let filter = json!({"players": {
            "filterSlotIds": {"value": LINEUP_SLOTS},
            "filterStatsForTopScoringPeriodIds": {
                "value": 1,
                "additionalValue": [projection_id(week)],
            },
            "limit": 2000,
            // ESPN refuses a limit without a sort.
            "sortPercOwned": {"sortAsc": false, "sortPriority": 1},
        }});
        let response: Response = self
            .http
            .get(url)
            .query(&[
                // The same stats and injuries as `kona_player_info`, at a tenth of the size.
                ("view", "kona_player_info_edit_draft_strategy"),
                ("scoringPeriodId", &week.week.0.to_string()),
            ])
            .header("x-fantasy-filter", filter.to_string())
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(response
            .players
            .into_iter()
            .map(|entry| entry.player)
            .collect())
    }
}

/// `1` for a projection and `1` for a single week, before the week itself.
fn projection_id(week: SeasonWeek) -> String {
    format!("11{}{}", week.season, week.week.0)
}

pub(super) fn projections(players: &[FantasyPlayer], week: SeasonWeek) -> ProjectionReport {
    let id = projection_id(week);
    let mut report = ProjectionReport {
        players: Vec::new(),
        defenses: Vec::new(),
    };
    for player in players {
        let Some(line) = player.stats.iter().find(|line| line.id == id) else {
            continue;
        };
        match player.defense() {
            Some(team) => report.defenses.push(DefenseProjection {
                team,
                stats: defense_stats(&line.stats),
            }),
            None => report.players.push(PlayerProjection {
                espn_id: player.espn_id(),
                name: player.name(),
                team: pro_team(player.pro_team_id),
                stats: player_stats(&line.stats),
            }),
        }
    }
    report
}

pub(super) fn injuries(players: &[FantasyPlayer]) -> InjuryReport {
    let entries = players
        .iter()
        .filter_map(|player| {
            let designation = match player.injury_status.as_deref()? {
                "QUESTIONABLE" => InjuryDesignation::Questionable,
                "DOUBTFUL" => InjuryDesignation::Doubtful,
                "OUT" => InjuryDesignation::Out,
                "INJURY_RESERVE" => InjuryDesignation::InjuredReserve,
                _ => return None,
            };
            Some(InjuryEntry {
                espn_id: player.espn_id(),
                designation,
            })
        })
        .collect();
    InjuryReport { entries }
}

pub(super) fn player_stats(stats: &Stats) -> ProjectedPlayerStats {
    ProjectedPlayerStats {
        passing_yards: stats.sum(&[3]),
        passing_tds: stats.sum(&[4]),
        passing_interceptions: stats.sum(&[20]),
        rushing_yards: stats.sum(&[24]),
        rushing_tds: stats.sum(&[25]),
        receptions: stats.sum(&[53]),
        receiving_yards: stats.sum(&[42]),
        receiving_tds: stats.sum(&[43]),
        fumbles_lost: stats.sum(&[72]),
        two_point_conversions: stats.sum(&[19, 26, 44]),
        special_teams_tds: stats.sum(&[101, 102]),
        fumble_recovery_tds: stats.sum(&[63]),
    }
}

pub(super) fn defense_stats(stats: &Stats) -> ProjectedDefenseStats {
    ProjectedDefenseStats {
        sacks: stats.sum(&[99]),
        interceptions: stats.sum(&[95]),
        fumble_recoveries: stats.sum(&[96]),
        touchdowns: stats.sum(&[105]),
        safeties: stats.sum(&[98]),
        blocked_kicks: stats.sum(&[97]),
        conversion_returns: stats.sum(&[206]),
        points_allowed: Some(stats.sum(&[120])),
    }
}

/// `None` for a free agent.
pub(super) fn pro_team(id: u8) -> Option<TeamAbbr> {
    use TeamAbbr::*;
    Some(match id {
        1 => ATL,
        2 => BUF,
        3 => CHI,
        4 => CIN,
        5 => CLE,
        6 => DAL,
        7 => DEN,
        8 => DET,
        9 => GB,
        10 => TEN,
        11 => IND,
        12 => KC,
        13 => LV,
        14 => LA,
        15 => MIA,
        16 => MIN,
        17 => NE,
        18 => NO,
        19 => NYG,
        20 => NYJ,
        21 => PHI,
        22 => ARI,
        23 => PIT,
        24 => LAC,
        25 => SF,
        26 => SEA,
        27 => TB,
        28 => WAS,
        29 => CAR,
        30 => JAX,
        33 => BAL,
        34 => HOU,
        _ => return None,
    })
}
