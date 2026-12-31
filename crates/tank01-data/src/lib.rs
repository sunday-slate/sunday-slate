//! Tank01 live data polling and capture.

mod capture;
mod client;
mod config;
mod injuries;
mod interval_poll;
mod normalize;
mod player;
mod poll;
mod projections;
mod response;

pub use capture::{CaptureError, CaptureReport, CaptureWriter};
pub use client::{Tank01Client, Tank01ClientError};
pub use config::Tank01Config;
pub use interval_poll::{InjuryPoller, IntervalPoller, ProjectionPoller};
pub use player::{ImpliedTotals, PlayerStatus};
pub use poll::{CompletionReason, PollEvent, PollRequest, PollerError, SlatePoller};
pub use response::{LiveProviderError, ProviderOutcome, ProviderResponse, RawBody};
