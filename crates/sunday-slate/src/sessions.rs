use std::{str::FromStr, time::Duration};

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use tower_sessions::{
    Expiry, SessionManagerLayer,
    cookie::{SameSite, time::Duration as CookieDuration},
};
use tower_sessions_sqlx_store::SqliteStore;

use crate::Config;

pub type Layer = SessionManagerLayer<SqliteStore>;

pub async fn layer(config: &Config) -> anyhow::Result<(Layer, SqliteStore)> {
    let (mut layer, store) = build_layer(&config.session_database_url()).await?;
    if config.base_url.starts_with("http://") {
        layer = layer.with_secure(false);
    }
    Ok((layer, store))
}

/// Build a session layer backed by an in-memory SQLite database, for tests.
/// The pool below uses a single connection, so the in-memory database lives
/// exactly as long as the returned `SqliteStore` (i.e. the whole test).
pub async fn layer_in_memory() -> anyhow::Result<(Layer, SqliteStore)> {
    let (layer, store) = build_layer("sqlite::memory:").await?;
    Ok((layer.with_secure(false), store))
}

async fn build_layer(database_url: &str) -> anyhow::Result<(Layer, SqliteStore)> {
    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(30))
        .connect_with(options)
        .await?;

    let store = SqliteStore::new(pool);
    store.migrate().await?;

    let session_layer = SessionManagerLayer::new(store.clone())
        .with_secure(true)
        .with_http_only(true)
        .with_same_site(SameSite::Lax)
        .with_expiry(Expiry::OnInactivity(CookieDuration::days(14)));

    Ok((session_layer, store))
}

#[cfg(test)]
mod tests {
    use axum_test::TestServer;

    use crate::tests::TestApp;
    use crate::tests::factories::{self, UserOptions};

    #[tokio::test]
    async fn session_cookie_is_secure_unless_base_url_is_http() {
        let mut app = TestApp::new().await;
        let user = factories::user(&app.pool, UserOptions::default()).await;
        let mut config = (*app.state.config).clone();

        for (base_url, secure) in [
            ("https://slate.example.com", true),
            ("HTTPS://slate.example.com", true),
            ("http://192.168.1.20:3000", false),
        ] {
            config.base_url = base_url.to_owned();
            let (layer, _) = super::layer(&config).await.unwrap();
            app.server = TestServer::new(crate::router::build(app.state(), layer));

            let cookie = app.login(&user).await;
            assert_eq!(cookie.contains("; Secure"), secure, "{base_url}: {cookie}");
        }
    }
}
