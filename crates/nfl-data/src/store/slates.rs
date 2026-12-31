//! Durable slate metadata and atomic weekly membership snapshots.

use std::collections::HashMap;

use sqlx::{Executor, Sqlite, SqliteConnection, SqlitePool};
use time::{OffsetDateTime, UtcOffset};

use crate::slates::{Slate, SlateId, SlateProposal, spans_multiple_days};
use crate::store::Store;
use nfl_model::{Game, Season, SeasonWeek};

/// Every stored slate for a season, ordered by slate id.
pub(crate) async fn for_season(
    pool: &SqlitePool,
    season: Season,
) -> Result<Vec<Slate>, sqlx::Error> {
    let Some((first, last)) = season_bounds(season) else {
        return Ok(Vec::new());
    };
    sqlx::query_as::<_, Slate>(
        r#"SELECT id, season_week, name, kickoff, multiday
               FROM slates
               WHERE season_week BETWEEN ? AND ?
               ORDER BY id"#,
    )
    .bind(first)
    .bind(last)
    .fetch_all(pool)
    .await
}

/// Games per slate for a season; a slate with no membership counts zero.
pub(crate) async fn counts_for_season(
    pool: &SqlitePool,
    season: Season,
) -> Result<HashMap<SlateId, usize>, sqlx::Error> {
    let Some((first, last)) = season_bounds(season) else {
        return Ok(HashMap::new());
    };
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        r#"SELECT slates.id, COUNT(slate_games.game_id)
               FROM slates
               LEFT JOIN slate_games ON slate_games.slate_id = slates.id
               WHERE slates.season_week BETWEEN ? AND ?
               GROUP BY slates.id"#,
    )
    .bind(first)
    .bind(last)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, count)| (SlateId(id), count as usize))
        .collect())
}

/// The encoded week range a season spans, or `None` with no weeks.
pub(crate) fn season_bounds(season: Season) -> Option<(i64, i64)> {
    let mut weeks = SeasonWeek::for_season(season);
    let first = i64::from(weeks.next()?.encode());
    let last = i64::from(weeks.last()?.encode());
    Some((first, last))
}

/// Every stored slate for an NFL week, ordered by slate id.
#[cfg(test)]
pub(crate) async fn for_week(
    pool: &SqlitePool,
    week: SeasonWeek,
) -> Result<Vec<Slate>, sqlx::Error> {
    for_week_on(pool, week).await
}

async fn for_week_on<'e, E>(ex: E, week: SeasonWeek) -> Result<Vec<Slate>, sqlx::Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    sqlx::query_as::<_, Slate>(
        r#"SELECT id, season_week, name, kickoff, multiday
               FROM slates
               WHERE season_week = ?
               ORDER BY id"#,
    )
    .bind(week)
    .fetch_all(ex)
    .await
}

pub(crate) async fn by_id(pool: &SqlitePool, id: &SlateId) -> Result<Option<Slate>, sqlx::Error> {
    sqlx::query_as::<_, Slate>(
        r#"SELECT id, season_week, name, kickoff, multiday
               FROM slates
               WHERE id = ?"#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// True iff the week's slates have been fixed; membership rows exist for
/// tentative weeks too, so presence alone no longer means fixed.
pub(crate) async fn is_fixed(pool: &SqlitePool, week: SeasonWeek) -> Result<bool, sqlx::Error> {
    is_fixed_on(pool, week).await
}

async fn is_fixed_on<'e, E>(ex: E, week: SeasonWeek) -> Result<bool, sqlx::Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    let fixed: i64 = sqlx::query_scalar(
        r#"SELECT EXISTS (
               SELECT 1
                   FROM slates
                   WHERE season_week = ? AND fixed = 1)"#,
    )
    .bind(week)
    .fetch_one(ex)
    .await?;
    Ok(fixed != 0)
}

/// The slate's stored membership ids in lexical order.
pub(crate) async fn game_ids(pool: &SqlitePool, id: &SlateId) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        r#"SELECT game_id
               FROM slate_games
               WHERE slate_id = ?
               ORDER BY game_id"#,
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

