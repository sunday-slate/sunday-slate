use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use nfl_model::{PlayerOrDefenseId, TeamAbbr};
use tracing::{Instrument, warn};

use crate::media::{self, process::ProcessedImage, store as media_store};
use crate::nfl_player_headshots::service as headshot_service;
use crate::nfl_player_headshots::store as player_store;
use crate::nfl_teams::store as team_store;
use crate::{AppError, AppState};
use utils::background::Runner;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchReport {
    pub players_fetched: usize,
    pub teams_fetched: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchProgress {
    pub total: usize,
    pub fetched: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl FetchReport {
    /// The report so far as progress, so the panel and the final report can
    /// never disagree.
    fn progress(&self, total: usize) -> FetchProgress {
        FetchProgress {
            total,
            fetched: self.players_fetched + self.teams_fetched,
            failed: self.failed,
            skipped: self.skipped,
        }
    }
}

pub type AvatarFetchRunner = Runner<FetchProgress, FetchReport>;

const MAX_HEADSHOT_BYTES: usize = 20 * 1024 * 1024;
const MAX_TEAM_LOGO_BYTES: usize = 5 * 1024 * 1024;
/// Initial body buffer; Content-Length is untrusted, so it only seeds up to this.
const INITIAL_BODY_CAPACITY: u64 = 1024 * 1024;

fn oversized_image_error(max_bytes: usize) -> String {
    format!("image response exceeds {} MB", max_bytes / (1024 * 1024))
}

fn espn_logo_url(team: TeamAbbr) -> String {
    let slug = match team {
        TeamAbbr::WAS => "wsh".to_string(),
        other => other.as_str().to_lowercase(),
    };
    format!("https://a.espncdn.com/i/teamlogos/nfl/500/{slug}.png")
}

/// One image to download: whose it is, and its address.
struct Download {
    subject: PlayerOrDefenseId,
    url: String,
}

/// The images a fetch run is about.
struct MissingImages {
    downloads: Vec<Download>,
    /// Players without a headshot address.
    skipped: usize,
}

async fn missing_images(state: &AppState) -> Result<MissingImages, AppError> {
    let players = headshot_service::missing_headshots(state).await?;
    let teams = team_store::missing_logos(state.db.reader()).await?;
    let mut identities = if players.is_empty() {
        HashMap::new()
    } else {
        state.nfl.identify(&players).await?
    };

    let missing = players.len() + teams.len();
    let headshots = players.into_iter().filter_map(|player| {
        let url = identities.remove(&player)?.headshot_url?;
        Some(Download {
            subject: PlayerOrDefenseId::Player(player),
            url,
        })
    });
    let logos = teams.into_iter().map(|team| Download {
        subject: PlayerOrDefenseId::Defense(team),
        url: espn_logo_url(team),
    });
    let downloads: Vec<Download> = headshots.chain(logos).collect();
    Ok(MissingImages {
        skipped: missing - downloads.len(),
        downloads,
    })
}

/// Start a fetch in the background. Returns `false` if one is running.
pub fn start_fetch(state: &AppState) -> bool {
    let runner = Arc::clone(&state.avatar_runner);
    let state = state.clone();
    let parent = tracing::Span::current();
    let span = tracing::info_span!(parent: &parent, "background_job", job = "avatar_fetch");
    let started = runner.try_start(FetchProgress::default(), move |progress| {
        async move {
            tracing::info!("avatar fetch started");
            let started = std::time::Instant::now();
            let result = match missing_images(&state).await {
                Ok(missing) => {
                    let publish = |now| progress.update(|p| *p = now);
                    Ok(download_all(&state, missing, publish).await)
                }
                Err(error) => Err(error),
            };
            match &result {
                Ok(report) => tracing::info!(
                    players_fetched = report.players_fetched,
                    teams_fetched = report.teams_fetched,
                    failed = report.failed,
                    skipped = report.skipped,
                    duration_ms = started.elapsed().as_millis() as u64,
                    "avatar fetch completed"
                ),
                Err(error) => tracing::error!(
                    error = %error,
                    duration_ms = started.elapsed().as_millis() as u64,
                    "avatar fetch failed"
                ),
            }
            result.map_err(|error| error.to_string())
        }
        .instrument(span)
    });
    if !started {
        // Refusal is not a start.
        tracing::debug!(job = "avatar_fetch", "avatar fetch already running");
    }
    started
}

/// Download and save every image, going on after a failure.
async fn download_all(
    state: &AppState,
    missing: MissingImages,
    mut publish: impl FnMut(FetchProgress),
) -> FetchReport {
    let total = missing.downloads.len() + missing.skipped;
    let mut report = FetchReport {
        skipped: missing.skipped,
        ..Default::default()
    };
    publish(report.progress(total));
    let client = reqwest::Client::new();

    for Download { subject, url } in missing.downloads {
        match download(state, &client, &subject, &url).await {
            Ok(()) => match subject {
                PlayerOrDefenseId::Player(_) => report.players_fetched += 1,
                PlayerOrDefenseId::Defense(_) => report.teams_fetched += 1,
            },
            Err(error) => {
                warn!(%subject, url, error, "failed to fetch or save avatar");
                report.failed += 1;
            }
        }
        publish(report.progress(total));
    }
    report
}

async fn download(
    state: &AppState,
    client: &reqwest::Client,
    subject: &PlayerOrDefenseId,
    url: &str,
) -> Result<(), String> {
    let (path, max_bytes) = match subject {
        PlayerOrDefenseId::Player(id) => (format!("headshots/{}.png", id.0), MAX_HEADSHOT_BYTES),
        PlayerOrDefenseId::Defense(team) => {
            (format!("logos/{}.png", team.as_str()), MAX_TEAM_LOGO_BYTES)
        }
    };
    let image = fetch_image(client, url, max_bytes).await?;
    state
        .db
        .write_tx(async |conn| -> Result<(), AppError> {
            let media_id = save_avatar(conn, state, &path, &image).await?;
            match subject {
                PlayerOrDefenseId::Player(id) => {
                    player_store::set_headshot_media_id(&mut *conn, id, media_id).await?
                }
                PlayerOrDefenseId::Defense(team) => {
                    team_store::set_logo_media_id(&mut *conn, *team, media_id).await?
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())
}

/// Save an avatar at its stable path. A media row already at that path (for
/// example one left behind by an unlink) is reused, because `media.path` is
/// unique and a fresh insert would fail on every run.
async fn save_avatar(
    conn: &mut sqlx::SqliteConnection,
    state: &AppState,
    path: &str,
    processed: &ProcessedImage,
) -> Result<media::MediaId, AppError> {
    let existing = media_store::get_by_path(&mut *conn, path)
        .await?
        .map(|row| row.id);
    media::save_png(
        conn,
        &state.config.media_dir(),
        existing,
        Some(path),
        &processed.png,
        processed.width,
        processed.height,
    )
    .await
}

async fn read_bounded_image_body(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let content_length = response.content_length();
    if content_length.is_some_and(|length| length > max_bytes as u64) {
        return Err(oversized_image_error(max_bytes));
    }

    let mut response = response;
    let mut bytes = Vec::with_capacity(
        content_length
            .unwrap_or_default()
            .min(INITIAL_BODY_CAPACITY) as usize,
    );
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if chunk.len() > max_bytes - bytes.len() {
            return Err(oversized_image_error(max_bytes));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn fetch_image(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<ProcessedImage, String> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let bytes = read_bounded_image_body(response, max_bytes).await?;
    tokio::task::spawn_blocking(move || media::process::process_avatar(&bytes))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, RgbImage};
    use nfl_model::NflPlayerId;
    use sqlx::SqlitePool;
    use uuid::Uuid;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::media::{MediaId, store as media_store};
    use crate::tests::TestApp;
    use crate::tests::{headshot_player, headshot_salary_games, publish_headshot_slate};

    /// Download `missing`, and return the report with the last progress.
    async fn run(app: &TestApp, missing: MissingImages) -> (FetchReport, FetchProgress) {
        let mut progress = FetchProgress::default();
        let report = download_all(&app.state, missing, |now| progress = now).await;
        (report, progress)
    }

    /// Kansas City's logo, served by `server` as `/team.png`.
    fn team_logo(server: &MockServer) -> MissingImages {
        MissingImages {
            downloads: vec![Download {
                subject: PlayerOrDefenseId::Defense(TeamAbbr::KC),
                url: format!("{}/team.png", server.uri()),
            }],
            skipped: 0,
        }
    }

    fn image_bytes(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image = DynamicImage::ImageRgb8(RgbImage::new(width, height));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).expect("encode image");
        bytes.into_inner()
    }

    async fn dummy_media(pool: &SqlitePool) -> MediaId {
        let path = format!("dummy-{}.png", Uuid::new_v4());
        media_store::insert(pool, &path, "image/png", 1, 1, 1)
            .await
            .expect("dummy media")
    }

    async fn link_teams(pool: &SqlitePool, missing: Option<&str>) {
        let media_id = dummy_media(pool).await;
        let mut query = sqlx::query("UPDATE nfl_teams SET logo_media_id = ?1");
        if let Some(abbr) = missing {
            query = sqlx::query("UPDATE nfl_teams SET logo_media_id = ?1 WHERE abbr <> ?2")
                .bind(media_id)
                .bind(abbr);
        } else {
            query = query.bind(media_id);
        }
        query.execute(pool).await.expect("link teams");
    }

    async fn team_logo_id(pool: &SqlitePool) -> Option<i64> {
        sqlx::query_scalar("SELECT logo_media_id FROM nfl_teams WHERE abbr = 'KC'")
            .fetch_one(pool)
            .await
            .expect("team media id")
    }

    #[test]
    fn espn_logo_url_uses_nflverse_abbreviations() {
        assert_eq!(
            espn_logo_url(TeamAbbr::KC),
            "https://a.espncdn.com/i/teamlogos/nfl/500/kc.png"
        );
        assert_eq!(
            espn_logo_url(TeamAbbr::WAS),
            "https://a.espncdn.com/i/teamlogos/nfl/500/wsh.png"
        );
    }

    #[tokio::test]
    async fn fetch_missing_links_team_media() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        let team_body = image_bytes(200, 400, ImageFormat::Png);
        Mock::given(method("GET"))
            .and(path("/team.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(team_body))
            .expect(1)
            .mount(&server)
            .await;
        link_teams(&app.pool, Some("KC")).await;

        let state = app.state();
        let listed = missing_images(&state).await.expect("list").downloads;
        let urls: Vec<&str> = listed.iter().map(|image| image.url.as_str()).collect();
        assert_eq!(urls, ["https://a.espncdn.com/i/teamlogos/nfl/500/kc.png"]);

        let (report, progress) = run(&app, team_logo(&server)).await;

        assert_eq!(
            report,
            FetchReport {
                players_fetched: 0,
                teams_fetched: 1,
                failed: 0,
                skipped: 0,
            }
        );
        assert_eq!(
            progress,
            FetchProgress {
                total: 1,
                fetched: 1,
                failed: 0,
                skipped: 0,
            }
        );
        let team_media = media_store::get(
            &app.pool,
            MediaId(team_logo_id(&app.pool).await.expect("logo")),
        )
        .await
        .expect("media")
        .expect("team media");
        assert_eq!((team_media.width, team_media.height), (128, 256));
        assert_eq!(team_media.path, "logos/KC.png");
        assert!(state.config.media_dir().join(&team_media.path).is_file());
    }

    #[tokio::test]
    async fn fetch_missing_reuses_a_media_row_already_at_the_path() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/team.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(image_bytes(
                64,
                64,
                ImageFormat::Png,
            )))
            .expect(1)
            .mount(&server)
            .await;
        let orphan = media_store::insert(&app.pool, "logos/KC.png", "image/png", 1, 1, 1)
            .await
            .expect("orphan row");

        let state = app.state();
        let (report, _) = run(&app, team_logo(&server)).await;

        assert_eq!(report.teams_fetched, 1);
        assert_eq!(report.failed, 0);
        assert_eq!(team_logo_id(&app.pool).await, Some(orphan.0));
        let media = media_store::get(&app.pool, orphan)
            .await
            .expect("media")
            .expect("row");
        assert_eq!((media.width, media.height), (64, 64));
        assert!(state.config.media_dir().join(&media.path).is_file());
    }

    #[tokio::test]
    async fn fetch_missing_counts_http_and_process_failures() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/team.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"bad".to_vec()))
            .expect(1)
            .mount(&server)
            .await;

        let (report, progress) = run(&app, team_logo(&server)).await;

        assert_eq!(report.failed, 1);
        assert_eq!(report.players_fetched, 0);
        assert_eq!(report.teams_fetched, 0);
        assert_eq!(
            progress,
            FetchProgress {
                total: 1,
                fetched: 0,
                failed: 1,
                skipped: 0,
            }
        );
        assert!(team_logo_id(&app.pool).await.is_none());
    }

    #[tokio::test]
    async fn fetch_missing_rejects_oversized_team_body() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/team.png"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(vec![0; MAX_TEAM_LOGO_BYTES + 1]),
            )
            .expect(1)
            .mount(&server)
            .await;

        let state = app.state();
        let (report, _) = run(&app, team_logo(&server)).await;

        assert_eq!(
            report,
            FetchReport {
                players_fetched: 0,
                teams_fetched: 0,
                failed: 1,
                skipped: 0,
            }
        );
        assert!(team_logo_id(&app.pool).await.is_none());
        let media_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media")
            .fetch_one(&app.pool)
            .await
            .expect("media count");
        assert_eq!(media_count, 0);
        assert!(
            std::fs::read_dir(state.config.media_dir())
                .expect("media directory")
                .next()
                .is_none()
        );
    }

    async fn headshot_media_id(pool: &SqlitePool, nfl_player_id: &NflPlayerId) -> Option<MediaId> {
        sqlx::query_scalar(
            "SELECT headshot_media_id FROM nfl_player_headshots WHERE nfl_player_id = ?1",
        )
        .bind(nfl_player_id)
        .fetch_optional(pool)
        .await
        .expect("headshot link")
    }

    async fn media_count(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM media")
            .fetch_one(pool)
            .await
            .expect("media count")
    }

    async fn discovered_ids(app: &TestApp) -> Vec<NflPlayerId> {
        let mut ids = headshot_service::missing_headshots(&app.state())
            .await
            .expect("discovery");
        ids.sort_unstable();
        ids
    }

    /// Sorted typed ids for set assertions.
    fn nfl_player_ids(values: &[NflPlayerId]) -> Vec<NflPlayerId> {
        let mut ids = values.to_vec();
        ids.sort_unstable();
        ids
    }

    /// Week-1 old id, week-2 scenarios, and an unslated id.
    fn headshot_players(uri: &str) -> Vec<nfl_model::Player> {
        let url = |path: &str| format!("{uri}/{path}");
        vec![
            headshot_player(
                NflPlayerId("00-OLD".into()),
                "Old",
                "Timer",
                Some(&url("old.png")),
            ),
            headshot_player(
                NflPlayerId("00-CACHED".into()),
                "Cached",
                "Runner",
                Some(&url("cached.png")),
            ),
            headshot_player(
                NflPlayerId("00-NEW".into()),
                "New",
                "Runner",
                Some(&url("new.png")),
            ),
            headshot_player(
                NflPlayerId("00-FAIL".into()),
                "Fail",
                "Runner",
                Some(&url("fail.png")),
            ),
            headshot_player(NflPlayerId("00-NOSOURCE".into()), "No", "Source", None),
            headshot_player(
                NflPlayerId("00-UNSLATED".into()),
                "Un",
                "Slated",
                Some(&url("unslated.png")),
            ),
        ]
    }

    /// Import players/games, publish weeks 1–2, prelink cached players and teams.
    async fn seed_headshot_scenario(app: &TestApp, uri: &str) -> Vec<nfl_model::Player> {
        let players = headshot_players(uri);
        app.import(&players, &headshot_salary_games()).await;
        publish_headshot_slate(app, 1, &players[..1]).await;
        publish_headshot_slate(app, 2, &players[1..5]).await;

        let media = dummy_media(&app.pool).await;
        player_store::set_headshot_media_id(&app.pool, &NflPlayerId("00-CACHED".into()), media)
            .await
            .expect("prelink cached");
        player_store::set_headshot_media_id(
            &app.pool,
            &NflPlayerId("00-CACHEONLY".into()),
            dummy_media(&app.pool).await,
        )
        .await
        .expect("cache-only id");
        link_teams(&app.pool, None).await;
        players
    }

    #[tokio::test]
    async fn missing_headshots_follows_the_latest_published_slate() {
        let app = TestApp::new().await;
        // no snapshot yet
        assert!(discovered_ids(&app).await.is_empty());

        seed_headshot_scenario(&app, "http://assets.invalid").await;
        assert_eq!(
            discovered_ids(&app).await,
            nfl_player_ids(&[
                NflPlayerId("00-FAIL".into()),
                NflPlayerId("00-NEW".into()),
                NflPlayerId("00-NOSOURCE".into()),
            ]),
            "only uncached latest-slate players, without flex duplicates or the defense"
        );
    }

    #[tokio::test]
    async fn fetch_missing_downloads_only_uncached_latest_slate_players() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/new.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(image_bytes(
                200,
                400,
                ImageFormat::Png,
            )))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/fail.png"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;
        seed_headshot_scenario(&app, &server.uri()).await;
        let cached_id = headshot_media_id(&app.pool, &NflPlayerId("00-CACHED".into()))
            .await
            .expect("cached");
        // unlinked row at the stable path is reused
        let orphan = media_store::insert(&app.pool, "headshots/00-NEW.png", "image/png", 1, 1, 1)
            .await
            .expect("orphan row");

        let state = app.state();
        let missing = missing_images(&state).await.expect("list");
        let (report, progress) = run(&app, missing).await;

        assert_eq!(
            report,
            FetchReport {
                players_fetched: 1,
                teams_fetched: 0,
                failed: 1,
                skipped: 1,
            }
        );
        assert_eq!(
            progress,
            FetchProgress {
                total: 3,
                fetched: 1,
                failed: 1,
                skipped: 1,
            }
        );

        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-CACHED".into())).await,
            Some(cached_id),
            "a cached player keeps its link"
        );
        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-NEW".into())).await,
            Some(orphan)
        );
        let media = media_store::get(&app.pool, orphan)
            .await
            .expect("media")
            .expect("reused row");
        assert_eq!((media.width, media.height), (128, 256));
        assert_eq!(media.path, "headshots/00-NEW.png");
        let bytes = std::fs::read(state.config.media_dir().join(&media.path)).expect("saved png");
        let image = image::load_from_memory(&bytes).expect("a decodable png");
        assert_eq!((image.width(), image.height()), (128, 256));
        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-FAIL".into())).await,
            None
        );
        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-NOSOURCE".into())).await,
            None
        );

        let mut requested: Vec<String> = server
            .received_requests()
            .await
            .expect("requests")
            .into_iter()
            .map(|request| request.url.path().to_string())
            .collect();
        requested.sort_unstable();
        assert_eq!(
            requested,
            ["/fail.png", "/new.png"],
            "cached, old-slate, and unslated players are never downloaded"
        );

        assert_eq!(
            discovered_ids(&app).await,
            nfl_player_ids(&[
                NflPlayerId("00-FAIL".into()),
                NflPlayerId("00-NOSOURCE".into()),
            ]),
            "the downloaded player is cached; failed and sourceless ones retry"
        );
    }

    #[tokio::test]
    async fn fetch_missing_counts_malformed_player_images_as_failures() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/bad.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"bad".to_vec()))
            .expect(1)
            .mount(&server)
            .await;
        let player = headshot_player(
            NflPlayerId("00-BAD".into()),
            "Bad",
            "Image",
            Some(&format!("{}/bad.png", server.uri())),
        );
        app.import(std::slice::from_ref(&player), &headshot_salary_games())
            .await;
        publish_headshot_slate(&app, 1, std::slice::from_ref(&player)).await;
        link_teams(&app.pool, None).await;

        let state = app.state();
        let missing = missing_images(&state).await.expect("list");
        let (report, _) = run(&app, missing).await;

        assert_eq!(
            report,
            FetchReport {
                players_fetched: 0,
                teams_fetched: 0,
                failed: 1,
                skipped: 0,
            }
        );
        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-BAD".into())).await,
            None
        );
        assert_eq!(media_count(&app.pool).await, 1, "only the team's dummy row");
    }

    #[tokio::test]
    async fn fetch_missing_rolls_back_when_the_media_file_cannot_be_written() {
        let app = TestApp::new().await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/save.png"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(image_bytes(
                64,
                64,
                ImageFormat::Png,
            )))
            .expect(1)
            .mount(&server)
            .await;
        let player = headshot_player(
            NflPlayerId("00-SAVE".into()),
            "Save",
            "Failure",
            Some(&format!("{}/save.png", server.uri())),
        );
        app.import(std::slice::from_ref(&player), &headshot_salary_games())
            .await;
        publish_headshot_slate(&app, 1, std::slice::from_ref(&player)).await;
        link_teams(&app.pool, None).await;

        // a file at the media dir fails every write
        let media_dir = app.state.config.media_dir();
        std::fs::remove_dir_all(&media_dir).expect("remove media dir");
        std::fs::write(&media_dir, b"not a directory").expect("replace media dir");

        let state = app.state();
        let missing = missing_images(&state).await.expect("list");
        let (report, _) = run(&app, missing).await;

        assert_eq!(
            report,
            FetchReport {
                players_fetched: 0,
                teams_fetched: 0,
                failed: 1,
                skipped: 0,
            }
        );
        assert_eq!(
            headshot_media_id(&app.pool, &NflPlayerId("00-SAVE".into())).await,
            None
        );
        assert_eq!(
            media_count(&app.pool).await,
            1,
            "the failed save committed no media row"
        );
    }
}
