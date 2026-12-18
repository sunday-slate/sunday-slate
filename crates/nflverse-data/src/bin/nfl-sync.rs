use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use nflverse_data::{NflverseData, NflverseDataConfig};

#[derive(Parser)]
#[command(about = "Sync nflverse data into the local SQLite cache")]
struct Args {
    /// Folder that holds nflverse-cache.db [default: the server's storage_dir
    /// from ./config.toml, else ./storage]
    #[arg(long, env = "SUNDAY_SLATE_STORAGE_DIR")]
    storage_dir: Option<PathBuf>,

    /// Earliest season to fetch (default: current UTC year - 2)
    #[arg(long, env = "NFLVERSE_EARLIEST_SEASON")]
    earliest_season: Option<u16>,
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
    let storage_dir = match args.storage_dir {
        Some(dir) => dir,
        None => match configured_storage_dir(Path::new("config.toml")) {
            Ok(dir) => dir,
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    let mut config = NflverseDataConfig::in_storage_dir(&storage_dir);
    if let Some(season) = args.earliest_season {
        config.earliest_season = season;
    }

    run(config, &mut std::io::stdout(), &mut std::io::stderr()).await
}

/// The server's `storage_dir` from its config file, so both use the same cache.
fn configured_storage_dir(config_file: &Path) -> Result<PathBuf, String> {
    let text = match std::fs::read_to_string(config_file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("reading {}: {error}", config_file.display())),
    };
    let table: toml::Table = text
        .parse()
        .map_err(|_| format!("{} is not valid TOML", config_file.display()))?;
    Ok(table
        .get("storage_dir")
        .and_then(toml::Value::as_str)
        .unwrap_or("./storage")
        .into())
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
                earliest_season: 2025,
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
    fn storage_dir_follows_the_server_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        assert_eq!(
            configured_storage_dir(&file).unwrap(),
            Path::new("./storage")
        );
        std::fs::write(&file, "storage_dir = \"/srv/slate\"\n").unwrap();
        assert_eq!(
            configured_storage_dir(&file).unwrap(),
            Path::new("/srv/slate")
        );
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
