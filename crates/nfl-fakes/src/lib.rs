//! Local stand-ins for the services the NFL data comes from. Only tests use them.

mod espn;
mod live_week;
mod nflverse;
mod sleeper;
mod tank01;

pub use espn::FakeEspn;
pub use live_week::LiveWeek;
pub use nflverse::{FakeNflverse, SnapCount};
pub use sleeper::FakeSleeper;
pub use tank01::{FakeTank01, Tank01Salary};

use nfl_model::{Player, SeasonWeek, TeamAbbr};

/// What a player has done in a live game.
pub struct PlayerLine<'a> {
    /// Must have an ESPN id and a team.
    pub player: &'a Player,
    pub rushing_yards: u32,
}

/// One week's pregame projections. Everything they do not name is zero.
pub struct Projections<'a> {
    pub season_week: SeasonWeek,
    /// Must have an ESPN id.
    pub player: &'a Player,
    pub rushing_yards: f64,
    /// Allows 10 points.
    pub defense: TeamAbbr,
    pub sacks: f64,
}