/// Reconciles the week in one `BEGIN IMMEDIATE` transaction; a fixed week's stored snapshot wins.
pub(crate) async fn reconcile(
    store: &Store,
    week: SeasonWeek,
    proposals: &[SlateProposal],
    games: &[Game],
    fix: bool,
) -> Result<Vec<Slate>, sqlx::Error> {
    store
        .write_tx(async |conn| reconcile_tx(&mut *conn, week, proposals, games, fix).await)
        .await
}

async fn reconcile_tx(
    conn: &mut SqliteConnection,
    week: SeasonWeek,
    proposals: &[SlateProposal],
    games: &[Game],
    fix: bool,
) -> Result<Vec<Slate>, sqlx::Error> {
    if is_fixed_on(&mut *conn, week).await? {
        refresh_fixed_kickoffs(&mut *conn, week, games).await?;
    } else {
        for proposal in proposals {
            upsert_metadata(&mut *conn, week, proposal).await?;
        }
        clear_absent_kickoffs(&mut *conn, week, proposals).await?;
        clear_week_membership(&mut *conn, week).await?;
        for proposal in proposals {
            for game_id in &proposal.game_ids {
                sqlx::query("INSERT INTO slate_games (slate_id, game_id) VALUES (?, ?)")
                    .bind(proposal.id)
                    .bind(game_id)
                    .execute(&mut *conn)
                    .await?;
            }
        }
        if fix {
            sqlx::query("UPDATE slates SET fixed = 1 WHERE season_week = ?")
                .bind(week)
                .execute(&mut *conn)
                .await?;
        }
    }
    for_week_on(&mut *conn, week).await
}

/// Drops the week's tentative membership before it is rewritten, so games that
/// left a proposal leave the snapshot too.
async fn clear_week_membership(
    conn: &mut SqliteConnection,
    week: SeasonWeek,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"DELETE FROM slate_games
               WHERE slate_id IN (SELECT id FROM slates WHERE season_week = ?)"#,
    )
    .bind(week)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn upsert_metadata(
    conn: &mut SqliteConnection,
    week: SeasonWeek,
    proposal: &SlateProposal,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO slates (id, season_week, name, kickoff, multiday) VALUES (?, ?, ?, ?, ?)
               ON CONFLICT (season_week, name) DO UPDATE
                   SET kickoff = excluded.kickoff, multiday = excluded.multiday"#,
    )
    .bind(proposal.id)
    .bind(week)
    .bind(&proposal.name)
    .bind(proposal.kickoff)
    .bind(proposal.multiday)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Clears stored kickoffs for week rows absent from the current slate game proposal
