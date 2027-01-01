//! Durable FanDuel→GSIS player links, slate metadata, and weekly membership
//! snapshots, owned by the nfl-data store.

pub(crate) mod player_link;
pub(crate) mod projections;
pub(crate) mod slates;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{SqliteConnection, SqlitePool};
use std::str::FromStr;
use std::time::Duration;

use crate::NflDataError;
pub(crate) use player_link::PlayerLink;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A read-only reader pool and a single-connection writer pool: writes only
/// happen inside `write_tx` on the writer, and the reader rejects writes at the
/// database level.
#[derive(Clone)]
pub(crate) struct Store {
    read: SqlitePool,
    write: SqlitePool,
}

impl Store {
    pub(crate) async fn open(database_url: &str) -> Result<Self, NflDataError> {
        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(Self::options(database_url)?)
            .await?;

        MIGRATOR.run(&write).await?;

        let read = SqlitePoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(Self::options(database_url)?.read_only(true))
            .await?;

        Ok(Self { read, write })
    }

    fn options(database_url: &str) -> Result<SqliteConnectOptions, NflDataError> {
        Ok(SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10)))
    }

    /// Read-only executor for the store's read functions. Writes are only
    /// possible through `write_tx` (via `player_link::save_links` and
    /// `slates::reconcile`).
    pub(crate) fn reader(&self) -> &SqlitePool {
        &self.read
    }

    /// Run a write inside a BEGIN IMMEDIATE transaction on the writer pool.
    /// Commits on Ok, rolls back on Err or drop. Generic over the caller's
    /// error type, like sunday-slate's `Db::write_tx`; store functions return
    /// low-level `sqlx::Error` and the caller converts.
    pub(crate) async fn write_tx<F, T, E>(&self, f: F) -> Result<T, E>
    where
        F: for<'c> AsyncFnOnce(&'c mut SqliteConnection) -> Result<T, E>,
        E: From<sqlx::Error>,
    {
        let mut tx = self
            .write
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(E::from)?;
        let value = f(&mut *tx).await?;
        tx.commit().await.map_err(E::from)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::test::test_support::temp_store;

    #[tokio::test]
    async fn write_tx_rolls_back_on_error() {
        let (store, _dir) = temp_store().await;
        let result: Result<(), NflDataError> = store
            .write_tx(async |conn| {
                sqlx::query(
                    "INSERT INTO player_links (fd_player_id, gsis_player_id) VALUES (1, '00-rb')",
                )
                .execute(conn)
                .await?;
                Err(NflDataError::Database(sqlx::Error::RowNotFound))
            })
            .await;
        assert!(result.is_err());
        assert!(
            player_link::links(store.reader()).await.unwrap().is_empty(),
            "rollback removed rows"
        );
    }

    #[tokio::test]
    async fn migration_preserves_existing_player_links() {
        const ADD_ROSTER_IDS: i64 = 20261230000000;

        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!("sqlite:{}", dir.path().join("store.db").display());
        let earlier_release = SqlitePool::connect_with(Store::options(&url).expect("options"))
            .await
            .expect("earlier release pool");
        MIGRATOR
            .run_to(ADD_ROSTER_IDS, &earlier_release)
            .await
            .expect("earlier migrations");
        sqlx::query(
            "INSERT INTO player_links
                 (fd_player_id, gsis_player_id, espn_player_id, sleeper_player_id,
                  rotowire_player_id)
             VALUES (1, '00-1', 'espn', 'sleeper', 'rotowire')",
        )
        .execute(&earlier_release)
        .await
        .expect("seed link");
        earlier_release.close().await;

        let store = Store::open(&url).await.expect("upgraded store");
        let id = nfl_model::NflPlayerId("00-1".into());
        assert_eq!(
            player_link::links(store.reader()).await.expect("links"),
            HashMap::from([(1, id.0.clone())])
        );
        assert_eq!(
            player_link::links_by_sleeper(store.reader()).await.unwrap(),
            HashMap::from([("sleeper".to_owned(), id.clone())])
        );
        let ids = player_link::page_ids(store.reader(), &id).await.unwrap();
        assert_eq!(ids.espn.as_deref(), Some("espn"));
        assert_eq!(ids.rotowire.as_deref(), Some("rotowire"));
    }

    #[tokio::test]
    async fn the_reader_pool_rejects_writes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("store.db");
        let store = Store::open(&format!("sqlite:{}", path.display()))
            .await
            .expect("file store");

        // The write path works and leaves the schema and WAL ready for
        // readers.
        player_link::save_links(
            &store,
            &[PlayerLink {
                fd_player_id: Some(1),
                gsis_player_id: "00-1".into(),
                espn_player_id: None,
            }],
        )
        .await
        .expect("save");

        let direct = sqlx::query(
            "INSERT INTO player_links (fd_player_id, gsis_player_id) VALUES (2, '00-2')",
        )
        .execute(store.reader())
        .await;
        let err = direct.expect_err("writes outside write_tx must fail");
        assert!(
            err.to_string().to_lowercase().contains("readonly"),
            "expected a read-only rejection, got: {err}"
        );
        assert_eq!(
            player_link::links(store.reader()).await.unwrap().len(),
            1,
            "the direct write did not land"
        );
    }
}
