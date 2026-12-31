//! The season week by week: played, missed, and bye weeks.

use std::collections::HashMap;

use nfl_data::scoring::score_player;
use nfl_data::{Appearance, PlayerInsights};
use nfl_model::{Game, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, Week};

use crate::format::{format_points, format_thousands, short_date};
use crate::players::service::versus;

pub struct LogSources<'a> {
    pub season: Season,
    pub stats: &'a [PlayerWeekStats],
    /// The player's team each week, from weekly rosters.
    pub teams: &'a HashMap<Week, TeamAbbr>,
    pub games: &'a [Game],
    pub prices: &'a HashMap<Week, WeekPrice>,
    pub insights: &'a PlayerInsights,
}

pub struct WeekPrice {
    pub salary: u32,
    pub projected: Option<f64>,
}

/// The slate's own week, charted as a projection before it is played.
#[derive(Clone, Copy)]
pub struct UpcomingWeek {
    pub week: Week,
    pub projected: f64,
}

pub struct GameRow {
    pub(super) week: Week,
    /// `"vs New Orleans Saints"`; `"Bye"` in a bye week.
    pub opponent: String,
    /// `"Dec 13"`.
    pub date: Option<String>,
    /// `"W 52–35"`.
    pub result: Option<String>,
    /// `["31 car, 174 yds, 3 TD", "2 of 2 targets, 21 yds"]`.
    pub stats: Vec<String>,
    /// `"76% of snaps"`.
    pub snaps: Option<String>,
    /// `"$8,900"`.
    pub salary: Option<String>,
    pub(super) projected: Option<f64>,
    pub(super) outcome: Outcome,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Outcome {
    Played(f64),
    DidNotPlay,
    /// No stat line: the player recorded nothing, or it has not arrived yet.
    NoStats,
    Bye,
}

impl GameRow {
    fn bye(week: Week) -> Self {
        Self {
            week,
            opponent: "Bye".into(),
            date: None,
            result: None,
            stats: Vec::new(),
            snaps: None,
            salary: None,
            projected: None,
            outcome: Outcome::Bye,
        }
    }

    pub fn week_label(&self) -> String {
        week_label(self.week)
    }

    pub fn is_bye(&self) -> bool {
        self.outcome == Outcome::Bye
    }

    pub fn points_str(&self) -> Option<String> {
        self.points().map(format_points)
    }

    pub fn projected_str(&self) -> Option<String> {
        self.projected.map(|points| format!("{points:.1}"))
    }

    /// Why there are no points; empty for a played or bye week.
    pub fn absence(&self) -> &'static str {
        match self.outcome {
            Outcome::DidNotPlay => "Did not play",
            Outcome::NoStats => "No stats",
            Outcome::Played(_) | Outcome::Bye => "",
        }
    }

    pub(super) fn points(&self) -> Option<f64> {
        match self.outcome {
            Outcome::Played(points) => Some(points),
            _ => None,
        }
    }
}

/// Every finished week since the player joined a roster, newest first.
pub fn rows(sources: LogSources) -> Vec<GameRow> {
    let by_week: HashMap<Week, &PlayerWeekStats> = sources
        .stats
        .iter()
        .map(|stats| (stats.season_week.week, stats))
        .collect();
    let last = sources
        .games
        .iter()
        .filter(|game| game.is_final())
        .map(|game| game.season_week.week)
        .chain(by_week.keys().copied())
        .max()
        .unwrap_or(Week(0));

    let mut last_team = None;
    let mut rows: Vec<GameRow> = SeasonWeek::for_season(sources.season)
        .take_while(|season_week| season_week.week <= last)
        .filter_map(|season_week| {
            let stats = by_week.get(&season_week.week).copied();
            last_team = stats
                .map(|stats| stats.team)
                .or_else(|| sources.teams.get(&season_week.week).copied())
                .or(last_team);
            let team = last_team?;
            let game = sources
                .games
                .iter()
                .find(|game| game.season_week.week == season_week.week && game.has_team(team));
            // Rosters skip byes, so absence means a release only when the team played.
            let released = stats.is_none()
                && game.is_some()
                && !sources.teams.is_empty()
                && !sources.teams.contains_key(&season_week.week);
            if released {
                last_team = None;
                return None;
            }
            row(season_week, team, stats, game, &sources)
        })
        .collect();
    rows.reverse();
    rows
}

