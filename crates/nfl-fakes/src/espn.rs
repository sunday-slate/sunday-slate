use std::sync::{Arc, Mutex};
use std::time::Duration;

use nfl_model::{Game, Player, SeasonWeek, TeamAbbr};
use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{PlayerLine, Projections};

const FANTASY: &str = "/apis/v3/games/ffl/seasons/";
const SCOREBOARD: &str = "/apis/site/v2/sports/football/nfl/scoreboard";
const INJURIES: &str = "/apis/site/v2/sports/football/nfl/injuries";

/// ESPN with the answers a test has set. It answers 404 to any other request.
pub struct FakeEspn {
    server: MockServer,
    data: Arc<Mutex<Data>>,
}

#[derive(Default)]
struct Data {
    fantasy: Option<Value>,
    scoreboard: Option<Value>,
    injuries: Option<Value>,
}

impl FakeEspn {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let data: Arc<Mutex<Data>> = Arc::default();

        let answers = Arc::clone(&data);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let data = answers.lock().unwrap();
                let body = match request.url.path() {
                    path if path.starts_with(FANTASY) && asks_for_player_info(request) => data
                        .fantasy
                        .as_ref()
                        .map(|answer| only_requested_projections(answer, request)),
                    SCOREBOARD => data.scoreboard.clone(),
                    INJURIES => data.injuries.clone(),
                    _ => None,
                };
                match body {
                    Some(body) => ResponseTemplate::new(200).set_body_json(body),
                    None => ResponseTemplate::new(404),
                }
            })
            .mount(&server)
            .await;

        Self { server, data }
    }

    /// The address to use for both of `EspnConfig`'s.
    pub fn uri(&self) -> String {
        self.server.uri()
    }

    /// Sets the fantasy game's answer, a recorded response.
    pub fn set_fantasy(&self, response: &str) {
        let response = serde_json::from_str(response).expect("a JSON response");
        self.data.lock().unwrap().fantasy = Some(response);
    }

    /// Sets the scoreboard's answer, a recorded response.
    pub fn set_scoreboard(&self, response: &str) {
        let response = serde_json::from_str(response).expect("a JSON response");
        self.data.lock().unwrap().scoreboard = Some(response);
    }

    /// Sets the injury list's answer, a recorded response.
    pub fn set_injuries(&self, response: &str) {
        let response = serde_json::from_str(response).expect("a JSON response");
        self.data.lock().unwrap().injuries = Some(response);
    }

    /// From now on `game` is the only one, in its first quarter with 10:00 on the clock. The
    /// home team leads 7–0, and only `players` have done anything.
    pub fn report(&self, game: &Game, players: &[PlayerLine]) {
        let sides = [(game.home_team, 0, "7"), (game.away_team, 7, "0")];
        let stats = |stats: Value| json!([{"id": "01401", "statSourceId": 0, "stats": stats}]);
        let players = players
            .iter()
            .map(|line| player(line.player, stats(json!({"24": line.rushing_yards}))));
        let defenses =
            sides.map(|(team, allowed, _)| defense(team, stats(json!({"120": allowed}))));
        let competitors = sides.map(
            |(team, _, score)| json!({"score": score, "team": {"id": team_id(team).to_string()}}),
        );
        let mut data = self.data.lock().unwrap();
        data.fantasy = Some(json!({"players": players.chain(defenses).collect::<Vec<_>>()}));
        data.scoreboard = Some(json!({"events": [{
            "id": "401",
            "status": {"type": {"state": "in", "shortDetail": "10:00 - 1st"}},
            "competitions": [{"competitors": competitors}],
        }]}));
    }

    /// Changes the clock of the reported game, for example to `"5:00 - 1st"`.
    pub fn set_clock(&self, clock: &str) {
        let mut data = self.data.lock().unwrap();
        let scoreboard = data.scoreboard.as_mut().expect("a reported game");
        scoreboard["events"][0]["status"]["type"]["shortDetail"] = clock.into();
    }

    /// Adds a player to the reported game who is out and has no stats.
    pub fn rule_out(&self, out: &Player) {
        let mut entry = player(out, json!([]));
        entry["player"]["injuryStatus"] = "OUT".into();
        let mut data = self.data.lock().unwrap();
        data.fantasy.as_mut().expect("a reported game")["players"]
            .as_array_mut()
            .expect("players")
            .push(entry);
    }

    /// From now on `player` is the only one, with this injury status and no stats.
    pub fn report_injury(&self, injured: &Player, status: &str) {
        let mut entry = player(injured, json!([]));
        entry["player"]["injuryStatus"] = status.into();
        self.data.lock().unwrap().fantasy = Some(json!({"players": [entry]}));
    }

    /// From now on ESPN has only these projections, and no stats.
    pub fn project(&self, projections: &Projections) {
        let SeasonWeek { season, week } = projections.season_week;
        let stats = |stats: Value| {
            let id = format!("11{season}{}", week.0);
            json!([{"id": id, "statSourceId": 1, "stats": stats}])
        };
        let players = [
            player(
                projections.player,
                stats(json!({"24": projections.rushing_yards})),
            ),
            defense(
                projections.defense,
                stats(json!({"99": projections.sacks, "120": 10})),
            ),
        ];
        self.data.lock().unwrap().fantasy = Some(json!({"players": players}));
    }

    /// Waits until the server has asked for live games ten more times.
    pub async fn wait_for_polls(&self) {
        let wanted = self.scoreboard_requests().await + 10;
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.scoreboard_requests().await < wanted {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("live games are polled");
    }

    pub async fn request_count(&self) -> usize {
        self.requests().await.len()
    }

    async fn scoreboard_requests(&self) -> usize {
        self.requests()
            .await
            .iter()
            .filter(|request| request.url.path() == SCOREBOARD)
            .count()
    }

    async fn requests(&self) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("requests are recorded")
    }

    /// Answers 404 to everything from now on.
    pub fn stop_answering(&self) {
        *self.data.lock().unwrap() = Data::default();
    }
}

