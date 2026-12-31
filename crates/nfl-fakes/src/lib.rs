//! Local stand-ins for the services the NFL data comes from. Only tests use them.

mod live_week;
mod nflverse;
mod tank01;

pub use live_week::LiveWeek;
pub use nflverse::FakeNflverse;
pub use tank01::{FakeTank01, PlayerLine, Projections};
