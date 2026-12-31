use serde::Deserialize;

use crate::error::NflverseDataError;
use crate::ingest::{count, parse_csv, parse_season_type, yards};
use nfl_model::{PlayerWeekStats, Season, SeasonType, SeasonWeek, TeamAbbr, Week};

/// nflverse stats_player_week_{season}.csv columns (subset we map). Counting
/// stats are Option<f64>: upstream writes NA as an empty cell, meaning 0.
#[derive(Debug, Deserialize)]
struct RawPlayerWeek {
    player_id: String,
    season: u16,
    week: u8,
    season_type: String,
    team: String,
    opponent_team: Option<String>,
    completions: Option<f64>,
    attempts: Option<f64>,
    passing_yards: Option<f64>,
    passing_tds: Option<f64>,
    passing_interceptions: Option<f64>,
    passing_2pt_conversions: Option<f64>,
    carries: Option<f64>,
    rushing_yards: Option<f64>,
    rushing_tds: Option<f64>,
    rushing_2pt_conversions: Option<f64>,
    receptions: Option<f64>,
    targets: Option<f64>,
    receiving_yards: Option<f64>,
    receiving_tds: Option<f64>,
    receiving_2pt_conversions: Option<f64>,
    /// Includes fumbles on returns, which have no column of their own.
    fumbles_lost_total: Option<f64>,
    special_teams_tds: Option<f64>,
    fumble_recovery_tds: Option<f64>,
}

