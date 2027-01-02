use std::str::FromStr;

use nfl_model::{DfsPosition, EspnPlayerId, SeasonWeek, TeamAbbr};
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use time::OffsetDateTime;

use crate::ListedSalary;
use crate::error::Tank01DataError;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub struct StoredSalary {
    /// With the first salary.
    pub listed: ListedSalary,
    pub latest_salary: u32,
    pub added_at: OffsetDateTime,
}

/// Tank01's FanDuel salaries in SQLite, one list per week.
///
/// Clones share the same database connection pool.
#[derive(Clone)]
pub struct Tank01Data {
    pool: SqlitePool,
}

impl Tank01Data {
    /// Connect, creating the database and applying this crate's migrations if needed.
    pub async fn connect(database_url: &str) -> Result<Self, Tank01DataError> {
        let options = SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// Add the week's new players and defenses. The others keep their first salary, and only
    /// their team and latest salary change.
    pub async fn save_salaries(
        &self,
        season_week: SeasonWeek,
        list: &[ListedSalary],
        now: OffsetDateTime,
    ) -> Result<(), Tank01DataError> {
        let mut transaction = self.pool.begin().await?;
        for row in list {
            sqlx::query!(
                "INSERT INTO salaries
                     (season_week, espn_player_id, name, team, position, first_salary,
                      latest_salary, added_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)
                 ON CONFLICT (season_week, espn_player_id) WHERE position <> 'DST' DO UPDATE
                 SET team = excluded.team,
                     latest_salary = excluded.latest_salary,
                     last_seen_at = excluded.last_seen_at
                 ON CONFLICT (season_week, team) WHERE position = 'DST' DO UPDATE
                 SET latest_salary = excluded.latest_salary,
                     last_seen_at = excluded.last_seen_at",
                season_week,
                row.espn_id.as_ref().map(|id| id.0.as_str()),
                row.name,
                row.team.as_str(),
                row.position,
                row.salary,
                now,
            )
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    /// The week's list.
    pub async fn salaries_for(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<StoredSalary>, Tank01DataError> {
        let rows = sqlx::query!(
            r#"SELECT espn_player_id, name, team AS "team: TeamAbbr",
                      position AS "position: DfsPosition", first_salary AS "first_salary: u32",
                      latest_salary AS "latest_salary: u32", added_at AS "added_at: OffsetDateTime"
               FROM salaries
               WHERE season_week = ?
               ORDER BY team, position, espn_player_id"#,
            season_week,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| StoredSalary {
                listed: ListedSalary {
                    espn_id: row.espn_player_id.map(EspnPlayerId),
                    name: row.name,
                    team: row.team,
                    position: row.position,
                    salary: row.first_salary,
                },
                latest_salary: row.latest_salary,
                added_at: row.added_at,
            })
            .collect())
    }

    /// The weeks that have a list.
    pub async fn weeks(&self) -> Result<Vec<SeasonWeek>, Tank01DataError> {
        Ok(sqlx::query_scalar!(
            r#"SELECT DISTINCT season_week AS "season_week: SeasonWeek"
               FROM salaries ORDER BY season_week"#
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// When the week's list was last loaded.
    pub async fn last_loaded_at(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Option<OffsetDateTime>, Tank01DataError> {
        Ok(sqlx::query_scalar!(
            r#"SELECT MAX(last_seen_at) AS "at: OffsetDateTime"
               FROM salaries WHERE season_week = ?"#,
            season_week,
        )
        .fetch_one(&self.pool)
        .await?)
    }
}
