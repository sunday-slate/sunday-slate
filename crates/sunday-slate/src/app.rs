use anyhow::Context;
use axum::Router;
use std::sync::Arc;
use std::time::Duration;
use tower_sessions::ExpiredDeletion;

use crate::mail::Mailer;
use crate::sessions;
use crate::state::Shutdown;
use crate::{AppState, Config, Db};
pub struct App {
    pub router: Router,
    state: AppState,
}

impl App {
    pub async fn build(config: Config) -> anyhow::Result<Self> {
        let mailer = Mailer::from_config(&config)?;
        Self::build_with_mailer(config, mailer).await
    }

    pub async fn build_with_mailer(config: Config, mailer: Mailer) -> anyhow::Result<Self> {
        create_private_dir(&config.storage_dir).with_context(|| {
            format!(
                "creating the storage directory {}",
                config.storage_dir.display()
            )
        })?;
        tracing::info!(
            storage_dir = %config.storage_dir.display(),
            season = config.season,
            "starting"
        );
        let media_dir = config.media_dir();
        std::fs::create_dir_all(&media_dir)
            .with_context(|| format!("creating the media directory {}", media_dir.display()))?;
        let db = Db::open(&config.database_url())
            .await
            .context("opening the application database")?;
        let (session_layer, sessions) = sessions::layer(&config)
            .await
            .context("opening the session store")?;

        let nfl = Arc::new(
            nfl_data::NflData::connect(nfl_data::NflDataConfig {
                nflverse_database_url: config.nflverse_database_url(),
                fanduel_database_url: config.fanduel_database_url(),
                database_url: config.nfl_data_database_url(),
                season: nfl_model::Season(config.season),
                refresh_interval: config.nflverse_sync_interval(),
                tank01: config
                    .tank01_api_key
                    .clone()
                    .map(nfl_data::Tank01Config::new),
                espn_api_base: Some(nfl_data::ESPN_API_BASE.into()),
                live_dev_feed_tick: config
                    .live_dev_feed
                    .then(|| Duration::from_millis(config.live_dev_feed_tick_ms.max(1))),
                now_override: config.now_override,
                ..Default::default()
            })
            .await
            .context("connecting the NFL data store")?,
        );
        let avatar_runner = Arc::new(crate::avatars::AvatarFetchRunner::new());

        let state = AppState {
            db,
            sessions,
            config: Arc::new(config),
            mailer,
            nfl,
            avatar_runner,
            shutdown: Shutdown::default(),
        };

        Ok(Self {
            state: state.clone(),
            router: crate::router::build(state, session_layer),
        })
    }

    pub async fn serve(self, bind_addr: &str) -> anyhow::Result<()> {
        let App { router, state } = self;
        let listener = tokio::net::TcpListener::bind(bind_addr).await?;
        tracing::info!("listening on http://{bind_addr}");

        let deletion_task = tokio::task::spawn({
            let state = state.clone();
            async move {
                let _exit = TaskExitGuard {
                    task: "session_sweeper",
                };
                match state
                    .sessions
                    .continuously_delete_expired(Duration::from_secs(3600))
                    .await
                {
                    Ok(()) if state.shutdown.is_triggered() => {
                        tracing::info!("session sweeper stopped during shutdown")
                    }
                    Ok(()) => tracing::warn!("session sweeper returned unexpectedly"),
                    Err(error) => {
                        tracing::error!(error = ?error, "session sweeper exited with error")
                    }
                }
            }
        });
        state.nfl.start_background_tasks();
        let serve_result = axum::serve(listener, router)
            .with_graceful_shutdown(wait_for_shutdown_signal(
                deletion_task.abort_handle(),
                state.shutdown.clone(),
                state.nfl.clone(),
            ))
            .await;

        if serve_result.is_err() {
            state.shutdown.trigger();
            deletion_task.abort();
            state.nfl.stop_background_tasks();
        }

        match deletion_task.await {
            // Outcomes were logged by the supervisor when the task ended.
            Ok(()) => {}
            Err(e) if e.is_cancelled() => tracing::info!("session sweeper aborted on shutdown"),
            Err(e) => return Err(e.into()),
        }
        serve_result?;
        tracing::info!("shutdown complete");
        Ok(())
    }
}

/// Creates `dir` readable only by its owner when it is missing; an existing
/// directory keeps the permissions its owner chose.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Logs a panic escaping a supervised task while it unwinds.
struct TaskExitGuard {
    task: &'static str,
}

impl Drop for TaskExitGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            tracing::error!(task = self.task, "background task panicked");
        }
    }
}

async fn wait_for_shutdown_signal(
    abort_handle: tokio::task::AbortHandle,
    shutdown: Shutdown,
    nfl: Arc<nfl_data::NflData>,
) {
    let ctrl_c = async {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {}
            Err(e) => {
                tracing::warn!(error = ?e, "failed to install Ctrl+C handler; use SIGTERM instead");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received, draining");
    shutdown.trigger();
    abort_handle.abort();
    nfl.stop_background_tasks();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::Router;
    use axum_test::TestServer;

    use super::App;
    use crate::mail::Mailer;
    use crate::tests::TestApp;

    #[tokio::test]
    async fn build_creates_private_storage_and_preserves_refresh_cadence() {
        let fixture = TestApp::new().await;
        let dir = tempfile::tempdir().unwrap();
        let mut config = (*fixture.state.config).clone();
        config.storage_dir = dir.path().join("storage");
        config.nflverse_sync_interval_secs = 3600;

        let app = App::build_with_mailer(
            config,
            Mailer::capture("Sunday Slate <no-reply@example.com>"),
        )
        .await
        .unwrap();
        let storage = dir.path().join("storage");
        for file in [
            "sunday-slate.db",
            "sunday-slate-sessions.db",
            "nflverse-cache.db",
            "fanduel-data.db",
            "nfl-data.db",
        ] {
            assert!(storage.join(file).is_file(), "{file}");
        }
        assert!(storage.join("media").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&storage).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let router = Router::new().nest(
            "/nfl-data-admin",
            nfl_data::admin_router::<()>(
                Arc::clone(&app.state.nfl),
                nfl_data::AdminConfig {
                    season: nfl_data::Season(app.state.config.season),
                    now_override: app.state.config.now_override,
                },
            ),
        );
        let server = TestServer::builder().build(router);
        let response = server.get("/nfl-data-admin/nflverse").await;
        response.assert_status_ok();
        assert!(response.text().contains("Automatic refresh every hour."));
    }
}
