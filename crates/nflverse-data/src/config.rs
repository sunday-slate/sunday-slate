use nfl_model::Season;

#[derive(Debug, Clone)]
pub struct NflverseDataConfig {
    pub database_url: String,
    /// The only season the cache holds; a sync deletes every other one.
    pub season: Season,
    /// Overridable so tests can point at a mock server.
    pub github_api_base: String,
}

/// The cache's file name inside the server's storage directory.
pub const CACHE_FILE: &str = "nflverse-cache.db";

impl Default for NflverseDataConfig {
    fn default() -> Self {
        Self {
            database_url: format!("sqlite://storage/{CACHE_FILE}"),
            season: Season::default(),
            github_api_base: "https://api.github.com".into(),
        }
    }
}
