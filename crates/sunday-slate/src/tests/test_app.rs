use axum::Router;
use axum_test::multipart::{MultipartForm, Part};
use nfl_data::{
    AdminConfig, Game, NflData, NflDataConfig, Player, PlayerWeekStats, Season, SeasonWeek,
    Snapshot, Tank01Config, TeamAbbr, TeamWeekStats, Week, slates::SlateId,
};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use time::{OffsetDateTime, macros::datetime};

use axum::http::StatusCode;
use axum_test::{TestResponse, TestServer};
use nfl_fakes::{FakeNflverse, FakeTank01, LiveWeek};
use nfl_model::NflPlayerId;
use sqlx::SqlitePool;
use utils::Secret;

use crate::mail::Mailer;
use crate::tests::factories::{self, GeneratedUser, UserOptions};
use crate::{App, AppState, Config, User};

pub struct TestApp {
    pub server: TestServer,
    /// For pages that `server` cannot read, because they stay open.
    pub router: Router,
    pub pool: SqlitePool,
    pub mailer: Mailer,
    pub nfl: Arc<NflData>,
    /// Where `nfl` syncs from.
    pub nflverse: FakeNflverse,
    /// Where live scores, injuries and projections come from in an app made with `live` or
    /// `live_at`, once the test starts the background tasks.
    pub tank01: FakeTank01,
    pub state: AppState,
    // Keeps the per-test storage directory alive; removed on drop.
    pub _storage_dir: TempDir,
}

impl TestApp {
    /// The app as `main` builds it, in a storage folder of its own.
    pub async fn new() -> Self {
        Self::new_with(|_| ()).await
    }

    /// Like `new`, with the clock fixed at `now`, in the season `now` is in.
    pub async fn at(now: OffsetDateTime) -> Self {
        Self::new_with(|config| {
            config.nfl.season = Season::on(now.date());
            config.nfl.now_override = Some(now);
        })
        .await
    }

    /// Like `new`, with live scoring on.
    pub async fn live() -> Self {
        Self::live_with(|_| ()).await
    }

    /// Like `at`, with live scoring on.
    pub async fn live_at(now: OffsetDateTime) -> Self {
        Self::live_with(|config| {
            config.nfl.season = Season::on(now.date());
            config.nfl.now_override = Some(now);
        })
        .await
    }

    /// Live games are polled all the time.
    async fn live_with(configure: impl FnOnce(&mut Config)) -> Self {
        let tank01 = FakeTank01::start().await;
        let access = Tank01Config {
            poll_interval: Duration::from_millis(20),
            ..Tank01Config::new(Secret::new("key")).with_base_url(tank01.uri())
        };
        Self::with_tank01(tank01, |config| {
            config.nfl.tank01 = Some(access);
            configure(config);
        })
        .await
    }

    /// Like `new`, with settings changed before the app starts.
    pub async fn new_with(configure: impl FnOnce(&mut Config)) -> Self {
        Self::with_tank01(FakeTank01::start().await, configure).await
    }

    async fn with_tank01(tank01: FakeTank01, configure: impl FnOnce(&mut Config)) -> Self {
        let storage_dir = tempfile::tempdir().expect("temp storage dir");
        let mut config = config(storage_dir.path(), Season::default());
        configure(&mut config);
        let nflverse = FakeNflverse::start(config.nfl.season).await;
        config.nfl.github_api_base = nflverse.uri();
        let app = App::build(config).await.expect("the app builds");
        Self::start(app, storage_dir, nflverse, tank01).await
    }

    /// Like `new`, but sends mail through `mailer` (e.g. `failing_mailer()`).
    pub async fn new_with_mailer(mailer: Mailer) -> Self {
        let storage_dir = tempfile::tempdir().expect("temp storage dir");
        let mut config = config(storage_dir.path(), Season::default());
        let nflverse = FakeNflverse::start(config.nfl.season).await;
        config.nfl.github_api_base = nflverse.uri();
        let app = App::build_with_mailer(config, mailer)
            .await
            .expect("the app builds");
        Self::start(app, storage_dir, nflverse, FakeTank01::start().await).await
    }

