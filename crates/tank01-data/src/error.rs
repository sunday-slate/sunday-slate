#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LiveProviderError {
    #[error("transport error: {message}")]
    Transport { message: String },
    #[error("provider returned HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("provider JSON error: {message}")]
    Json { message: String },
    #[error("provider normalization error: {message}")]
    Normalization { message: String },
}

/// Errors from the stored salaries.
#[derive(Debug, thiserror::Error)]
pub enum Tank01DataError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
}
