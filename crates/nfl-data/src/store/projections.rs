//! Stored pregame projections, frozen at each game's kickoff.

use std::collections::{HashMap, HashSet};

use nfl_model::{SeasonWeek, TeamAbbr};
use sqlx::Sqlite;
use time::OffsetDateTime;

use crate::NflDataError;
use crate::store::Store;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ProjectionSubject {
    Player { espn_id: String },
    Defense(TeamAbbr),
}

impl ProjectionSubject {
    fn columns(&self) -> (&'static str, &str) {
        match self {
            Self::Player { espn_id } => ("player", espn_id),
            Self::Defense(team) => ("defense", team.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProjectionUpdate {
    pub subject: ProjectionSubject,
    pub points: f64,
    /// Only for defenses.
    pub points_allowed: Option<f64>,
    /// The subject's game has kicked off: keep any stored value.
    pub frozen: bool,
}

#[derive(Debug)]
pub(crate) struct StoredProjection {
    pub points: f64,
    pub points_allowed: Option<f64>,
}

/// Upsert one week's projections and return how many rows changed. A frozen
/// update only fills a missing row.
pub(crate) async fn save(
    store: &Store,
    season_week: SeasonWeek,
    updates: &[ProjectionUpdate],
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let week = season_week.encode();
    store
        .write_tx(async |conn| {
            let mut changed = 0;
            for update in updates {
                let (kind, subject_id) = update.subject.columns();
                let refresh = !update.frozen;
                let result = sqlx::query!(
                    r#"INSERT INTO projections (season_week, kind, subject_id, points, points_allowed, updated_at)
                       VALUES (?, ?, ?, ?, ?, ?)
                       ON CONFLICT (season_week, kind, subject_id) DO UPDATE
                       SET points = excluded.points, points_allowed = excluded.points_allowed,
                           updated_at = excluded.updated_at
                       WHERE ? AND (points != excluded.points
                                    OR points_allowed IS NOT excluded.points_allowed)"#,
                    week,
                    kind,
                    subject_id,
                    update.points,
                    update.points_allowed,
                    now,
                    refresh,
                )
                .execute(&mut *conn)
                .await?;
                changed += result.rows_affected();
            }
            Ok(changed)
        })
        .await
}

/// Every week with at least one stored projection, in any season.
pub(crate) async fn weeks<'e, E>(ex: E) -> Result<HashSet<SeasonWeek>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Sqlite>,
{
    let rows = sqlx::query_scalar!(
        r#"SELECT DISTINCT season_week AS "season_week: u32" FROM projections"#
    )
    .fetch_all(ex)
    .await?;
    Ok(rows.into_iter().filter_map(SeasonWeek::decode).collect())
}

/// Every stored projection for one season, by week and subject.
pub(crate) async fn for_season<'e, E>(
    ex: E,
    season: nfl_model::Season,
) -> Result<HashMap<(SeasonWeek, ProjectionSubject), StoredProjection>, NflDataError>
where
    E: sqlx::Executor<'e, Database = Sqlite>,
{
    let Some((first, last)) = crate::store::slates::season_bounds(season) else {
        return Ok(HashMap::new());
    };
    let rows = sqlx::query!(
        r#"SELECT season_week AS "season_week: u32",
                  kind AS "kind: String",
                  subject_id AS "subject_id: String",
                  points AS "points: f64",
                  points_allowed AS "points_allowed: f64"
           FROM projections
           WHERE season_week BETWEEN ? AND ?"#,
        first,
        last,
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let week = SeasonWeek::decode(row.season_week)?;
            let subject = match row.kind.as_str() {
                "player" => ProjectionSubject::Player {
                    espn_id: row.subject_id,
                },
                _ => ProjectionSubject::Defense(row.subject_id.parse().ok()?),
            };
            let projection = StoredProjection {
                points: row.points,
                points_allowed: row.points_allowed,
            };
            Some(((week, subject), projection))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use nfl_model::{Season, Week};
    use time::macros::datetime;

    use super::*;
    use crate::test::test_support::temp_store;

    #[tokio::test]
    async fn frozen_updates_fill_missing_rows_but_keep_stored_ones() {
        let (store, _dir) = temp_store().await;
        let week = SeasonWeek::new(Season(2026), Week(15)).unwrap();
        let player = ProjectionSubject::Player {
            espn_id: "4362628".into(),
        };
        let defense = ProjectionSubject::Defense(TeamAbbr::WAS);
        let update = |subject: &ProjectionSubject, points, frozen| ProjectionUpdate {
            subject: subject.clone(),
            points,
            points_allowed: None,
            frozen,
        };
        let now = datetime!(2026-12-13 12:00 UTC);

        assert_eq!(
            save(&store, week, &[update(&player, 18.4, false)], now)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            save(&store, week, &[update(&player, 18.4, false)], now)
                .await
                .unwrap(),
            0,
            "an unchanged projection changes nothing"
        );
        save(
            &store,
            week,
            &[update(&player, 18.0, false), update(&defense, 7.1, true)],
            now,
        )
        .await
        .unwrap();
        save(
            &store,
            week,
            &[update(&player, 2.0, true), update(&defense, 9.9, true)],
            now,
        )
        .await
        .unwrap();

        let stored = for_season(store.reader(), Season(2026)).await.unwrap();
        assert_eq!(
            stored.get(&(week, player)).map(|row| row.points),
            Some(18.0),
            "refreshed, then frozen"
        );
        assert_eq!(
            stored.get(&(week, defense)).map(|row| row.points),
            Some(7.1),
            "filled once frozen"
        );
        assert!(
            for_season(store.reader(), Season(2025))
                .await
                .unwrap()
                .is_empty()
        );
    }
}