    /// The same site, restarted at `now`. Nobody is signed in.
    pub async fn restart_at(self, now: OffsetDateTime) -> Self {
        let mut config = (*self.state.config).clone();
        config.nfl.now_override = Some(now);
        let app = App::build(config).await.expect("the app builds");
        Self::start(app, self._storage_dir, self.nflverse, self.tank01).await
    }

    async fn start(
        app: App,
        storage_dir: TempDir,
        nflverse: FakeNflverse,
        tank01: FakeTank01,
    ) -> Self {
        let App { router, state } = app;
        let pool = SqlitePool::connect(&state.config.database_url())
            .await
            .expect("a second connection to the app database");
        TestApp {
            server: test_server(router.clone()),
            router,
            pool,
            mailer: state.mailer.clone(),
            nfl: state.nfl.clone(),
            nflverse,
            tank01,
            state,
            _storage_dir: storage_dir,
        }
    }

    pub fn state(&self) -> AppState {
        self.state.clone()
    }

    /// Publish players and games on nflverse and sync them. Pages show them
    /// after the next salary upload.
    pub async fn import(&self, players: &[Player], games: &[Game]) {
        self.nflverse.publish(players, games);
        self.sync().await;
    }

    /// Like `import`, for the season's stats, which replace the earlier ones.
    pub async fn import_stats(&self, players: &[PlayerWeekStats], teams: &[TeamWeekStats]) {
        self.nflverse.publish_stats(players, teams);
        self.sync().await;
    }

    async fn sync(&self) {
        let admin = self.nfl_admin();
        admin.post("/nflverse").await.assert_status_ok();
        let page = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let page = admin.get("/nflverse").await.text();
                if !page.contains("Sync in progress") {
                    return page;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the sync ends");
        assert!(page.contains("Last sync completed"), "{page}");
    }

    /// Wait until the app has published data that `arrived` accepts.
    pub async fn wait_until(&self, arrived: impl Fn(&Snapshot) -> bool) {
        let mut published = self.nfl.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !arrived(&self.nfl.snapshot()) {
                published.changed().await.expect("the app is running");
            }
        })
        .await
        .expect("the data arrives");
    }

    /// The NFL data admin pages without the app's sign-in around them.
    fn nfl_admin(&self) -> TestServer {
        TestServer::new(nfl_data::admin_router::<()>(
            Arc::clone(&self.nfl),
            AdminConfig { now_override: None },
        ))
    }

    /// Upload one week's salaries on the admin page.
    async fn upload_salaries(&self, week: SeasonWeek, csv: String) {
        let form = MultipartForm::new()
            .add_text("week", week.week.0.to_string())
            .add_part("csv", Part::bytes(csv.into_bytes()).file_name("salary.csv"));
        let response = self
            .nfl_admin()
            .post("/salary-imports")
            .multipart(form)
            .await;
        response.assert_status(StatusCode::SEE_OTHER);
        assert_eq!(
            response.header("location").to_str().unwrap(),
            format!("/nfl-data-admin/salary-imports/{}", week.encode())
        );
    }

    /// Create a site admin and sign in as them.
    pub async fn login_admin(&self) -> GeneratedUser {
        let admin = factories::user(
            &self.pool,
            UserOptions {
                is_admin: true,
                ..Default::default()
            },
        )
        .await;
        self.login_as(&admin.user).await;
        admin
    }

    /// Sign in a factory user who has the default password.
    pub async fn login_as(&self, user: &User) {
        self.server
            .post("/login")
            .form(&[
                ("email", user.email.as_str()),
                ("password", factories::PASSWORD),
            ])
            .await
            .assert_status(StatusCode::SEE_OTHER);
    }

    /// Returns the raw `Set-Cookie` header, for tests that check its attributes.
    pub async fn login(&self, gen_user: &GeneratedUser) -> String {
        let resp = self
            .server
            .post("/login")
            .form(&[
                ("email", &gen_user.user.email),
                ("password", &gen_user.password),
            ])
            .await;

        resp.header("set-cookie").to_str().unwrap().to_string()
    }

    /// Drop every cookie from the jar, so subsequent requests are anonymous.
    /// Used by journey tests that switch identities mid-flow (e.g. a
    /// commissioner sends an invite, then a fresh user accepts it).
    pub fn clear_cookies(&mut self) {
        self.server.clear_cookies();
    }

    /// GET `/` and follow the dispatcher's redirect to the page for the
    /// current state. Returns the final OK response.
    pub async fn home(&self) -> TestResponse {
        let resp = self.get("/").await;
        resp.assert_status(StatusCode::SEE_OTHER);
        let to = resp
            .header("location")
            .to_str()
            .expect("utf8 location")
            .to_string();
        let resp = self.get(&to).await;
        resp.assert_status_ok();
        resp
    }

    pub async fn get(&self, uri: &str) -> TestResponse {
        self.server.get(uri).await
    }

    pub async fn post(&self, uri: &str, body: &str) -> TestResponse {
        self.server
            .post(uri)
            .text(body)
            .content_type("application/x-www-form-urlencoded")
            .await
    }

    pub async fn post_htmx(&self, uri: &str, body: &str) -> TestResponse {
        self.server
            .post(uri)
            .text(body)
            .content_type("application/x-www-form-urlencoded")
            .add_header("HX-Request", "true")
            .await
    }
}

