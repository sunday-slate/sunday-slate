use time::OffsetDateTime;

#[derive(Debug, Clone)]
pub struct NflDataConfig {
    pub database_url: String,
    /// Per-season datasets fetch seasons >= this. Lower bound only, so the
    /// exact NFL season boundary doesn't matter.
    pub earliest_season: u16,
    /// Overridable so tests can point at a mock server.
    pub github_api_base: String,
}

/// The cache's file name inside the server's storage directory.
pub const CACHE_FILE: &str = "nflverse-cache.db";

impl NflDataConfig {
    /// The cache inside `storage_dir`, with every other setting at its default.
    pub fn in_storage_dir(storage_dir: &std::path::Path) -> Self {
        Self {
            database_url: format!("sqlite://{}", storage_dir.join(CACHE_FILE).display()),
            ..Self::default()
        }
    }
}

impl Default for NflDataConfig {
    fn default() -> Self {
        Self {
            database_url: format!("sqlite://storage/{CACHE_FILE}"),
            earliest_season: (OffsetDateTime::now_utc().year() - 2) as u16,
            github_api_base: "https://api.github.com".into(),
        }
    }
}
