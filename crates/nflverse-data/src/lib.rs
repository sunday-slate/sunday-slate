mod client;
mod config;
mod error;
mod ingest;
mod model;
mod refresh;
mod store;
mod sync;

pub use refresh::RefreshStatus;

use std::{collections::HashMap, sync::Arc};

use tokio::sync::mpsc;

use store::Store;

pub use config::{CACHE_FILE, NflverseDataConfig};
pub use error::NflverseDataError;
pub use model::{
    AssetUpdate, Dataset, DatasetFreshness, DatasetReport, DatasetStatus, SyncEvent, SyncReport,
};

use nfl_model::{
    DfsPosition, Game, Player, PlayerWeekStats, Season, SeasonWeek, TeamAbbr, TeamWeekStats, Week,
    WeeklyRosterEntry,
};

#[derive(Clone)]
pub struct NflverseData {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    config: NflverseDataConfig,
    refresh: refresh::Refresh,
    /// Sent one [`SyncEvent`] per completed sync — unchanged and fully failed
    /// runs included. Setup failures emit nothing; closed receivers are
    /// ignored.
    sync_events: Option<mpsc::UnboundedSender<SyncEvent>>,
}

/// Publishes one [`SyncEvent`] per completed run, unchanged and fully failed
/// runs included. An `Err` outcome publishes nothing.
fn complete_sync(
    outcome: Result<sync::SyncOutcome, NflverseDataError>,
    sync_events: Option<&mpsc::UnboundedSender<SyncEvent>>,
) -> Result<SyncReport, NflverseDataError> {
    let outcome = outcome?;
    if let Some(sync_events) = sync_events {
        let _ = sync_events.send(SyncEvent {
            all_ok: outcome.report.all_ok(),
            updates: outcome.updates,
        });
    }
    Ok(outcome.report)
}

impl NflverseData {
    /// Opens (creating if missing) the cache database and runs migrations.
    pub async fn connect(config: NflverseDataConfig) -> Result<Self, NflverseDataError> {
        Self::connect_with_sync_events(config, None).await
    }

