//! Live projections from a real Tank01 capture of SF at LAC, 2026 week 15,
//! served through the Tank01 client the live poller uses.

use std::collections::BTreeMap;
use std::sync::Arc;

use nfl_model::{LiveScoreProvider, NflPlayerId, to_eastern};
use serde_json::Value;
use tank01_data::{PollEvent, PollRequest, Tank01Client, Tank01Config};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use utils::Secret;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::identity::LiveIdentityIndex;
use super::reducer::{LiveSlateSnapshot, SnapshotReducer};
use super::{PickScore, live_game};
use crate::slates::SlateId;
use crate::test::factories;
use crate::{
    Game, InjuryDesignation, LiveGame, LiveGamePhase, Player, Season, SeasonWeek, TeamAbbr, Week,
};

const FRAMES: &str =
    include_str!("../../../tank01-data/tests/fixtures/tank01_sf_lac_live_bodies.ndjson");
const KICKOFF: OffsetDateTime = datetime!(2026-12-18 01:15 UTC);
const PREGAME: Option<f64> = Some(10.0);
const OUT: Option<InjuryDesignation> = Some(InjuryDesignation::Out);

struct Frame {
    kind: String,
    endpoint: String,
    requested_at: OffsetDateTime,
    body: Value,
}

fn frames() -> Vec<Frame> {
    FRAMES
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).expect("fixture line");
            let text = |key: &str| record[key].as_str().expect(key).to_owned();
            let (kind, endpoint) = (text("kind"), text("endpoint"));
            let requested_at =
                OffsetDateTime::parse(&text("requested_at"), &Rfc3339).expect("requested_at");
            Frame {
                kind,
                endpoint,
                requested_at,
                body: record["body"].take(),
            }
        })
        .collect()
}

struct TrackedPlayer {
    espn_id: &'static str,
    name: &'static str,
    team: TeamAbbr,
    position: &'static str,
}

const MCCAFFREY: TrackedPlayer = TrackedPlayer {
    espn_id: "3117251",
    name: "Christian McCaffrey",
    team: TeamAbbr::SF,
    position: "RB",
};
/// Has no box-score row until the second half.
const MCCONKEY: TrackedPlayer = TrackedPlayer {
    espn_id: "4612826",
    name: "Ladd McConkey",
    team: TeamAbbr::LAC,
    position: "WR",
};
/// Listed inactive for this game by Tank01's inactive list.
const COOKS: TrackedPlayer = TrackedPlayer {
    espn_id: "16731",
    name: "Brandin Cooks",
    team: TeamAbbr::SF,
    position: "WR",
};

impl TrackedPlayer {
    fn id(&self) -> NflPlayerId {
        NflPlayerId(format!("00-{}", self.espn_id))
    }

    fn player(&self) -> Player {
        Player {
            espn_id: Some(self.espn_id.into()),
            position: Some(self.position.into()),
            latest_team: Some(self.team),
            ..factories::player(&self.id().0, self.name)
        }
    }
}

/// Replays the capture's frames, in order, through a Tank01 client and the
/// live reducer.
struct Replay {
    server: MockServer,
    client: Tank01Client,
    reducer: SnapshotReducer,
    game: LiveGame,
}

impl Replay {
    async fn new() -> Self {
        let game = Game {
            season_week: SeasonWeek {
                season: Season(2026),
                week: Week(15),
            },
            home_team: TeamAbbr::LAC,
            away_team: TeamAbbr::SF,
            ..factories::game_at("2026_15_SF_LAC", 15, KICKOFF)
        };
        let live = live_game(&game).expect("kickoff");
        assert_eq!(live.tank01_game_id, "20261217_SF@LAC");
        let players = [MCCAFFREY, MCCONKEY, COOKS].map(|player| player.player());
        let identity = Arc::new(LiveIdentityIndex::from_sources(&players, &[]));
        let server = MockServer::start().await;
        let client = Tank01Client::new(
            Tank01Config::new(Secret::new("test-key")).with_base_url(server.uri()),
        )
        .expect("client");
        Self {
            reducer: SnapshotReducer::new(
                SlateId(1),
                vec![game],
                identity,
                KICKOFF - time::Duration::hours(1),
            ),
            server,
            client,
            game: live,
        }
    }

    async fn apply(&mut self, frame: &Frame) -> LiveSlateSnapshot {
        self.server.reset().await;
        let (key, value) = match frame.endpoint.as_str() {
            "getNFLScoresOnly" => ("gameDate", "20261217"),
            _ => ("gameID", "20261217_SF@LAC"),
        };
        Mock::given(method("GET"))
            .and(path(format!("/{}", frame.endpoint)))
            .and(query_param(key, value))
            .respond_with(ResponseTemplate::new(200).set_body_json(&frame.body))
            .expect(1)
            .mount(&self.server)
            .await;
        let request = PollRequest {
            endpoint: frame.endpoint.clone(),
            query: BTreeMap::new(),
        };
        let event = match frame.endpoint.as_str() {
            "getNFLScoresOnly" => PollEvent::Scoreboard {
                sequence: 1,
                request,
                response: self.client.scoreboard(to_eastern(KICKOFF).date()).await,
            },
            "getNFLBoxScore" => PollEvent::BoxScore {
                sequence: 1,
                game: self.game.clone(),
                request,
                play_by_play: false,
                changed: true,
                response: self.client.box_score(&self.game, false).await,
            },
            endpoint => panic!("unexpected endpoint {endpoint}"),
        };
        self.server.verify().await;
        self.reducer.apply(&event, std::slice::from_ref(&self.game));
        self.reducer.snapshot()
    }
}