fn row(
    season_week: SeasonWeek,
    team: TeamAbbr,
    stats: Option<&PlayerWeekStats>,
    game: Option<&Game>,
    sources: &LogSources,
) -> Option<GameRow> {
    let week = season_week.week;
    let appearance = game.map_or(Appearance::Unknown, |game| {
        sources.insights.appearance(game)
    });
    let outcome = match (stats, game) {
        (Some(stats), _) => Outcome::Played(score_player(stats).total),
        (None, Some(game)) if !game.is_final() => return None,
        (None, Some(_)) if appearance == Appearance::Missed => Outcome::DidNotPlay,
        (None, Some(_)) => Outcome::NoStats,
        (None, None) if season_week.postseason() => return None,
        (None, None) => return Some(GameRow::bye(week)),
    };
    let opponent = match (game, stats.and_then(|stats| stats.opponent)) {
        (Some(game), _) => versus(game, team),
        (None, Some(opponent)) => opponent.full_name().into(),
        (None, None) => "—".into(),
    };
    let price = sources.prices.get(&week);
    Some(GameRow {
        week,
        opponent,
        date: game.and_then(|game| game.kickoff).map(short_date),
        result: game.and_then(|game| result(game, team)),
        stats: stats.map(stat_groups).unwrap_or_default(),
        snaps: snap_share(appearance),
        salary: price.map(|price| format!("${}", format_thousands(price.salary.into()))),
        projected: price
            .and_then(|price| price.projected)
            .or_else(|| sources.insights.projections.get(&week).copied()),
        outcome,
    })
}

/// `"76% of snaps"`, when reported.
pub(super) fn snap_share(appearance: Appearance) -> Option<String> {
    match appearance {
        Appearance::Played(Some(share)) => Some(format!("{:.0}% of snaps", share * 100.0)),
        _ => None,
    }
}

/// `"W 52–35"`, the player's team first.
pub(super) fn result(game: &Game, team: TeamAbbr) -> Option<String> {
    let (home, away) = (game.home_score?, game.away_score?);
    let (own, other) = if game.home_team == team {
        (home, away)
    } else {
        (away, home)
    };
    let letter = match own.cmp(&other) {
        std::cmp::Ordering::Greater => "W",
        std::cmp::Ordering::Less => "L",
        std::cmp::Ordering::Equal => "T",
    };
    Some(format!("{letter} {own}–{other}"))
}