async fn clear_absent_kickoffs(
    conn: &mut SqliteConnection,
    week: SeasonWeek,
    proposals: &[SlateProposal],
) -> Result<(), sqlx::Error> {
    let stored: Vec<String> =
        sqlx::query_scalar(r#"SELECT name FROM slates WHERE season_week = ?"#)
            .bind(week)
            .fetch_all(&mut *conn)
            .await?;
    for name in stored {
        if !proposals.iter().any(|proposal| proposal.name == name) {
            sqlx::query(
                "UPDATE slates SET kickoff = NULL, multiday = 0 WHERE season_week = ? AND name = ?",
            )
            .bind(week)
            .bind(&name)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// Refreshes each stored slate's earliest known kickoff and multiday from its
/// fixed members in the supplied schedule; `None`/false when none is known.
async fn refresh_fixed_kickoffs(
    conn: &mut SqliteConnection,
    week: SeasonWeek,
    games: &[Game],
) -> Result<(), sqlx::Error> {
    let schedule: HashMap<&str, OffsetDateTime> = games
        .iter()
        .filter_map(|game| {
            game.kickoff
                .map(|kickoff| (game.game_id.as_str(), kickoff.to_offset(UtcOffset::UTC)))
        })
        .collect();

    let ids: Vec<SlateId> = sqlx::query_scalar(r#"SELECT id FROM slates WHERE season_week = ?"#)
        .bind(week)
        .fetch_all(&mut *conn)
        .await?;
    for id in ids {
        let members: Vec<String> =
            sqlx::query_scalar(r#"SELECT game_id FROM slate_games WHERE slate_id = ?"#)
                .bind(id)
                .fetch_all(&mut *conn)
                .await?;
        let kickoffs: Vec<OffsetDateTime> = members
            .iter()
            .filter_map(|game_id| schedule.get(game_id.as_str()).copied())
            .collect();
        let kickoff = kickoffs.iter().copied().min();
        let multiday = spans_multiple_days(kickoffs);
        sqlx::query("UPDATE slates SET kickoff = ?, multiday = ? WHERE id = ?")
            .bind(kickoff)
            .bind(multiday)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;
    use time::macros::datetime;

    use super::{for_season, for_week, game_ids, is_fixed, reconcile};
    use crate::slates::{SlateId, SlateProposal};
    use crate::store::Store;
    use crate::test::test_support::temp_store;
    use nfl_model::{Season, SeasonWeek, Week};

    const KICKOFF: OffsetDateTime = datetime!(2025-10-05 17:00 UTC);

    fn week(week: u8) -> SeasonWeek {
        SeasonWeek {
            season: Season(2025),
            week: Week(week),
        }
    }

    fn proposal(
        id: i64,
        name: &str,
        kickoff: Option<OffsetDateTime>,
        game_ids: &[&str],
    ) -> SlateProposal {
        SlateProposal {
            id: SlateId(id),
            name: name.into(),
            kickoff,
            multiday: false,
            game_ids: game_ids.iter().map(ToString::to_string).collect(),
        }
    }

    #[tokio::test]
    async fn slates_with_equal_or_unknown_kickoffs_are_ordered_by_id() {
        let (store, _dir) = temp_store().await;
        let proposals = [
            proposal(20250052, "A", Some(KICKOFF), &[]),
            proposal(20250051, "B", None, &[]),
            proposal(20250050, "C", Some(KICKOFF), &[]),
        ];
        let reconciled = reconcile(&store, week(5), &proposals, &[], false)
            .await
            .expect("reconcile");

        let slates = for_season(store.reader(), Season(2025))
            .await
            .expect("for season");
        assert_eq!(reconciled, slates);
        let ids: Vec<i64> = slates.iter().map(|slate| slate.id.0).collect();
        assert_eq!(ids, [20250050, 20250051, 20250052]);
    }

    #[tokio::test]
    async fn failed_snapshot_rolls_back_metadata_and_memberships() {
        let (store, _dir) = temp_store().await;
        let week = week(5);
        let tentative = [proposal(20250051, "Week 5", Some(KICKOFF), &["a"])];
        let before = reconcile(&store, week, &tentative, &[], false)
            .await
            .expect("tentative snapshot");

        let duplicate_game = [proposal(20250051, "Week 5", None, &["b", "b"])];
        let error = reconcile(&store, week, &duplicate_game, &[], true)
            .await
            .expect_err("a game can join a slate only once");
        assert!(
            error
                .as_database_error()
                .is_some_and(|error| error.is_unique_violation()),
            "{error}"
        );

        assert_eq!(for_week(store.reader(), week).await.unwrap(), before);
        assert_eq!(
            game_ids(store.reader(), &SlateId(20250051)).await.unwrap(),
            ["a"]
        );
        assert!(!is_fixed(store.reader(), week).await.unwrap());
    }

    #[tokio::test]
    async fn concurrent_file_connections_cannot_replace_snapshot() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!("sqlite:{}", dir.path().join("slates.db").display());
        let store_a = Store::open(&url).await.expect("first store");
        let store_b = Store::open(&url).await.expect("second store");
        let week = week(5);
        let proposals_a = [proposal(20250051, "Week 5", None, &["a", "b"])];
        let proposals_b = [proposal(20250050, "Thanksgiving", None, &["c", "d"])];

        let (from_a, from_b) = tokio::join!(
            reconcile(&store_a, week, &proposals_a, &[], true),
            reconcile(&store_b, week, &proposals_b, &[], true),
        );
        let from_a = from_a.expect("first reconcile");
        let from_b = from_b.expect("second reconcile");

        assert_eq!(from_a, from_b, "both see the first snapshot");
        let [winner] = from_a.as_slice() else {
            panic!("one slate, not both: {from_a:?}");
        };
        let expected = if winner.id == proposals_a[0].id {
            ["a", "b"]
        } else {
            ["c", "d"]
        };
        assert_eq!(
            game_ids(store_a.reader(), &winner.id).await.unwrap(),
            expected
        );
        assert!(is_fixed(store_a.reader(), week).await.unwrap());
    }
}