    /// [`Self::connect`], also sending one [`SyncEvent`] per completed sync on
    /// `sync_events`.
    pub async fn connect_with_sync_events(
        config: NflverseDataConfig,
        sync_events: Option<mpsc::UnboundedSender<SyncEvent>>,
    ) -> Result<Self, NflverseDataError> {
        let store = Store::open(&config.database_url).await?;
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                config,
                refresh: refresh::Refresh::default(),
                sync_events,
            }),
        })
    }

    /// The team a player was rostered on in each week of a season, which
    /// follows mid-season trades. Weeks off every roster are absent.
    pub async fn player_season_teams(
        &self,
        gsis_id: &str,
        season: Season,
    ) -> Result<HashMap<Week, TeamAbbr>, NflverseDataError> {
        store::weekly_rosters::season_teams(self.inner.store.reader(), gsis_id, season).await
    }

    /// Most recent weekly roster entry for each id, keyed by gsis id. Ids with
    /// no entry are absent from the map rather than an error.
    ///
    /// Complements [`Self::players_by_gsis`]: candidate lists are built from
    /// weekly rosters, and a rostered player may have no row in the `players`
    /// table, so a pick cannot always be named from there.
    pub async fn weekly_roster_entries_by_gsis<I: AsRef<str>>(
        &self,
        ids: &[I],
    ) -> Result<HashMap<String, WeeklyRosterEntry>, NflverseDataError> {
        let mut out = HashMap::with_capacity(ids.len());
        for id in ids {
            let gsis = id.as_ref();
            if out.contains_key(gsis) {
                continue;
            }
            if let Some(e) = store::weekly_rosters::by_gsis(self.inner.store.reader(), gsis).await?
            {
                out.insert(gsis.to_string(), e);
            }
        }
        Ok(out)
    }

    /// All cached games for a season, ordered by week.
    pub async fn games(&self, season: Season) -> Result<Vec<Game>, NflverseDataError> {
        store::games::for_season(self.inner.store.reader(), season).await
    }

    /// All cached players, ordered by name.
    pub async fn players(&self) -> Result<Vec<Player>, NflverseDataError> {
        store::players::all(self.inner.store.reader()).await
    }

    /// Players for a small set of ids, keyed by gsis id. Ids with no player are
    /// absent from the map rather than an error — callers render a fallback.
    ///
    /// One indexed seek per id — ~25µs for a nine-slot lineup, so the loop is
    /// not worth batching at the sizes call sites actually pass. If that ever
    /// changes, the set-based form is `WHERE gsis_id IN (SELECT value FROM
    /// json_each(?))`: one bind parameter and static SQL, so `query_as!` still
    /// applies and no `FromRow` impl is needed. It does require `gsis_id` to
    /// lead an index — SQLite will not skip-scan an `IN` list, and drops to a
    /// full table scan without one.
    pub async fn players_by_gsis<I: AsRef<str>>(
        &self,
        ids: &[I],
    ) -> Result<HashMap<String, Player>, NflverseDataError> {
        let mut out = HashMap::with_capacity(ids.len());
        for id in ids {
            let gsis = id.as_ref();
            if out.contains_key(gsis) {
                continue;
            }
            if let Some(p) = store::players::by_gsis(self.inner.store.reader(), gsis).await? {
                out.insert(gsis.to_string(), p);
            }
        }
        Ok(out)
    }

    /// A team's cached roster for one week, ordered by player name.
    pub async fn weekly_roster(
        &self,
        season_week: SeasonWeek,
        team: &TeamAbbr,
    ) -> Result<Vec<WeeklyRosterEntry>, NflverseDataError> {
        store::weekly_rosters::for_team_week(self.inner.store.reader(), season_week, team).await
    }

    /// All players' cached stat lines for one week, ordered by player GSIS id.
    pub async fn player_week_stats(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<PlayerWeekStats>, NflverseDataError> {
        store::player_stats::for_week(self.inner.store.reader(), season_week).await
    }

    /// One player's cached stat lines for a season, ordered by week.
    pub async fn player_season_stats(
        &self,
        gsis_id: &str,
        season: Season,
    ) -> Result<Vec<PlayerWeekStats>, NflverseDataError> {
        store::player_stats::for_player_season(self.inner.store.reader(), gsis_id, season).await
    }

    /// Stat lines from every player at `position`, in `before`'s season and
    /// strictly before that week.
    pub async fn position_stats_before(
        &self,
        position: DfsPosition,
        before: SeasonWeek,
    ) -> Result<Vec<PlayerWeekStats>, NflverseDataError> {
        store::player_stats::for_position_before(self.inner.store.reader(), position, before).await
    }

    /// All teams' pbp-derived DST lines for one week (sacks, takeaways, TDs,
    /// blocks, conversion returns, and points_allowed = the opponent's
    /// offensive points). Ordered by team.
    pub async fn team_week_stats(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<TeamWeekStats>, NflverseDataError> {
        store::team_stats::for_week(self.inner.store.reader(), season_week).await
    }

    /// One player's share of the offense's snaps, 0 to 1, by nflverse game id. `None` for a
    /// game the player missed. Games that have no counts yet are left out.
    pub async fn player_snap_shares(
        &self,
        gsis_id: &str,
        season: Season,
    ) -> Result<HashMap<String, Option<f64>>, NflverseDataError> {
        store::snap_counts::for_player_season(self.inner.store.reader(), gsis_id, season).await
    }

    /// Freshness for every dataset, in sync order.
    pub async fn freshness(&self) -> Result<Vec<DatasetFreshness>, NflverseDataError> {
        let rows = store::sync_state::freshness(self.inner.store.reader()).await?;
        Ok(Dataset::ALL
            .into_iter()
            .map(|dataset| {
                let row = rows
                    .iter()
                    .find(|row| row.release_tag == dataset.release_tag());
                DatasetFreshness {
                    dataset,
                    assets: row.map_or(0, |row| row.assets),
                    last_synced_at: row.map(|row| row.last_synced_at),
                }
            })
            .collect())
    }

    /// Delete every other season's data, then fetch the configured season's
    /// datasets from nflverse, skipping assets whose upstream updated_at
    /// matches the cache. Failures are isolated per dataset and reported in
    /// the SyncReport; Err is reserved for setup-level failures.
    pub async fn sync(&self) -> Result<SyncReport, NflverseDataError> {
        complete_sync(
            sync::run(&self.inner.store, &self.inner.config).await,
            self.inner.sync_events.as_ref(),
        )
    }
}

#[cfg(test)]
mod freshness_tests {
    use crate::{Dataset, NflverseData, NflverseDataConfig};

    #[tokio::test]
    async fn returns_fixed_order_and_ignores_unknown_tags() {
        let dir = tempfile::tempdir().unwrap();
        let nfl = NflverseData::connect(NflverseDataConfig {
            database_url: format!("sqlite://{}/cache.db", dir.path().display()),
            ..Default::default()
        })
        .await
        .unwrap();
        for (tag, asset) in [
            ("test", "ignored"),
            ("schedules", "games.csv"),
            ("schedules", "extra.csv"),
        ] {
            nfl.inner
                .store
                .write_tx(async |conn| {
                    sqlx::query(
                        "INSERT INTO sync_state (release_tag, asset_name, upstream_updated_at) \
                         VALUES (?, ?, ?)",
                    )
                    .bind(tag)
                    .bind(asset)
                    .bind("2026-01-01T00:00:00Z")
                    .execute(conn)
                    .await?;
                    Ok(())
                })
                .await
                .unwrap();
        }

        let rows = nfl.freshness().await.unwrap();
        assert_eq!(
            rows.iter().map(|row| row.dataset).collect::<Vec<_>>(),
            Dataset::ALL
        );
        assert_eq!(rows[0].assets, 2);
        assert!(rows[0].last_synced_at.is_some());
        assert_eq!(rows[1].assets, 0);
        assert!(rows[1].last_synced_at.is_none());
    }
}

#[cfg(test)]
mod sync_completion_tests {
    use super::*;

    #[test]
    fn setup_failure_emits_no_completion_event() {
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();

        let result = complete_sync(
            Err(NflverseDataError::GitHubApi {
                status: 404,
                url: "https://example.invalid/releases/tags/schedules".into(),
            }),
            Some(&events_tx),
        );

        assert!(matches!(
            result.unwrap_err(),
            NflverseDataError::GitHubApi { status: 404, .. }
        ));
        assert!(
            events_rx.try_recv().is_err(),
            "setup failures emit no completion event"
        );
    }
}
