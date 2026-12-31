use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RawBody {
    Json(serde_json::Value),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum LiveProviderError {
    #[error("transport error: {message}")]
    Transport { message: String },
    #[error("provider returned HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("provider JSON error: {message}")]
    Json { message: String },
    #[error("provider normalization error: {message}")]
    Normalization { message: String },
    #[error("provider identity conflict: {message}")]
    IdentityConflict { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProviderOutcome<T> {
    Value(T),
    Pregame { message: String },
    Error(LiveProviderError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderResponse<T> {
    pub requested_at: OffsetDateTime,
    pub received_at: OffsetDateTime,
    pub elapsed_ms: u64,
    pub http_status: Option<u16>,
    pub headers: BTreeMap<String, String>,
    pub raw_body: Option<RawBody>,
    pub outcome: ProviderOutcome<T>,
}
