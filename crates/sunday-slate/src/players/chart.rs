//! The points chart: a column per week, with the projection marked on it.

use crate::players::game_log::{GameRow, UpcomingWeek, short_week, week_label};

/// The axis never tops out lower than this, so a quiet season looks quiet.
const MIN_TOP: f64 = 20.0;
const AXIS_STEP: f64 = 10.0;
const MAX_TICKS: f64 = 4.0;

pub struct PointsChart {
    /// Oldest first.
    pub columns: Vec<Column>,
    /// Gridline values from the top down, zero left out.
    pub ticks: Vec<Tick>,
}

pub struct Tick {
    pub value: u32,
    pub percent: f64,
}

pub struct Column {
    /// The bare number, `"14"`, or a postseason round.
    pub label: String,
    /// What the readout says, `"Wk 14 vs New Orleans Saints: 41.5, projected 18.0"`.
    pub detail: String,
    pub actual_percent: Option<f64>,
    pub projected_percent: Option<f64>,
}

impl PointsChart {
    /// `None` until two games are played: one column is not a trend.
    /// `games` is newest first.
    pub fn new(games: &[GameRow], upcoming: Option<UpcomingWeek>) -> Option<Self> {
        if games.iter().filter(|game| game.points().is_some()).count() < 2 {
            return None;
        }
        let upcoming = upcoming.filter(|next| games.iter().all(|game| game.week < next.week));
        let highest = games
            .iter()
            .flat_map(|game| [game.points(), game.projected])
            .flatten()
            .chain(upcoming.map(|next| next.projected))
            .fold(MIN_TOP, f64::max);
        let top = (highest / AXIS_STEP).ceil() * AXIS_STEP;
        let percent = |points: f64| (points / top * 100.0).clamp(0.0, 100.0);

        let mut columns: Vec<Column> = games
            .iter()
            .rev()
            .map(|game| Column {
                label: short_week(game.week),
                detail: detail(game),
                actual_percent: game.points().map(percent),
                projected_percent: game.projected.map(percent),
            })
            .collect();
        columns.extend(upcoming.map(|next| Column {
            label: short_week(next.week),
            detail: format!("{}: projected {:.1}", week_label(next.week), next.projected),
            actual_percent: None,
            projected_percent: Some(percent(next.projected)),
        }));
        let step = (top / AXIS_STEP / MAX_TICKS).ceil() * AXIS_STEP;
        let ticks = (1..=MAX_TICKS as u32)
            .map(|n| f64::from(n) * step)
            .filter(|value| *value <= top)
            .map(|value| Tick {
                value: value as u32,
                percent: percent(value),
            })
            .collect();
        Some(Self { columns, ticks })
    }

    pub fn has_projections(&self) -> bool {
        self.columns
            .iter()
            .any(|column| column.projected_percent.is_some())
    }

    /// The newest played week, for the readout before anyone picks a column.
    pub fn latest_detail(&self) -> &str {
        self.columns
            .iter()
            .rfind(|column| column.actual_percent.is_some())
            .map_or("", |column| &column.detail)
    }
}

fn detail(game: &GameRow) -> String {
    let outcome = match game.points() {
        Some(points) => format!("{points:.1}"),
        None => game.absence().to_lowercase(),
    };
    let week = game.week_label();
    match (game.is_bye(), game.projected_str()) {
        (true, _) => format!("{week}: bye"),
        (false, Some(projected)) => {
            format!("{week} {}: {outcome}, projected {projected}", game.opponent)
        }
        (false, None) => format!("{week} {}: {outcome}", game.opponent),
    }
}