fn player(player: &Player, stats: Value) -> Value {
    json!({"player": {
        "id": player.espn_id.as_deref().expect("an ESPN id").parse::<i64>().unwrap(),
        "firstName": player.full_name,
        "lastName": "",
        "defaultPositionId": 2,
        "proTeamId": team_id(player.latest_team.expect("a team")),
        "stats": stats,
    }})
}

fn defense(team: TeamAbbr, stats: Value) -> Value {
    json!({"player": {
        "id": -16000 - i64::from(team_id(team)),
        "firstName": team.as_str(),
        "lastName": "D/ST",
        "defaultPositionId": 16,
        "proTeamId": team_id(team),
        "stats": stats,
    }})
}

fn team_id(team: TeamAbbr) -> u8 {
    match team {
        TeamAbbr::BUF => 2,
        TeamAbbr::KC => 12,
        _ => panic!("add {}'s id at ESPN", team.as_str()),
    }
}

fn asks_for_player_info(request: &Request) -> bool {
    request
        .url
        .query_pairs()
        .any(|(key, value)| key == "view" && value == "kona_player_info_edit_draft_strategy")
}

/// ESPN sends a week's projections only when the filter names them.
fn only_requested_projections(answer: &Value, request: &Request) -> Value {
    let filter: Value = serde_json::from_slice(request.headers["x-fantasy-filter"].as_bytes())
        .expect("a JSON filter");
    let requested = &filter["players"]["filterStatsForTopScoringPeriodIds"]["additionalValue"];
    let mut answer = answer.clone();
    for entry in answer["players"].as_array_mut().expect("players") {
        entry["player"]["stats"]
            .as_array_mut()
            .expect("stats")
            .retain(|line| line["statSourceId"] == json!(0) || *requested == json!([line["id"]]));
    }
    answer
}
