use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use nflverse_data::{NflverseData, NflverseDataConfig, Season};
use time::format_description::well_known::Rfc3339;

#[derive(Parser)]
#[command(about = "Sync nflverse data into the local SQLite cache")]
struct Args {
    /// Folder that holds nflverse-cache.db [default: the server's storage_dir
    /// from ./config.toml, else ./storage]
    #[arg(long, env = "SUNDAY_SLATE_STORAGE_DIR")]
    storage_dir: Option<PathBuf>,

    /// The season to cache; every other season is deleted, except games with
    /// a kickoff override [default: the server's season from ./config.toml,
    /// else the one in progress or most recently finished]
    #[arg(long, env = "SUNDAY_SLATE_SEASON", value_parser = parse_season)]
    season: Option<SeasonArg>,
}

/// The settings nfl-sync shares with the server's config file.
#[derive(Debug, PartialEq)]
struct ServerConfig {
    storage_dir: PathBuf,
    season: Option<u16>,
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nflverse_data=info,nfl_sync=info".into()),
        )
        .init();

    if std::env::var_os("NFLVERSE_DATABASE_URL").is_some() {
        eprintln!(
            "error: NFLVERSE_DATABASE_URL was removed: use --storage-dir or \
             SUNDAY_SLATE_STORAGE_DIR (the folder that holds nflverse-cache.db)"
        );
        return ExitCode::FAILURE;
    }
    let args = Args::parse();
    let server = match server_config(Path::new("config.toml")) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let season = match args.season.and_then(|arg| arg.0).or(server.season) {
        Some(season) => Season(season),
        None => match season_on_server_clock(std::env::var("SUNDAY_SLATE_NOW").ok()) {
            Ok(season) => season,
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    let storage_dir = args.storage_dir.unwrap_or(server.storage_dir);
    let config = NflverseDataConfig {
        season,
        ..NflverseDataConfig::in_storage_dir(&storage_dir)
    };

    run(config, &mut std::io::stdout(), &mut std::io::stderr()).await
}

/// A `--season` year, or none for an empty value, which the server reads as unset.
#[derive(Clone, Debug, PartialEq)]
struct SeasonArg(Option<u16>);

fn parse_season(value: &str) -> Result<SeasonArg, std::num::ParseIntError> {
    Ok(SeasonArg(
        (!value.is_empty()).then(|| value.parse()).transpose()?,
    ))
}

/// The server's default season: on `SUNDAY_SLATE_NOW` when set, else today.
fn season_on_server_clock(now: Option<String>) -> Result<Season, String> {
    let now = match now.filter(|now| !now.is_empty()) {
        Some(now) => time::OffsetDateTime::parse(&now, &Rfc3339)
            .map_err(|error| format!("SUNDAY_SLATE_NOW: {error}"))?,
        None => time::OffsetDateTime::now_utc(),
    };
    Ok(Season::on(now.date()))
}

/// The server's `storage_dir` and `season` from its config file, so both use
/// the same cache and season.
fn server_config(config_file: &Path) -> Result<ServerConfig, String> {
    let text = match std::fs::read_to_string(config_file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("reading {}: {error}", config_file.display())),
    };
    let table: toml::Table = text
        .parse()
        .map_err(|_| format!("{} is not valid TOML", config_file.display()))?;
    Ok(ServerConfig {
        storage_dir: table
            .get("storage_dir")
            .and_then(toml::Value::as_str)
            .unwrap_or("./storage")
            .into(),
        season: table
            .get("season")
            .map(|season| {
                season
                    .as_integer()
                    .and_then(|season| u16::try_from(season).ok())
                    .ok_or_else(|| format!("season in {} is not a year", config_file.display()))
            })
            .transpose()?,
    })
}

