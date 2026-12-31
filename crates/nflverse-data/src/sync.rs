use std::io::Read;

use crate::client::{GithubClient, Release, ReleaseAsset};
use crate::config::NflverseDataConfig;
use crate::error::NflverseDataError;
use crate::ingest;
use crate::model::{AssetUpdate, Dataset, DatasetReport, DatasetStatus, SyncReport};
use crate::store::sync_state::{self, SyncedAsset};
use crate::store::{self, Store};
use nfl_model::Season;

/// One sync run's result: the presentation report plus the assets whose store
/// transactions committed. A `Failed` dataset still reports the assets it
/// managed to commit.
pub(crate) struct SyncOutcome {
    pub(crate) report: SyncReport,
    pub(crate) updates: Vec<AssetUpdate>,
}

pub(crate) async fn run(
    store: &Store,
    config: &NflverseDataConfig,
) -> Result<SyncOutcome, NflverseDataError> {
    let client = GithubClient::new(config.github_api_base.clone())?;
    let pruned = store
        .write_tx(async |conn| store::prune_other_seasons(conn, config.season).await)
        .await?;
    let mut updates = Vec::new();
    let mut datasets = Vec::with_capacity(Dataset::ALL.len());
    for dataset in Dataset::ALL {
        let status = sync_dataset(store, &client, config, dataset, &mut updates)
            .await
            .unwrap_or_else(DatasetStatus::Failed);
        if let DatasetStatus::Failed(error) = &status {
            tracing::warn!(dataset = dataset.name(), %error, "dataset sync failed");
        }
        datasets.push(DatasetReport { dataset, status });
    }
    // A run that reached nothing, such as during an outage, should not delay the
    // next attempt; a rate limit should.
    let reached_github = datasets.iter().any(|d| {
        !matches!(d.status, DatasetStatus::Failed(ref e) if !matches!(e, NflverseDataError::RateLimited))
    });
    if reached_github {
        store
            .write_tx(async |conn| sync_state::record_check(conn).await)
            .await?;
    }
    // Deleting rows only frees pages; the file shrinks once it is rebuilt. A
    // failure must not hide the commits above from the sync event.
    if pruned != 0
        && let Err(error) = store.compact().await
    {
        tracing::warn!(%error, "compacting the cache after pruning failed");
    }
    Ok(SyncOutcome {
        report: SyncReport { datasets },
        updates,
    })
}

async fn sync_dataset(
    store: &Store,
    client: &GithubClient,
    config: &NflverseDataConfig,
    dataset: Dataset,
    updates: &mut Vec<AssetUpdate>,
) -> Result<DatasetStatus, NflverseDataError> {
    let tag = dataset.release_tag();
    let release = client.release(tag).await?;
    let SelectedAsset { asset, season } = select_asset(dataset, &release, config.season)?;
    Ok(
        match sync_one_asset(store, client, config, dataset, asset, tag).await? {
            Some(rows) => {
                // Recorded only after the asset's transaction committed.
                updates.push(AssetUpdate { dataset, season });
                DatasetStatus::Updated { assets: 1, rows }
            }
            None => DatasetStatus::Unchanged,
        },
    )
}

/// Downloads, parses and stores a single asset. Returns `Ok(None)` when the
/// asset was already current (skipped), `Ok(Some(rows))` on a successful
/// store, or `Err` on any failure.
async fn sync_one_asset(
    store: &Store,
    client: &GithubClient,
    config: &NflverseDataConfig,
    dataset: Dataset,
    asset: &ReleaseAsset,
    tag: &str,
) -> Result<Option<u64>, NflverseDataError> {
    if sync_state::is_current(store.reader(), tag, &asset.name, &asset.updated_at).await? {
        return Ok(None);
    }
    let bytes = client.download(&asset.browser_download_url).await?;
    let bytes = maybe_gunzip(&asset.name, bytes)?;
    let synced = SyncedAsset {
        release_tag: tag,
        asset_name: &asset.name,
        updated_at: &asset.updated_at,
    };
    let rows = match dataset {
        Dataset::Schedules => {
            let games = ingest::schedules::parse(&asset.name, &bytes, config.season)?;
            if games.is_empty() {
                return Err(NflverseDataError::NoSeasonGames {
                    asset: asset.name.clone(),
                    season: config.season,
                });
            }
            store::games::replace(store, &synced, &games).await?
        }
        Dataset::Players => {
            let players = ingest::players::parse(&asset.name, &bytes)?;
            store::players::replace(store, &synced, &players).await?
        }
        Dataset::WeeklyRosters => {
            let entries = ingest::weekly_rosters::parse(&asset.name, &bytes)?;
            store::weekly_rosters::replace(store, &synced, config.season, &entries).await?
        }
        Dataset::PlayerWeekStats => {
            let stats = ingest::player_stats::parse(&asset.name, &bytes)?;
            store::player_stats::replace(store, &synced, config.season, &stats).await?
        }
        Dataset::Pbp => {
            let stats = ingest::pbp::parse(&asset.name, &bytes)?;
            store::team_stats::replace(store, &synced, config.season, &stats).await?
        }
        Dataset::SnapCounts => {
            let counts = ingest::snap_counts::parse(&asset.name, &bytes)?;
            store::snap_counts::replace(store, &synced, config.season, &counts).await?
        }
    };
    Ok(Some(rows))
}