pub(crate) fn parse(asset: &str, bytes: &[u8]) -> Result<Vec<PlayerWeekStats>, NflverseDataError> {
    parse_csv(asset, bytes, |raw: RawPlayerWeek| {
        let season_week = SeasonWeek::new(Season(raw.season), Week(raw.week))
            .ok_or_else(|| format!("invalid absolute week {}", raw.week))?;
        let season_type = parse_season_type(&raw.season_type)?;
        let implied = if season_week.postseason() {
            SeasonType::Post
        } else {
            SeasonType::Reg
        };
        if season_type != implied {
            return Err(format!(
                "season type {season_type:?} conflicts with absolute week {}",
                season_week.week.0
            ));
        }
        Ok(Some(PlayerWeekStats {
            season_week,
            gsis_id: raw.player_id,
            team: raw
                .team
                .parse::<TeamAbbr>()
                .map_err(|error| error.to_string())?,
            opponent: raw
                .opponent_team
                .map(|team| team.parse::<TeamAbbr>())
                .transpose()
                .map_err(|error| error.to_string())?,
            completions: count(raw.completions),
            attempts: count(raw.attempts),
            passing_yards: yards(raw.passing_yards),
            passing_tds: count(raw.passing_tds),
            passing_interceptions: count(raw.passing_interceptions),
            rushing_attempts: count(raw.carries),
            rushing_yards: yards(raw.rushing_yards),
            rushing_tds: count(raw.rushing_tds),
            targets: count(raw.targets),
            receptions: count(raw.receptions),
            receiving_yards: yards(raw.receiving_yards),
            receiving_tds: count(raw.receiving_tds),
            fumbles_lost: count(raw.fumbles_lost_total),
            // saturating_add: three huge-but-valid f64 cells (e.g. malformed
            // upstream data) could each round to u32::MAX in count(); a plain
            // sum would panic (debug) or wrap (release) instead of just
            // saturating at a nonsense-but-safe value.
            two_point_conversions: count(raw.passing_2pt_conversions)
                .saturating_add(count(raw.rushing_2pt_conversions))
                .saturating_add(count(raw.receiving_2pt_conversions)),
            special_teams_tds: count(raw.special_teams_tds),
            fumble_recovery_tds: count(raw.fumble_recovery_tds),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Header + rows verbatim from nflverse stats_player_week_2025.csv (2026-07-01):
    // Aaron Rodgers week 1 (passing) and Matt Prater week 1 (kicking).
    const STATS_CSV: &str = include_str!("../../tests/fixtures/stats_player_week_2025.csv");

    #[test]
    fn maps_a_passing_line() {
        let stats = parse("stats_player_week_2025.csv", STATS_CSV.as_bytes()).unwrap();
        let rodgers = stats.iter().find(|s| s.gsis_id == "00-0023459").unwrap();

        assert_eq!(rodgers.season_week.season, Season(2025));
        assert_eq!(rodgers.season_week.week, Week(1));
        assert!(!rodgers.season_week.postseason());
        assert_eq!(rodgers.team, TeamAbbr::PIT);
        assert_eq!(rodgers.opponent, Some(TeamAbbr::NYJ));
        assert_eq!(rodgers.completions, 22);
        assert_eq!(rodgers.attempts, 30);
        assert_eq!(rodgers.passing_yards, 244);
        assert_eq!(rodgers.passing_tds, 4);
        assert_eq!(rodgers.passing_interceptions, 0);
        assert_eq!(rodgers.rushing_attempts, 1);
        assert_eq!(rodgers.rushing_yards, -1);
    }

    #[test]
    fn ignores_upstream_kicking_columns() {
        let csv = "player_id,season,week,season_type,team,opponent_team,\
passing_yards,fg_made_0_19,fg_made_20_29,fg_made_30_39,fg_made_40_49,\
fg_made_50_59,fg_made_60_,fg_missed,pat_made,pat_missed\n\
00-0000001,2025,1,REG,GB,CHI,244,ignored,ignored,ignored,ignored,\
ignored,ignored,ignored,ignored,ignored\n";
        let stats = parse("stats_player_week_2025.csv", csv.as_bytes()).unwrap();
        let without_kicking = "player_id,season,week,season_type,team,opponent_team,passing_yards\n\
00-0000001,2025,1,REG,GB,CHI,244\n";
        let expected = parse("stats_player_week_2025.csv", without_kicking.as_bytes()).unwrap();

        assert_eq!(stats, expected);
        assert_eq!(stats[0].passing_yards, 244);
    }

    #[test]
    fn garbage_in_a_numeric_column_fails_the_asset() {
        let csv = "player_id,season,week,season_type,team,opponent_team,passing_yards\n\
00-0000001,2025,1,REG,GB,CHI,plenty\n";
        let err = parse("stats_player_week_2025.csv", csv.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("row 2"), "{err}");
    }

    #[test]
    fn a_fumble_lost_on_a_return_counts() {
        let csv = "player_id,season,week,season_type,team,opponent_team,\
rushing_fumbles_lost,receiving_fumbles_lost,sack_fumbles_lost,fumbles_lost_total\n\
00-0000001,2026,16,REG,PHI,HOU,1,0,0,2\n";
        let stats = parse("stats_player_week_2026.csv", csv.as_bytes()).unwrap();
        assert_eq!(stats[0].fumbles_lost, 2);
    }

    #[test]
    fn overflowing_two_point_count_saturates_instead_of_panicking() {
        let csv = "player_id,season,week,season_type,team,opponent_team,\
passing_2pt_conversions,rushing_2pt_conversions,receiving_2pt_conversions\n\
00-0000001,2025,1,REG,GB,CHI,\
99999999999999999999,99999999999999999999,99999999999999999999\n";
        let stats = parse("stats_player_week_2025.csv", csv.as_bytes()).unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].two_point_conversions, u32::MAX);
    }

    fn one_row(week: u8, season_type: &str) -> String {
        format!(
            "player_id,season,week,season_type,team,opponent_team,passing_yards\n\
00-0000001,2025,{week},{season_type},GB,CHI,244\n"
        )
    }

    #[test]
    fn season_week_rejects_weeks_outside_one_through_twenty_two() {
        for week in [0, 23, 30] {
            let err = parse(
                "stats_player_week_2025.csv",
                one_row(week, "REG").as_bytes(),
            )
            .unwrap_err();
            assert!(
                matches!(err, NflverseDataError::Parse { .. }),
                "expected a row parse error, got {err:?}"
            );
            assert!(err.to_string().contains("row 2"), "{err}");
        }
    }

    #[test]
    fn season_week_rejects_a_classification_conflicting_with_the_week() {
        for (week, season_type) in [(18, "POST"), (19, "REG")] {
            let err = parse(
                "stats_player_week_2025.csv",
                one_row(week, season_type).as_bytes(),
            )
            .unwrap_err();
            assert!(
                matches!(err, NflverseDataError::Parse { .. }),
                "expected a row parse error, got {err:?}"
            );
            assert!(err.to_string().contains("row 2"), "{err}");
        }
    }

    #[test]
    fn season_week_keeps_the_season_for_postseason_aliases() {
        for (week, season_type) in [(19, "POST"), (22, "SB")] {
            let stats = parse(
                "stats_player_week_2025.csv",
                one_row(week, season_type).as_bytes(),
            )
            .unwrap();
            assert_eq!(stats[0].season_week.season, Season(2025));
            assert_eq!(stats[0].season_week.week, Week(week));
            assert!(stats[0].season_week.postseason());
        }
    }
}
