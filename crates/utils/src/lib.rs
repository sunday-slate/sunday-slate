//! Shared credentials and background-job utilities.

pub mod background;
mod secret;

pub use secret::{Secret, SecretError};
