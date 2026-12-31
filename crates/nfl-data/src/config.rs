use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct NflDataConfig {
    pub nflverse_database_url: String,
    pub fanduel_database_url: String,
    pub database_url: String,
    /// Application season carried by connected [`NflData`](crate::NflData) handles,
    /// and the only season the nflverse cache holds.
    pub season: nfl_model::Season,
    pub github_api_base: String,
    /// Background refresh cadence; `None` disables it.
    pub refresh_interval: Option<Duration>,
    /// Tank01 access for injuries and live scores; `None` disables both.
    pub tank01: Option<crate::Tank01Config>,
    /// Where player notes and stories come from, usually
    /// [`ESPN_API_BASE`](crate::ESPN_API_BASE); `None` disables them.
    pub espn_api_base: Option<String>,
    /// A fixed clock for live polling, for development and tests.
    pub now_override: Option<time::OffsetDateTime>,
}

impl NflDataConfig {
    /// The three databases in `storage_dir`, with scheduled sync, Tank01 and ESPN off.
    pub fn in_dir(storage_dir: &Path, season: nfl_model::Season) -> Self {
        let url = |file: &str| format!("sqlite://{}", storage_dir.join(file).display());
        Self {
            nflverse_database_url: url(nflverse_data::CACHE_FILE),
            fanduel_database_url: url("fanduel-data.db"),
            database_url: url("nfl-data.db"),
            season,
            github_api_base: nflverse_data::NflverseDataConfig::default().github_api_base,
            refresh_interval: None,
            tank01: None,
            espn_api_base: None,
            now_override: None,
        }
    }
}

impl From<NflDataConfig> for nflverse_data::NflverseDataConfig {
    fn from(config: NflDataConfig) -> Self {
        Self {
            database_url: config.nflverse_database_url,
            season: config.season,
            github_api_base: config.github_api_base,
        }
    }
}

impl Default for NflDataConfig {
    fn default() -> Self {
        Self::in_dir(Path::new("./storage"), nfl_model::Season::default())
    }
}

#[cfg(test)]
mod tests {
    use super::NflDataConfig;

    #[test]
    fn nflverse_conversion_preserves_nflverse_configuration() {
        let nflverse: nflverse_data::NflverseDataConfig = NflDataConfig {
            nflverse_database_url: "sqlite://cache.db".into(),
            fanduel_database_url: "sqlite://fanduel.db".into(),
            database_url: "sqlite://nfl-data.db".into(),
            season: nfl_model::Season(2025),
            github_api_base: "https://api.example.test".into(),
            refresh_interval: Some(std::time::Duration::from_secs(30)),
            tank01: None,
            espn_api_base: None,
            now_override: None,
        }
        .into();
        assert_eq!(nflverse.database_url, "sqlite://cache.db");
        assert_eq!(nflverse.season, nfl_model::Season(2025));
        assert_eq!(nflverse.github_api_base, "https://api.example.test");
    }
}