fn score(
    snapshot: &LiveSlateSnapshot,
    player: &TrackedPlayer,
    injury: Option<InjuryDesignation>,
    frame: &Frame,
) -> PickScore {
    snapshot.player_score(&player.id(), PREGAME, injury, frame.requested_at)
}

fn assert_close(actual: Option<f64>, expected: f64, label: &str) {
    let actual = actual.unwrap_or_else(|| panic!("{label}: no value"));
    assert!(
        (actual - expected).abs() < 1e-6,
        "{label}: {actual} != {expected}"
    );
}

#[tokio::test]
async fn real_capture_projects_live_points_through_the_game() {
    let mut replay = Replay::new().await;
    let mut kinds = Vec::new();
    for frame in frames() {
        let snapshot = replay.apply(&frame).await;
        let mccaffrey = score(&snapshot, &MCCAFFREY, None, &frame);
        let mcconkey = score(&snapshot, &MCCONKEY, None, &frame);
        let cooks = score(&snapshot, &COOKS, OUT, &frame);
        let state = &snapshot.game_states["2026_15_SF_LAC"];
        match frame.kind.as_str() {
            "pregame_scoreboard" => {
                assert_eq!(state.phase, LiveGamePhase::Scheduled);
                for pick in [&mccaffrey, &mcconkey, &cooks] {
                    assert_eq!(pick.points, Some(0.0));
                    assert_eq!(
                        pick.projected_points, PREGAME,
                        "before kickoff even an Out player keeps the pregame line"
                    );
                }
            }
            "live_scoreboard" => {
                assert_eq!(state.phase, LiveGamePhase::InProgress);
                assert_eq!(
                    state.period.as_deref(),
                    Some("1st"),
                    "the scoreboard's period sits in its line score"
                );
                assert_eq!(mccaffrey.minutes_remaining, 60.0);
                assert_eq!(cooks.projected_points, Some(0.0), "Out once kicked off");
            }
            "kickoff" => {
                assert_eq!(mccaffrey.points, Some(0.0));
                assert_eq!(
                    mccaffrey.projected_points, PREGAME,
                    "no row before his first touch"
                );
                assert_eq!(cooks.projected_points, Some(0.0));
            }
            "first_quarter" => {
                // 1st 2:29 leaves 47:29 of 60 minutes.
                let minutes = 45.0 + 149.0 / 60.0;
                assert_close(Some(mccaffrey.minutes_remaining), minutes, "Q1 minutes");
                // Tank01: 14.5 points so far, 29.43 projected.
                assert_close(mccaffrey.points, 14.5, "McCaffrey's points");
                assert_close(
                    mccaffrey.projected_points,
                    29.43,
                    "our points plus Tank01's rest of game",
                );
                assert_close(
                    mcconkey.projected_points,
                    10.0 * minutes / 60.0,
                    "no row yet: the unplayed share of the pregame line",
                );
                assert_eq!(mcconkey.points, Some(0.0));
                assert_eq!(cooks.projected_points, Some(0.0));
            }
            "halftime" => {
                assert_eq!(mcconkey.minutes_remaining, 30.0);
                assert!(frame.body["playerStats"].get(MCCONKEY.espn_id).is_none());
                assert_close(mcconkey.projected_points, 5.0, "half the pregame line");
                assert_eq!(cooks.projected_points, Some(0.0));
            }
            "end_of_third" => {
                assert_eq!(
                    mccaffrey.minutes_remaining, 15.0,
                    "between quarters Tank01 sends no clock"
                );
                // Tank01: 2.2 points so far, 5.17 projected.
                assert_close(mcconkey.points, 2.2, "McConkey's points");
                assert_close(
                    mcconkey.projected_points,
                    5.17,
                    "Tank01 takes over once he has a row",
                );
                let defense =
                    snapshot.defense_score(&TeamAbbr::SF, PREGAME, None, frame.requested_at);
                assert_close(
                    defense.projected_points,
                    defense.points.expect("points") + 10.0 * 15.0 / 60.0,
                    "a defense adds the last quarter's share of its pregame line",
                );
            }
            "final" => {
                assert_eq!(state.phase, LiveGamePhase::Final);
                for pick in [&mccaffrey, &mcconkey] {
                    assert_eq!(pick.minutes_remaining, 0.0);
                    assert_eq!(
                        pick.projected_points, pick.points,
                        "final projects its points"
                    );
                }
                assert_eq!(cooks.points, Some(0.0));
                assert_eq!(cooks.projected_points, Some(0.0));
                assert_close(
                    mccaffrey.points,
                    24.7 + 3.0,
                    "Tank01's 24.7 plus our 100-yard bonus",
                );
                let lac = snapshot.defense_score(&TeamAbbr::LAC, PREGAME, None, frame.requested_at);
                assert_close(
                    lac.points,
                    13.0,
                    "2 sacks, an interception, a fumble recovery, a blocked FG returned \
                     for a TD, and 31 allowed",
                );
                let sf = snapshot.defense_score(&TeamAbbr::SF, PREGAME, None, frame.requested_at);
                assert_close(
                    sf.points,
                    9.0,
                    "4 sacks, 2 recoveries, and 15 allowed without the return TD",
                );
            }
            kind => panic!("unexpected fixture kind {kind}"),
        }
        kinds.push(frame.kind);
    }
    assert_eq!(
        kinds,
        [
            "pregame_scoreboard",
            "live_scoreboard",
            "kickoff",
            "first_quarter",
            "halftime",
            "end_of_third",
            "final"
        ]
    );
}
