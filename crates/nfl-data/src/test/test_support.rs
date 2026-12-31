use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nfl_fakes::{FakeEspn, FakeNflverse, FakeSleeper};
use tempfile::TempDir;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{method, path, path_regex},
};

use crate::store::Store;
use crate::{EspnConfig, NflData, NflDataConfig, SleeperConfig};
use nfl_model::{Game, Player, PlayerWeekStats, Season, TeamWeekStats, WeeklyRosterEntry};

pub(crate) fn espn_config(espn: &FakeEspn) -> EspnConfig {
    EspnConfig {
        api_base: espn.uri(),
        fantasy_api_base: espn.uri(),
        ..EspnConfig::default()
    }
}

pub(crate) fn sleeper_config(sleeper: &FakeSleeper) -> SleeperConfig {
    SleeperConfig {
        api_base: sleeper.uri(),
    }
}

/// `NflData` with databases of its own, which imports its data from a fake nflverse.
pub(crate) struct TestNfl {
    data: Arc<NflData>,
    pub(crate) upstream: FakeNflverse,
    /// Opens the same databases again.
    pub(crate) config: NflDataConfig,
    _dir: TempDir,
}

impl Deref for TestNfl {
    type Target = Arc<NflData>;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl TestNfl {
    pub(crate) async fn new(season: Season) -> Self {
        Self::new_with(season, |_| ()).await
    }

    pub(crate) async fn new_with(
        season: Season,
        configure: impl FnOnce(&mut NflDataConfig),
    ) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let upstream = FakeNflverse::start(season).await;
        let mut config = NflDataConfig {
            github_api_base: upstream.uri(),
            ..NflDataConfig::in_dir(dir.path(), season)
        };
        configure(&mut config);
        Self {
            data: Arc::new(NflData::connect(config.clone()).await.expect("connect")),
            upstream,
            config,
            _dir: dir,
        }
    }

    /// Import players and games, which replace earlier ones with the same id. nflverse
    /// always has a game, so the first import needs one.
    pub(crate) async fn import(&self, players: &[Player], games: &[Game]) {
        self.upstream.publish(players, games);
        self.sync().await;
    }

    /// Import the season's stats, which replace the earlier ones.
    pub(crate) async fn import_stats(&self, players: &[PlayerWeekStats], teams: &[TeamWeekStats]) {
        self.upstream.publish_stats(players, teams);
        self.sync().await;
    }

    /// Import the season's weekly rosters, which replace the earlier ones.
    pub(crate) async fn import_rosters(&self, entries: &[WeeklyRosterEntry]) {
        self.upstream.publish_rosters(entries);
        self.sync().await;
    }

    async fn sync(&self) {
        let report = self.data.nflverse.sync().await.expect("sync");
        assert!(report.all_ok(), "{report:?}");
    }
}

/// An empty store in a file, which lasts as long as the directory.
pub(crate) async fn temp_store() -> (Store, TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("sqlite://{}", dir.path().join("nfl-data.db").display());
    (Store::open(&url).await.expect("open the store"), dir)
}

/// Poll until `pred` holds, panicking with `what` after five seconds.
pub(crate) async fn poll_until(what: &'static str, mut pred: impl AsyncFnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !pred().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect(what);
}

pub(crate) async fn execute(nfl: &NflData, sql: &'static str) {
    nfl.store
        .write_tx(async |conn| sqlx::query(sql).execute(conn).await)
        .await
        .unwrap();
}

pub(crate) async fn mock_nfl(refresh_interval: Option<Duration>) -> (TestNfl, MockServer) {
    mock_nfl_setup(refresh_interval, false, Duration::ZERO).await
}

pub(crate) async fn mock_nfl_with_schedule(schedule_succeeds: bool) -> (TestNfl, MockServer) {
    mock_nfl_setup(None, schedule_succeeds, Duration::ZERO).await
}

pub(crate) async fn mock_nfl_delayed(delay: Duration) -> (TestNfl, MockServer) {
    mock_nfl_setup(None, false, delay).await
}

/// One asset the mock's release listing advertises and its download serves.
#[derive(Clone)]
pub(crate) struct MockAsset {
    pub(crate) name: String,
    pub(crate) updated_at: String,
    pub(crate) body: String,
    pub(crate) status: u16,
}

impl MockAsset {
    /// A downloadable asset.
    pub(crate) fn csv(name: &str, updated_at: &str, body: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            updated_at: updated_at.to_owned(),
            body: body.into(),
            status: 200,
        }
    }

    /// An asset whose listing the sync sees but whose download fails.
    pub(crate) fn failing(name: &str, updated_at: &str, status: u16) -> Self {
        Self {
            name: name.to_owned(),
            updated_at: updated_at.to_owned(),
            body: String::new(),
            status,
        }
    }
}

