//! Authenticated contest SSE: one SlateId's score region updates, another's
//! subscription stays untouched.

use std::slice;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nfl_data::slates::SlateId;
use nfl_fakes::{LiveWeek, PlayerLine, Projections};
use nfl_model::{Game, NflPlayerId, Player, SeasonWeek, TeamAbbr, Week};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tower::ServiceExt;

use crate::User;
use crate::entries::EntryId;
use crate::tests::TestApp;
use crate::tests::factories::{self, GeneratedUser, TeamOptions};
use crate::tests::utils::{text_of, texts};
use crate::tests::{publish_live_slate, publish_slate, upload_slate};

/// Signs in and returns the session cookie.
pub(super) async fn sign_in(app: &TestApp, user: &User) -> String {
    let cookie = app
        .login(&GeneratedUser {
            user: user.clone(),
            password: factories::PASSWORD.into(),
        })
        .await;
    cookie.split(';').next().unwrap().to_owned()
}

/// A page that is left open and read all the time.
pub(super) struct OpenPage(mpsc::UnboundedReceiver<String>);

impl OpenPage {
    pub(super) async fn load(app: &TestApp, uri: &str, session: &str) -> Self {
        let request = Request::get(uri)
            .header("cookie", session)
            .body(Body::empty())
            .unwrap();
        let response = app.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let (heard, messages) = mpsc::unbounded_channel();
        let mut body = response.into_body();
        tokio::spawn(async move {
            while let Some(Ok(frame)) = body.frame().await {
                let frame = String::from_utf8(frame.into_data().unwrap().into()).unwrap();
                // Anything else is a keep-alive.
                if frame.starts_with("data: ") {
                    // The HTML parser does not look inside a template.
                    let message = frame
                        .replace("data: ", "")
                        .replace("<template ", "<div template ")
                        .replace("</template>", "</div>");
                    if heard.send(message).is_err() {
                        return;
                    }
                }
            }
        });
        Self(messages)
    }

    async fn next(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(10), self.0.recv())
            .await
            .expect("a message arrives")
            .expect("the page stays open")
    }

    /// The first message in which `selector` finds `text`.
    async fn wait_for(&mut self, selector: &str, text: &str) -> String {
        let found = async {
            loop {
                let message = self.next().await;
                if texts(&message, selector).contains(&text.to_owned()) {
                    return message;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), found)
            .await
            .unwrap_or_else(|_| panic!("{selector} never shows {text}"))
    }
}

