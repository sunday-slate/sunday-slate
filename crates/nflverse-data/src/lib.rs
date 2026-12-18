mod client;
mod config;
use nfl_model::eastern;
mod error;
mod ingest;
pub use nfl_model::live;
mod model;
mod refresh;
mod store;
mod sync;

pub use refresh::RefreshStatus;

use std::{collections::HashMap, sync::Arc};

use tokio::sync::mpsc;

use store::Store;

use config::NflDataConfig;
pub use config::{CACHE_FILE, NflDataConfig as NflverseDataConfig};
pub use eastern::{eastern_offset, to_eastern};
pub use error::NflDataError as NflverseDataError;
pub use live::{
    EspnPlayerId, InjuryDesignation, InjuryEntry, InjuryProvider, InjuryReport, LiveGame,
    LiveGamePhase, LiveGameSnapshot, LivePlayerStats, LiveProviderError, LiveScoreProvider,
    LiveScoreboard, LiveScoreboardGame, LiveSlate, LiveTeamStats, ProviderOutcome,
    ProviderResponse, RawBody,
};
pub use model::{
    AssetUpdate, Dataset, DatasetFreshness, DatasetReport, DatasetStatus, Game, Player,
    PlayerWeekStats, Season, SeasonType, SeasonWeek, SyncEvent, SyncReport, TeamAbbr,
    TeamWeekStats, Week, WeeklyRosterEntry,
};

#[derive(Clone)]
pub struct NflverseData {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    config: NflDataConfig,
    refresh: refresh::Refresh,
    /// Notified after each successful sync
    sync_notify: Option<mpsc::UnboundedSender<()>>,
    /// Sent one [`SyncEvent`] per completed sync — unchanged and fully failed
    /// runs included. Setup failures emit nothing; closed receivers are
    /// ignored.
    sync_events: Option<mpsc::UnboundedSender<SyncEvent>>,
}

/// Publishes one [`SyncEvent`] per completed run — unchanged and fully failed
/// runs included — and, for fully successful runs only, one `()` on the legacy
/// channel. An `Err` outcome returns before either channel is touched.
fn complete_sync(
    outcome: Result<sync::SyncOutcome, NflverseDataError>,
    sync_notify: Option<&mpsc::UnboundedSender<()>>,
    sync_events: Option<&mpsc::UnboundedSender<SyncEvent>>,
) -> Result<SyncReport, NflverseDataError> {
    let outcome = outcome?;
    let all_ok = outcome.report.all_ok();
    if let Some(sync_events) = sync_events {
        let _ = sync_events.send(SyncEvent {
            all_ok,
            updates: outcome.updates,
        });
    }
    if all_ok && let Some(sync_notify) = sync_notify {
        let _ = sync_notify.send(());
    }
    Ok(outcome.report)
}

impl NflverseData {
    /// Opens (creating if missing) the cache database and runs migrations.
    pub async fn connect(config: NflverseDataConfig) -> Result<Self, NflverseDataError> {
        Self::connect_with_sync_notify(config, None).await
    }

    /// [`Self::connect`], also notifying `sync_notify` after each fully
    /// successful sync.
    pub async fn connect_with_sync_notify(
        config: NflverseDataConfig,
        sync_notify: Option<mpsc::UnboundedSender<()>>,
    ) -> Result<Self, NflverseDataError> {
        Self::connect_with_channels(config, sync_notify, None).await
    }

    /// [`Self::connect`], also sending one [`SyncEvent`] per completed sync on
    /// `sync_events`.
    pub async fn connect_with_sync_events(
        config: NflverseDataConfig,
        sync_events: Option<mpsc::UnboundedSender<SyncEvent>>,
    ) -> Result<Self, NflverseDataError> {
        Self::connect_with_channels(config, None, sync_events).await
    }