/// Scheduled sync, Tank01 and ESPN are off, so nothing reaches the internet.
fn config(storage_dir: &Path, season: Season) -> Config {
    Config {
        bind_addr: "127.0.0.1:0".to_string(),
        base_url: "http://localhost:3000".to_string(),
        mail_from: "Sunday Slate <no-reply@example.com>".to_string(),
        storage_dir: storage_dir.to_path_buf(),
        smtp: None,
        nfl: NflDataConfig::in_dir(storage_dir, season),
    }
}

/// Keeps each response's cookies for the next request, so a sign-in lasts.
fn test_server(router: Router) -> TestServer {
    TestServer::builder().save_cookies().build(router)
}

/// KC RB fixture with first/last/full names for FanDuel matching.
pub fn headshot_player(
    nfl_player_id: NflPlayerId,
    first: &str,
    last: &str,
    headshot_url: Option<&str>,
) -> Player {
    Player {
        gsis_id: nfl_player_id.0,
        espn_id: None,
        full_name: format!("{first} {last}"),
        first_name: Some(first.into()),
        last_name: Some(last.into()),
        position: Some("RB".into()),
        latest_team: Some(TeamAbbr::KC),
        headshot_url: headshot_url.map(Into::into),
    }
}

/// Weeks 1–2 2026 KC-vs-BUF games for headshot fixtures.
pub fn headshot_salary_games() -> Vec<Game> {
    [
        ("2026_01_BUF_KC", 1, datetime!(2026-09-13 17:00 UTC)),
        ("2026_02_BUF_KC", 2, datetime!(2026-09-20 17:00 UTC)),
    ]
    .into_iter()
    .map(|(id, week, kickoff)| Game {
        season_week: SeasonWeek {
            season: Season(2026),
            week: Week(week),
        },
        kickoff: Some(kickoff),
        ..factories::game_at(id, week, kickoff)
    })
    .collect()
}

/// Publish one week's salaries via the real admin upload.
/// `players` must be imported; adds a KC defense row for validity.
pub async fn publish_headshot_slate(app: &TestApp, week: u8, players: &[Player]) {
    let mut csv = String::from(
        r#""Id","Position","First Name","Nickname","Last Name","FPPG","Played","Salary","Game","Team","Opponent","Injury Indicator","Injury Details"
"#,
    );
    for (index, player) in players.iter().enumerate() {
        csv.push_str(&format!(
            r#""{week}-{}","RB","{}","","{}","0","0","5000","BUF@KC","KC","BUF","",""
"#,
            u32::from(week) * 100 + index as u32 + 1,
            player.first_name.as_deref().unwrap_or_default(),
            player.last_name.as_deref().unwrap_or_default(),
        ));
    }
    csv.push_str(&format!(
        r#""{week}-dst","D","Kansas City","","Chiefs","0","0","3000","BUF@KC","KC","BUF","",""
"#
    ));

    let week = SeasonWeek {
        season: Season(2026),
        week: Week(week),
    };
    app.upload_salaries(week, csv).await;

    let slate = app
        .nfl
        .snapshot()
        .current_slate()
        .expect("the upload publishes a slate")
        .clone();
    assert_eq!(
        slate.season_week, week,
        "the published maximum slate is the uploaded week"
    );
}