#[tokio::test]
async fn score_region_updates_for_one_slate_and_not_another() {
    let app = TestApp::live().await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    let live = LiveWeek::regular_season(app.nfl.season());
    let alpha = Player {
        espn_id: Some("1001".into()),
        ..factories::player_at("00-A", "Alpha Runner", "RB")
    };

    // The other contest is a week 1 game with the same teams and kickoff.
    let week1 = SeasonWeek {
        week: Week(1),
        ..live.season_week
    };
    let in_week1 = |game: &Game| Game {
        game_id: "2026_01_BUF_KC".into(),
        season_week: week1,
        ..game.clone()
    };
    publish_slate(&app, week1, &[in_week1(&live.scheduled[0])], &[]).await;
    let other_game = [in_week1(&live.current[0])];
    let other = publish_slate(&app, week1, &other_game, &[]).await;
    // The live slate is the current one: the latest week, without official stats.
    let slate = publish_live_slate(&app, &live, slice::from_ref(&alpha)).await;
    // The player is projected for 6 points.
    app.espn.project(&Projections {
        season_week: live.season_week,
        player: &alpha,
        rushing_yards: 60.0,
        defense: TeamAbbr::BUF,
        sacks: 0.0,
    });
    app.nfl.start_background_tasks();
    app.wait_until(|snapshot| {
        snapshot
            .player(&slate, &NflPlayerId("00-A".into()))
            .is_some_and(|player| player.projected_points.is_some())
    })
    .await;
    let entry_id = factories::full_entry(&app.pool, slate, team.team.id, "00-A").await;
    let other_entry = factories::full_entry(&app.pool, other, team.team.id, "00-A").await;

    let session = sign_in(&app, &team.owner).await;
    let events = async |slate: SlateId| {
        let uri = format!("/contests/{}/events?league_id={}", slate.0, team.league.id);
        OpenPage::load(&app, &uri, &session).await
    };
    let row = |slate: SlateId, entry: i64| {
        format!(
            r#"[template][data-rankings-snapshot="contest-{}-entries"] [data-ranking-id="{entry}"]"#,
            slate.0
        )
    };
    let entry_row = row(slate, entry_id);
    let points = format!("{entry_row} [data-ranking-points]");
    let projected = format!(r#"{entry_row} [title="Live projection"]"#);
    let list_swaps = r##"[hx-swap-oob^="innerHTML:#contest-"]"##;

    let mut live_page = events(slate).await;
    let first = live_page.next().await;
    assert_eq!(
        text_of(&first, &points),
        "",
        "no live score before the event"
    );
    assert!(texts(&first, list_swaps).is_empty(), "{first}");
    assert_eq!(
        texts(
            &first,
            &format!("#contest-{}-entry-{entry_id}-score", slate.0)
        )
        .len(),
        1,
        "initial fragment carries the score region: {first}"
    );
    let mut other_page = events(other).await;
    let other_row = row(other, other_entry);
    assert_eq!(texts(&other_page.next().await, &other_row).len(), 1);

    let report = |rushing_yards| {
        let line = PlayerLine {
            player: &alpha,
            rushing_yards,
        };
        app.espn.report(&live.current[0], &[line]);
    };
    report(100);

    let changed = live_page.wait_for(&points, "23.00").await;
    assert_eq!(
        text_of(&changed, &projected),
        "28.50",
        "the projection adds 55/60 of the pregame line to the points"
    );
    assert!(
        text_of(&changed, &entry_row).ends_with(" 23.00 28.50"),
        "no PROJ label: {changed}"
    );
    assert!(!changed.contains("minutes-meter"), "{changed}");
    assert!(texts(&changed, list_swaps).is_empty(), "{changed}");

    // Unresolved picks hold a full game each; RB1 and the KC defense count
    // their game's 55 minutes left (Q1, 10:00).
    let lineup = crate::entries::store::by_id(app.state.db.reader(), EntryId(entry_id))
        .await
        .unwrap()
        .expect("entry")
        .lineup;
    let now = OffsetDateTime::now_utc();
    let score = crate::live::score_lineup(&app.nfl.snapshot(), slate, &lineup, now);
    assert_eq!(score.minutes_remaining, 7.0 * 60.0 + 2.0 * 55.0);

    let page = app.get(&format!("/entries/{entry_id}")).await.text();
    let summary = format!("#entry-{entry_id}-score-summary");
    assert_eq!(
        text_of(&page, &format!(r#"{summary} [title="Live projection"]"#)),
        "28.50",
        "the entry summary shows the live projection"
    );
    assert!(
        text_of(&page, &summary).ends_with(" 23.00 28.50"),
        "the entry summary has no minutes left or PROJ label: {page}"
    );
    assert_eq!(
        texts(&page, &format!("#entry-{entry_id}-rb1-points > *")),
        ["13.00", "18.50"],
        "the player projection sits under the actual score, on one line with the delta"
    );

    // An unchanged box score renders the same fragment, so no frame is sent;
    // the next change still arrives.
    app.espn.wait_for_polls().await;
    app.espn.set_clock("5:00 - 1st");
    let changed = live_page.next().await;
    assert_eq!(text_of(&changed, &projected), "28.00");
    assert_eq!(
        text_of(&changed, &points),
        "23.00",
        "a projection-only change sends a frame with the points unchanged"
    );
    report(150);
    assert_eq!(text_of(&live_page.next().await, &points), "28.00");
    app.espn.wait_for_polls().await;

    // The new name reaches both pages with the next upload. Neither heard anything before it.
    sqlx::query("UPDATE fantasy_teams SET name = 'The Marker'")
        .execute(&app.pool)
        .await
        .unwrap();
    upload_slate(&app, week1, &other_game, &[]).await;
    for (page, row) in [(&mut live_page, &entry_row), (&mut other_page, &other_row)] {
        let next = page.next().await;
        assert!(text_of(&next, row).contains("The Marker"), "{next}");
    }
}

#[tokio::test]
async fn player_stream_filters_by_position_and_spaces_its_frames() {
    let app = TestApp::live().await;
    let team = factories::team(&app.pool, TeamOptions::default()).await;
    let live = LiveWeek::regular_season(app.nfl.season());
    let player = |gsis, espn_id: &str, name, position| Player {
        espn_id: Some(espn_id.into()),
        ..factories::player_at(gsis, name, position)
    };
    let players = [
        player("00-A", "1001", "Alpha Runner", "RB"),
        player("00-B", "1002", "Bravo Catcher", "WR"),
    ];
    let slate = publish_live_slate(&app, &live, &players).await;
    let session = sign_in(&app, &team.owner).await;
    app.nfl.start_background_tasks();
    let alpha_has = async |rushing_yards, points| {
        let line = |player, rushing_yards| PlayerLine {
            player,
            rushing_yards,
        };
        let lines = [line(&players[0], rushing_yards), line(&players[1], 100)];
        app.espn.report(&live.current[0], &lines);
        app.wait_until(|snapshot| {
            let id = NflPlayerId("00-A".into());
            snapshot
                .player_score(&slate, &id, OffsetDateTime::now_utc())
                .points
                == Some(points)
        })
        .await;
    };
    alpha_has(100, 13.0).await;

    let list = format!("/contests/{}/players", slate.0);
    assert!(app.get(&list).await.text().contains("Bravo Catcher"));
    let filtered = format!("{list}?position=RB");
    let page = app.get(&filtered).await.text();
    let events_url = page
        .split_once("hx-sse:connect=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(url, _)| url.replace("&#38;", "&"))
        .expect("the live page subscribes to its stream");
    let mut open_page = OpenPage::load(&app, &events_url, &session).await;

    let shows_only_alpha = |message: &str, points: &str| {
        let rows = format!(
            r#"[template][data-rankings-snapshot="contest-{}-players"] [data-ranking-id]"#,
            slate.0
        );
        let rows = texts(message, &rows);
        assert_eq!(
            rows.len(),
            1,
            "only the filtered position streams: {rows:?}"
        );
        assert!(rows[0].contains("Alpha Runner"), "{rows:?}");
        assert_eq!(text_of(message, "summary .pick-pts-text"), points);
        let back = urlencoding::encode(&filtered);
        let link = format!(r#"[href="{list}/00-A?back={back}"]"#);
        assert_eq!(
            text_of(message, &link),
            "Player details →",
            "a refreshed card still closes back to the filtered list"
        );
    };
    shows_only_alpha(&open_page.next().await, "13.00");

    for (waiting, newest, shown) in [
        ((150, 18.0), (170, 20.0), "20.00"),
        ((180, 21.0), (190, 22.0), "22.00"),
    ] {
        alpha_has(waiting.0, waiting.1).await;
        app.espn.wait_for_polls().await;
        alpha_has(newest.0, newest.1).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::time::resume();
        // The next thing the page hears: the waiting score was never sent.
        shows_only_alpha(&open_page.next().await, shown);
    }
}