    async fn connect_with_channels(
        config: NflverseDataConfig,
        sync_notify: Option<mpsc::UnboundedSender<()>>,
        sync_events: Option<mpsc::UnboundedSender<SyncEvent>>,
    ) -> Result<Self, NflverseDataError> {
        let store = Store::open(&config.database_url).await?;
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                config,
                refresh: refresh::Refresh::default(),
                sync_notify,
                sync_events,
            }),
        })
    }

    /// A fresh, empty, in-memory cache — for tests and tooling that need an
    /// `NflverseData` handle without a database file. Migrations are applied; no data
    /// is synced.
    pub async fn in_memory() -> Result<Self, NflverseDataError> {
        Ok(Self {
            inner: Arc::new(Inner {
                store: Store::in_memory().await?,
                config: NflDataConfig::default(),
                refresh: refresh::Refresh::default(),
                sync_notify: None,
                sync_events: None,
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
    /// weekly rosters, and 144 of 2025's 3,133 rostered players have no row in
    /// the `players` table, so a pick cannot always be named from there.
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

    /// Seed weekly roster entries directly, for tests and tooling. Not part of
    /// the stable API — bypasses the sync pipeline and `sync_state` bookkeeping.
    #[doc(hidden)]
    pub async fn seed_weekly_roster_for_test(
        &self,
        entries: &[WeeklyRosterEntry],
    ) -> Result<(), NflverseDataError> {
        self.inner
            .store
            .write_tx(async |conn| store::weekly_rosters::seed(conn, entries).await)
            .await
    }

    /// Seed players and games directly, for tests and tooling. Not part of the
    /// stable API — bypasses the sync pipeline and `sync_state` bookkeeping.
    #[doc(hidden)]
    pub async fn seed_for_test(
        &self,
        players: &[Player],
        games: &[Game],
    ) -> Result<(), NflverseDataError> {
        self.inner
            .store
            .write_tx(async |conn| {
                store::players::seed(conn, players).await?;
                store::games::seed(conn, games).await?;
                Ok(())
            })
            .await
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
        position: nfl_model::DfsPosition,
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

    /// Fetch all datasets from nflverse, skipping assets whose upstream
    /// updated_at matches the cache. Failures are isolated per dataset and
    /// reported in the SyncReport; Err is reserved for setup-level failures.
    /// For per-season datasets, isolation is finer still: a bad season's
    /// asset doesn't block the other seasons in the same dataset from
    /// updating.
    pub async fn sync(&self) -> Result<SyncReport, NflverseDataError> {
        complete_sync(
            sync::run(&self.inner.store, &self.inner.config).await,
            self.inner.sync_notify.as_ref(),
            self.inner.sync_events.as_ref(),
        )
    }

    /// Seed player and team week stats directly, for tests and tooling. Reuses the
    /// sync-path `replace` inserts (per-season delete-then-insert). Not part of the
    /// stable API.
    #[doc(hidden)]
    pub async fn seed_week_stats_for_test(
        &self,
        season: Season,
        players: &[PlayerWeekStats],
        teams: &[TeamWeekStats],
    ) -> Result<(), NflverseDataError> {
        let asset = store::sync_state::SyncedAsset {
            release_tag: "test",
            asset_name: "test",
            updated_at: "1970-01-01T00:00:00Z",
        };
        store::player_stats::replace(&self.inner.store, &asset, season, players).await?;
        store::team_stats::replace(&self.inner.store, &asset, season, teams).await?;
        Ok(())
    }
}

#[cfg(test)]
mod freshness_tests {
    use crate::{Dataset, NflverseData};

    #[tokio::test]
    async fn returns_fixed_order_and_ignores_unknown_tags() {
        let nfl = NflverseData::in_memory().await.unwrap();
        for (tag, asset) in [
            ("test", "ignored"),
            ("schedules", "games.csv"),
            ("schedules", "extra.csv"),
        ] {
            sqlx::query(
                "INSERT INTO sync_state (release_tag, asset_name, upstream_updated_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(tag)
            .bind(asset)
            .bind("2026-01-01T00:00:00Z")
            .execute(nfl.inner.store.reader())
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
    fn setup_failure_emits_no_completion_event_and_no_legacy_notification() {
        let (notify_tx, mut notify_rx) = mpsc::unbounded_channel();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();

        let result = complete_sync(
            Err(NflverseDataError::GitHubApi {
                status: 404,
                url: "https://example.invalid/releases/tags/schedules".into(),
            }),
            Some(&notify_tx),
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
        assert!(
            notify_rx.try_recv().is_err(),
            "setup failures do not notify the legacy channel"
        );
    }
}