async fn run(
    config: NflverseDataConfig,
    stdout: &mut impl std::io::Write,
    stderr: &mut impl std::io::Write,
) -> ExitCode {
    let nfl = match NflverseData::connect(config).await {
        Ok(nfl) => nfl,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return ExitCode::FAILURE;
        }
    };
    match nfl.sync().await {
        Ok(report) => {
            if write!(stdout, "{report}").is_err() {
                return ExitCode::FAILURE;
            }
            if report.all_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    async fn mocked_run(fail_players: bool) -> (ExitCode, String, String) {
        let server = MockServer::start().await;
        for tag in [
            "schedules",
            "players",
            "weekly_rosters",
            "stats_player",
            "pbp",
        ] {
            let mut assets = Vec::new();
            let fixture = match tag {
                "schedules" => Some((
                    "games.csv",
                    include_bytes!("../../tests/fixtures/games.csv").as_slice(),
                )),
                "players" if !fail_players => Some((
                    "players.csv",
                    include_bytes!("../../tests/fixtures/players.csv").as_slice(),
                )),
                "weekly_rosters" => Some((
                    "roster_weekly_2025.csv",
                    include_bytes!("../../tests/fixtures/roster_weekly_2025.csv").as_slice(),
                )),
                "stats_player" => Some((
                    "stats_player_week_2025.csv",
                    include_bytes!("../../tests/fixtures/stats_player_week_2025.csv").as_slice(),
                )),
                "pbp" => Some((
                    "play_by_play_2025.csv",
                    include_bytes!("../../tests/fixtures/play_by_play_2025.csv").as_slice(),
                )),
                _ => None,
            };
            if let Some((name, bytes)) = fixture {
                Mock::given(method("GET"))
                    .and(path(format!("/{name}")))
                    .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                    .expect(1)
                    .mount(&server)
                    .await;
                assets.push(serde_json::json!({"name": name,
                    "updated_at": "2026-01-01T00:00:00Z",
                    "browser_download_url": format!("{}/{name}", server.uri())}));
            }
            let response = if tag == "players" && fail_players {
                ResponseTemplate::new(503)
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"assets": assets}))
            };
            Mock::given(method("GET"))
                .and(path(format!(
                    "/repos/nflverse/nflverse-data/releases/tags/{tag}"
                )))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let exit = run(
            NflverseDataConfig {
                database_url: "sqlite::memory:".into(),
                github_api_base: server.uri(),
                season: Season(2025),
            },
            &mut stdout,
            &mut stderr,
        )
        .await;
        (
            exit,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    #[tokio::test]
    async fn success_prints_dataset_report_and_exits_successfully() {
        let (exit, stdout, stderr) = mocked_run(false).await;
        assert_eq!(exit, ExitCode::SUCCESS);
        assert!(stdout.contains("schedules"));
        assert!(stdout.contains("players"));
        assert!(!stdout.contains("FAILED"));
        assert!(stderr.is_empty());
    }

    #[tokio::test]
    async fn partial_failure_prints_report_and_exits_with_failure() {
        let (exit, stdout, stderr) = mocked_run(true).await;
        assert_eq!(exit, ExitCode::FAILURE);
        assert!(stdout.contains("schedules"));
        assert!(stdout.contains("FAILED"));
        assert!(stderr.is_empty());
    }

    #[test]
    fn storage_dir_and_season_follow_the_server_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        assert_eq!(
            server_config(&file).unwrap(),
            ServerConfig {
                storage_dir: "./storage".into(),
                season: None,
            }
        );
        std::fs::write(&file, "storage_dir = \"/srv/slate\"\nseason = 2025\n").unwrap();
        assert_eq!(
            server_config(&file).unwrap(),
            ServerConfig {
                storage_dir: "/srv/slate".into(),
                season: Some(2025),
            }
        );
        std::fs::write(&file, "season = \"2025\"\n").unwrap();
        assert!(server_config(&file).is_err());
    }

    #[test]
    fn an_empty_season_variable_is_unset() {
        let args = Args::try_parse_from(["nfl-sync", "--season", ""]).unwrap();
        assert_eq!(args.season, Some(SeasonArg(None)));
        assert!(Args::try_parse_from(["nfl-sync", "--season", "x"]).is_err());
    }

    #[test]
    fn default_season_follows_the_server_clock_override() {
        assert_eq!(
            season_on_server_clock(Some("2026-05-31T12:00:00Z".into())),
            Ok(Season(2025))
        );
        assert!(season_on_server_clock(Some("yesterday".into())).is_err());
    }

    #[tokio::test]
    async fn setup_error_prints_error_and_exits_with_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let exit = run(
            NflverseDataConfig {
                database_url: format!("sqlite://{}/missing/cache.db", dir.path().display()),
                ..Default::default()
            },
            &mut stdout,
            &mut stderr,
        )
        .await;
        assert_eq!(exit, ExitCode::FAILURE);
        assert!(stdout.is_empty());
        assert!(String::from_utf8(stderr).unwrap().starts_with("error:"));
    }
}
