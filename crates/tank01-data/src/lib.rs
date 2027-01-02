//! FanDuel salaries and projected points from Tank01, and the store for the salaries.

mod client;
mod config;
mod error;
mod interval_poll;
mod projections;
mod salaries;
mod store;

pub use client::{Tank01Client, Tank01ClientError};
pub use config::Tank01Config;
pub use error::{LiveProviderError, Tank01DataError};
pub use interval_poll::IntervalPoller;
pub use salaries::ListedSalary;
pub use store::{StoredSalary, Tank01Data};