struct SelectedAsset<'a> {
    asset: &'a ReleaseAsset,
    season: Option<Season>,
}

/// The dataset's one asset for `season`, .csv.gz preferred over .csv (the
/// rosters release, for one, publishes no .csv.gz).
fn select_asset(
    dataset: Dataset,
    release: &Release,
    season: Season,
) -> Result<SelectedAsset<'_>, NflverseDataError> {
    let (stem, season) = match dataset {
        Dataset::Schedules => ("games".to_owned(), None),
        Dataset::Players => ("players".to_owned(), None),
        Dataset::WeeklyRosters => (format!("roster_weekly_{season}"), Some(season)),
        Dataset::PlayerWeekStats => (format!("stats_player_week_{season}"), Some(season)),
        Dataset::Pbp => (format!("play_by_play_{season}"), Some(season)),
        Dataset::SnapCounts => (format!("snap_counts_{season}"), Some(season)),
    };
    let gz = format!("{stem}.csv.gz");
    let plain = format!("{stem}.csv");
    release
        .assets
        .iter()
        .find(|a| a.name == gz)
        .or_else(|| release.assets.iter().find(|a| a.name == plain))
        .map(|asset| SelectedAsset { asset, season })
        .ok_or_else(|| NflverseDataError::MissingAsset {
            release_tag: dataset.release_tag().to_string(),
            name: plain,
        })
}

fn maybe_gunzip(name: &str, bytes: Vec<u8>) -> Result<Vec<u8>, NflverseDataError> {
    if !name.ends_with(".gz") {
        return Ok(bytes);
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut out)
        .map_err(|source| NflverseDataError::Gunzip {
            asset: name.to_string(),
            source,
        })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
        }
    }

    #[test]
    fn selects_the_seasons_asset_preferring_gz() {
        let release = Release {
            assets: vec![
                asset("stats_player_week_2024.csv.gz"),
                asset("stats_player_week_2025.csv"),
                asset("stats_player_week_2025.csv.gz"),
                asset("stats_player_week_2025.parquet"),
                asset("games.csv"),
                asset("games.parquet"),
            ],
        };
        let stats = select_asset(Dataset::PlayerWeekStats, &release, Season(2025)).unwrap();
        assert_eq!(stats.asset.name, "stats_player_week_2025.csv.gz");
        assert_eq!(stats.season, Some(Season(2025)));
        let games = select_asset(Dataset::Schedules, &release, Season(2025)).unwrap();
        assert_eq!(games.asset.name, "games.csv");
        assert_eq!(games.season, None);
    }

    #[test]
    fn a_season_without_an_asset_is_missing() {
        let release = Release {
            assets: vec![asset("roster_weekly_2025.csv")],
        };
        assert!(matches!(
            select_asset(Dataset::WeeklyRosters, &release, Season(2026)),
            Err(NflverseDataError::MissingAsset { name, .. }) if name == "roster_weekly_2026.csv"
        ));
    }

    #[test]
    fn gunzip_roundtrips_and_passes_plain_bytes_through() {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"a,b\n1,2\n").unwrap();
        let gz = enc.finish().unwrap();

        assert_eq!(maybe_gunzip("x.csv.gz", gz).unwrap(), b"a,b\n1,2\n");
        assert_eq!(maybe_gunzip("x.csv", b"a,b\n".to_vec()).unwrap(), b"a,b\n");
    }
}
