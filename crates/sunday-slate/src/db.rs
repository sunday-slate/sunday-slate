use std::{str::FromStr, time::Duration};

use sqlx::{
    Connection,
    migrate::Migrator,
    sqlite::{
        SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
        SqliteSynchronous,
    },
};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct Db {
    read: SqlitePool,
    write: SqlitePool,
}

impl Db {
    pub async fn open(path: &str) -> anyhow::Result<Self> {
        let base = SqliteConnectOptions::from_str(path)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .optimize_on_close(true, None)
            .pragma("cache_size", "-20000")
            .pragma("temp_store", "memory")
            .pragma("mmap_size", "134217728")
            .pragma("journal_size_limit", "67108864");

        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            // SQLite can roll back by itself; sqlx would still count the transaction as open.
            .after_release(|conn, _| {
                Box::pin(async move {
                    conn.ping().await?;
                    Ok(!conn.is_in_transaction())
                })
            })
            .connect_with(base.clone())
            .await?;

        MIGRATOR.run(&write).await?;

        let read = SqlitePoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(base.read_only(true))
            .await?;

        Ok(Self { read, write })
    }

    /// Returns the read pool.
    pub fn reader(&self) -> &SqlitePool {
        &self.read
    }

    /// Run a write inside a BEGIN IMMEDIATE transaction. Commits on Ok, rolls back on Err.
    pub async fn write_tx<F, T, E>(&self, f: F) -> Result<T, E>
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
    use super::*;
    use crate::leagues::store as leagues;

    #[tokio::test]
    async fn dropping_a_write_rolls_it_back_and_frees_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        let db = Db::open(&format!("sqlite:{}", path.display()))
            .await
            .unwrap();

        let (inserted, wait_for_insert) = tokio::sync::oneshot::channel();
        let abandoned = db.write_tx(async |conn| -> Result<(), sqlx::Error> {
            leagues::create(&mut *conn, "Abandoned").await?;
            inserted.send(()).unwrap();
            std::future::pending().await
        });
        tokio::select! {
            result = abandoned => panic!("the write ended early: {result:?}"),
            signal = wait_for_insert => signal.unwrap(),
        }

        db.write_tx(async |conn| leagues::create(&mut *conn, "Saved").await)
            .await
            .expect("the next write succeeds");
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM leagues")
            .fetch_all(db.reader())
            .await
            .unwrap();
        assert_eq!(names, ["Saved"]);
    }

    #[tokio::test]
    async fn writes_continue_after_sqlite_rolls_back_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        let db = Db::open(&format!("sqlite:{}", path.display()))
            .await
            .unwrap();

        db.write_tx(async |conn| {
            sqlx::query("INSERT OR ROLLBACK INTO leagues (id, name) VALUES (1, 'A'), (1, 'B')")
                .execute(conn)
                .await
        })
        .await
        .expect_err("the duplicate id is rejected");

        db.write_tx(async |conn| leagues::create(&mut *conn, "Saved").await)
            .await
            .expect("the next write succeeds");
    }
}