pub(super) fn stat_groups(stats: &PlayerWeekStats) -> Vec<String> {
    let group = |used: bool, lead: String, yards: i32, extras: &[(u32, &str)]| {
        used.then(|| {
            let mut text = format!("{lead}, {yards} yds");
            for (count, label) in extras.iter().filter(|(count, _)| *count > 0) {
                text.push_str(&format!(", {count} {label}"));
            }
            text
        })
    };
    let count = |count: u32, label: &str| (count > 0).then(|| format!("{count} {label}"));
    [
        group(
            stats.attempts > 0,
            format!("{}/{} passing", stats.completions, stats.attempts),
            stats.passing_yards,
            &[
                (stats.passing_tds, "TD"),
                (stats.passing_interceptions, "INT"),
            ],
        ),
        group(
            stats.rushing_attempts > 0 || stats.rushing_yards != 0,
            format!("{} car", stats.rushing_attempts),
            stats.rushing_yards,
            &[(stats.rushing_tds, "TD")],
        ),
        group(
            stats.targets > 0 || stats.receptions > 0,
            format!("{} of {} targets", stats.receptions, stats.targets),
            stats.receiving_yards,
            &[(stats.receiving_tds, "TD")],
        ),
        count(stats.two_point_conversions, "two-pt"),
        count(stats.special_teams_tds, "return TD"),
        count(stats.fumble_recovery_tds, "fumble TD"),
        count(stats.fumbles_lost, "fumble lost"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `"Wk 1"`..`"Wk 18"`, then the postseason rounds.
pub(super) fn week_label(week: Week) -> String {
    match week.0 {
        19.. => short_week(week),
        _ => format!("Wk {}", short_week(week)),
    }
}

/// `"1"`..`"18"`, then `"WC"`, `"DIV"`, `"CONF"`, `"SB"`.
pub(super) fn short_week(week: Week) -> String {
    match week.0 {
        19 => "WC".into(),
        20 => "DIV".into(),
        21 => "CONF".into(),
        22 => "SB".into(),
        week => week.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::factories;
    use time::macros::datetime;

    fn game(week: u8, away: TeamAbbr, home: TeamAbbr, score: Option<(i32, i32)>) -> Game {
        Game {
            away_team: away,
            home_team: home,
            away_score: score.map(|(away, _)| away),
            home_score: score.map(|(_, home)| home),
            ..factories::game_at("g", week, datetime!(2025-09-21 17:00 UTC))
        }
    }

    #[test]
    fn explains_missed_and_bye_weeks_and_follows_a_trade_and_release() {
        use TeamAbbr::{BUF, DAL, KC, MIA, SEA};
        let stats = [
            factories::rb_stats("00-A", 1, 40),
            PlayerWeekStats {
                team: DAL,
                ..factories::rb_stats("00-A", 4, 60)
            },
        ];
        let games = [
            game(1, BUF, KC, Some((20, 17))),
            game(2, KC, MIA, Some((31, 10))),
            game(3, DAL, BUF, Some((7, 13))),
            game(3, KC, SEA, Some((20, 6))),
            game(4, DAL, SEA, Some((24, 24))),
            game(4, KC, BUF, Some((3, 0))),
            game(6, MIA, DAL, Some((14, 21))),
            game(7, DAL, KC, Some((10, 9))),
            game(8, KC, MIA, Some((3, 6))),
        ];

        let rows = rows(LogSources {
            season: Season(2025),
            stats: &stats,
            games: &games,
            prices: &HashMap::new(),
            insights: &PlayerInsights::default(),
            teams: &HashMap::from([(Week(2), KC), (Week(3), DAL), (Week(6), DAL)]),
        });

        let shown: Vec<_> = rows
            .iter()
            .map(|row| {
                let result = row.result.as_deref().unwrap_or_default();
                format!("{} {} {result}", row.week_label(), row.opponent)
            })
            .collect();
        assert_eq!(
            shown,
            [
                "Wk 6 vs Miami Dolphins W 21–14",
                "Wk 5 Bye ",
                "Wk 4 at Seattle Seahawks T 24–24",
                "Wk 3 at Buffalo Bills L 7–13",
                "Wk 2 at Miami Dolphins W 31–10",
                "Wk 1 vs Buffalo Bills L 17–20",
            ]
        );
        assert_eq!(rows[0].absence(), "No stats");
        assert_eq!(rows[0].points_str(), None);
    }

    #[test]
    fn stats_read_in_plain_words() {
        let stats = PlayerWeekStats {
            rushing_attempts: 31,
            rushing_tds: 3,
            targets: 3,
            receptions: 2,
            receiving_yards: 21,
            fumbles_lost: 1,
            ..factories::rb_stats("00-A", 1, 174)
        };
        assert_eq!(
            stat_groups(&stats),
            [
                "31 car, 174 yds, 3 TD",
                "2 of 3 targets, 21 yds",
                "1 fumble lost"
            ]
        );
    }
}