/// A wiremock server shaped like the nflverse releases API: six release
/// listings whose asset sets tests replace between syncs. A tag without a
/// listing serves no assets.
pub(crate) struct NflverseMock {
    pub(crate) server: MockServer,
    /// Asset listings per release tag, replaced by tests between syncs.
    releases: Arc<Mutex<BTreeMap<String, Vec<MockAsset>>>>,
}

impl NflverseMock {
    pub(crate) async fn start() -> Self {
        let server = MockServer::start().await;
        // Empty 2026 assets, so the per-season datasets sync unless a test replaces them.
        let releases: Arc<Mutex<BTreeMap<String, Vec<MockAsset>>>> = Arc::new(Mutex::new(
            [
                ("weekly_rosters", "roster_weekly_2026.csv"),
                ("stats_player", "stats_player_week_2026.csv"),
                ("pbp", "play_by_play_2026.csv"),
                ("snap_counts", "snap_counts_2026.csv"),
            ]
            .into_iter()
            .map(|(tag, name)| {
                (
                    tag.to_owned(),
                    vec![MockAsset::csv(name, "2026-01-01T00:00:00Z", "")],
                )
            })
            .collect(),
        ));
        let base = server.uri();

        // Asset downloads are any top-level path; release listings live under
        // /repos/…, whose separators never match.
        {
            let releases = Arc::clone(&releases);
            Mock::given(method("GET"))
                .and(path_regex("^/[a-zA-Z0-9_.]+$"))
                .respond_with(move |request: &Request| {
                    let name = request.url.path().trim_start_matches('/');
                    let releases = releases.lock().unwrap_or_else(|error| error.into_inner());
                    match releases
                        .values()
                        .flatten()
                        .find(|asset| asset.name == name)
                        .cloned()
                    {
                        Some(asset) => {
                            ResponseTemplate::new(asset.status).set_body_string(asset.body)
                        }
                        None => ResponseTemplate::new(404),
                    }
                })
                .mount(&server)
                .await;
        }
        for tag in [
            "schedules",
            "players",
            "weekly_rosters",
            "stats_player",
            "pbp",
            "snap_counts",
        ] {
            let releases = Arc::clone(&releases);
            let base = base.clone();
            Mock::given(method("GET"))
                .and(path(format!(
                    "/repos/nflverse/nflverse-data/releases/tags/{tag}"
                )))
                .respond_with(move |_request: &Request| {
                    let releases = releases.lock().unwrap_or_else(|error| error.into_inner());
                    let empty: Vec<MockAsset> = Vec::new();
                    let assets = releases.get(tag).unwrap_or(&empty);
                    // Hand-built JSON: every value is fixture-controlled ASCII.
                    let items: Vec<String> = assets
                        .iter()
                        .map(|asset| {
                            format!(
                                "{{\"name\":\"{}\",\"updated_at\":\"{}\",\"browser_download_url\":\"{}/{}\"}}",
                                asset.name, asset.updated_at, base, asset.name
                            )
                        })
                        .collect();
                    ResponseTemplate::new(200)
                        .set_body_string(format!("{{\"assets\":[{}]}}", items.join(",")))
                })
                .mount(&server)
                .await;
        }
        Self { server, releases }
    }

    /// Replace a release tag's asset listing.
    pub(crate) fn set_release(&self, tag: &str, assets: Vec<MockAsset>) {
        self.releases
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(tag.to_owned(), assets);
    }

    pub(crate) fn uri(&self) -> String {
        self.server.uri()
    }
}

async fn mock_nfl_setup(
    refresh_interval: Option<Duration>,
    schedule_succeeds: bool,
    delay: Duration,
) -> (TestNfl, MockServer) {
    let server = MockServer::start().await;
    for tag in [
        "schedules",
        "players",
        "weekly_rosters",
        "stats_player",
        "pbp",
        "snap_counts",
    ] {
        let response = if tag == "schedules" && schedule_succeeds {
            ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"assets":[{{"name":"games.csv","browser_download_url":"{}/games.csv","updated_at":"2026-01-01T00:00:00Z"}}]}}"#,
                server.uri()
            ))
        } else {
            ResponseTemplate::new(503).set_delay(delay)
        };
        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/nflverse/nflverse-data/releases/tags/{tag}"
            )))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    if schedule_succeeds {
        Mock::given(method("GET"))
            .and(path("/games.csv"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "game_id,season,week,game_type,gameday,gametime,home_team,away_team,home_score,away_score\n2025_01_BUF_KC,2025,1,REG,2025-09-07,13:00,KC,BUF,,\n",
            ))
            .mount(&server)
            .await;
    }
    let nfl = TestNfl::new_with(Season(2025), |config| {
        config.github_api_base = server.uri();
        config.refresh_interval = refresh_interval;
    })
    .await;
    (nfl, server)
}