/// Publish one week's salaries for `players` and `games`, through the real
/// admin upload, and return the week's main slate id.
///
/// The caller supplies the players and the week's games; this helper imports
/// them, derives each row's DFS position, team, opponent, and matchup, and
/// uses unique deterministic FanDuel player IDs. Defense rows (salary 3000) are
/// generated for both teams of every supplied game.
pub async fn publish_slate(
    app: &TestApp,
    week: SeasonWeek,
    games: &[Game],
    players: &[Player],
) -> SlateId {
    app.import(players, games).await;
    upload_slate(app, week, games, players).await
}

/// Publish `live`'s contest while its first game is being played, and return its slate id.
/// Nothing is scored until the test starts the background tasks.
pub async fn publish_live_slate(app: &TestApp, live: &LiveWeek, players: &[Player]) -> SlateId {
    publish_slate(app, live.season_week, &live.scheduled, players).await;
    publish_slate(app, live.season_week, &live.current, players).await
}

/// Re-upload after stat seeding: seeding alone does not publish a Snapshot.
pub async fn upload_slate(
    app: &TestApp,
    week: SeasonWeek,
    games: &[Game],
    players: &[Player],
) -> SlateId {
    let mut csv = String::from(
        r#""Id","Position","First Name","Nickname","Last Name","FPPG","Played","Salary","Game","Team","Opponent","Injury Indicator","Injury Details"
"#,
    );
    for (index, player) in players.iter().enumerate() {
        let team = player.latest_team.expect("fixture player has a team");
        let game = games
            .iter()
            .find(|game| {
                game.season_week == week && (game.home_team == team || game.away_team == team)
            })
            .expect("every fixture player's team plays this week");
        let opponent = if game.home_team == team {
            game.away_team
        } else {
            game.home_team
        };
        let position = match player.position.as_deref() {
            Some("QB") => "QB",
            Some("RB") => "RB",
            Some("WR") => "WR",
            Some("TE") => "TE",
            other => panic!("fixture player {index} has no QB/RB/WR/TE position: {other:?}"),
        };
        let (first, last) = match (&player.first_name, &player.last_name) {
            (Some(first), Some(last)) => (first.clone(), last.clone()),
            _ => {
                let mut parts = player.full_name.splitn(2, ' ');
                (
                    parts.next().unwrap_or_default().to_string(),
                    parts.next().unwrap_or_default().to_string(),
                )
            }
        };
        csv.push_str(&format!(
            r#""{}-{}","{position}","{first}","","{last}","0","0","5000","{}@{}","{}","{}","",""
"#,
            week.encode(),
            index + 1,
            game.away_team.as_str(),
            game.home_team.as_str(),
            team.as_str(),
            opponent.as_str(),
        ));
    }
    for (game_index, game) in games.iter().enumerate() {
        for (side, team) in [game.away_team, game.home_team].into_iter().enumerate() {
            let opponent = if team == game.home_team {
                game.away_team
            } else {
                game.home_team
            };
            csv.push_str(&format!(
                r#""{}-{game_index}-{side}-dst","D","{}","","Defense","0","0","3000","{}@{}","{}","{}","",""
"#,
                week.encode(),
                team.as_str(),
                game.away_team.as_str(),
                game.home_team.as_str(),
                team.as_str(),
                opponent.as_str(),
            ));
        }
    }

    app.upload_salaries(week, csv).await;

    let expected = SlateId(i64::from(week.encode()) * 10 + 1);
    assert!(
        app.nfl.snapshot().slate(&expected).is_some(),
        "the upload populates the week's main slate {expected:?}"
    );
    expected
}
