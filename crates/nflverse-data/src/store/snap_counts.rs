use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::error::NflverseDataError;
use crate::ingest::snap_counts::SnapCount;
use crate::store::Store;
use crate::store::sync_state::{self, SyncedAsset};
use nfl_model::Season;

pub(crate) async fn replace(
    store: &Store,
    asset: &SyncedAsset<'_>,
    season: Season,
    counts: &[SnapCount],
) -> Result<u64, NflverseDataError> {
    store
        .write_tx(async |conn| {
            sqlx::query!("DELETE FROM snap_counts WHERE season = ?", season)
                .execute(&mut *conn)
                .await?;
            for count in counts {
                sqlx::query!(
                    "INSERT INTO snap_counts (season, game_id, pfr_id, offense_share)
                     VALUES (?, ?, ?, ?)",
                    season,
                    count.game_id,
                    count.pfr_id,
                    count.offense_share
                )
                .execute(&mut *conn)
                .await?;
            }
            sync_state::record(conn, asset).await?;
            Ok(counts.len() as u64)
        })
        .await
}

pub(crate) async fn for_player_season(
    pool: &SqlitePool,
    gsis_id: &str,
    season: Season,
) -> Result<HashMap<String, Option<f64>>, NflverseDataError> {
    let rows = sqlx::query!(
        r#"SELECT
               game_id,
               MAX(offense_share) FILTER (WHERE snap_counts.pfr_id = players.pfr_id)
                   AS "offense_share?: f64"
           FROM snap_counts
           JOIN players ON players.gsis_id = ? AND players.pfr_id IS NOT NULL
           WHERE season = ?
           GROUP BY game_id"#,
        gsis_id,
        season
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.game_id, row.offense_share))
        .collect())
}
