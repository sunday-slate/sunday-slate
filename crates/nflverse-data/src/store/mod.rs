pub(crate) mod games;
pub(crate) mod player_stats;
pub(crate) mod players;
pub(crate) mod sync_state;
pub(crate) mod team_stats;
pub(crate) mod weekly_rosters;

use std::{str::FromStr, time::Duration};

use sqlx::{
    migrate::Migrator,
    sqlite::{
        SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
        SqliteSynchronous,
    },
};

use crate::error::NflDataError;
use crate::model::{Dataset, Season};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub(crate) struct Store {
    read: SqlitePool,
    write: SqlitePool,
}

impl Store {
    pub(crate) async fn open(database_url: &str) -> Result<Self, NflDataError> {
        if database_url == "sqlite::memory:" {
            return Self::in_memory().await;
        }

        let base = SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .optimize_on_close(true, None);

        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(base.clone())
            .await?;

        MIGRATOR.run(&write).await?;

        let read = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(base.read_only(true))
            .await?;

        Ok(Self { read, write })
    }

    pub(crate) async fn in_memory() -> Result<Self, NflDataError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self {
            read: pool.clone(),
            write: pool,
        })
    }

    /// Rebuilds the file, then truncates the WAL, which VACUUM fills with a
    /// copy of the whole database.
    pub(crate) async fn compact(&self) -> Result<(), NflDataError> {
        sqlx::query("VACUUM").execute(&self.write).await?;
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&self.write)
            .await?;
        Ok(())
    }

    pub(crate) fn reader(&self) -> &SqlitePool {
        &self.read
    }

    /// Run a write inside a BEGIN IMMEDIATE transaction. Commits on Ok, rolls back on Err.
    pub(crate) async fn write_tx<T>(
        &self,
        f: impl AsyncFnOnce(&mut SqliteConnection) -> Result<T, NflDataError>,
    ) -> Result<T, NflDataError> {
        let mut conn = self.write.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE").execute(&mut *conn).await?;

        match f(&mut *conn).await {
            Ok(v) => {
                sqlx::query("COMMIT").execute(&mut *conn).await?;
                Ok(v)
            }
            Err(e) => {
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                Err(e)
            }
        }
    }
}

/// Deletes every other season's rows, keeping games with a kickoff override,
/// and forgets their assets so a later sync downloads them again. Returns the
/// number of rows deleted.
pub(crate) async fn prune_other_seasons(
    conn: &mut SqliteConnection,
    season: Season,
) -> Result<u64, NflDataError> {
    let games = sqlx::query("DELETE FROM games WHERE season != ? AND NOT kickoff_override")
        .bind(season)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    // games.csv holds every season, so it must be read again for a new one.
    // Kickoff overrides alone, which a migration seeds, are no import.
    sqlx::query(
        "DELETE FROM sync_state WHERE release_tag = ?
           AND NOT EXISTS (SELECT 1 FROM games WHERE season = ? AND NOT kickoff_override)",
    )
    .bind(Dataset::Schedules.release_tag())
    .bind(season)
    .execute(&mut *conn)
    .await?;
    let mut pruned = games;
    for delete in [
        "DELETE FROM player_week_stats WHERE season != ?",
        "DELETE FROM team_week_stats WHERE season != ?",
        "DELETE FROM weekly_roster_entries WHERE season != ?",
    ] {
        pruned += sqlx::query(delete)
            .bind(season)
            .execute(&mut *conn)
            .await?
            .rows_affected();
    }
    for dataset in [
        Dataset::WeeklyRosters,
        Dataset::PlayerWeekStats,
        Dataset::Pbp,
    ] {
        sqlx::query("DELETE FROM sync_state WHERE release_tag = ? AND asset_name NOT GLOB ?")
            .bind(dataset.release_tag())
            .bind(format!("*_{season}.csv*"))
            .execute(&mut *conn)
            .await?;
    }
    Ok(pruned)
}
