use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nfl_model::{Game, Player, SeasonWeek, TeamAbbr, to_eastern};
use serde_json::{Map, Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const SCOREBOARD: &str = "/getNFLScoresOnly";
const BOX_SCORE: &str = "/getNFLBoxScore";
const INJURIES: &str = "/getNFLInjuriesByDate";
const PROJECTIONS: &str = "/getNFLProjections";

/// Tank01 with the answers a test has set. It answers 404 to any other request.
pub struct FakeTank01 {
    server: MockServer,
    data: Arc<Mutex<Data>>,
}

#[derive(Default)]
struct Data {
    /// By Tank01's game id, which starts with the date.
    box_scores: BTreeMap<String, Value>,
    injuries: Vec<Value>,
    projections: Option<Value>,
}

/// A player's line in a box score.
pub struct PlayerLine<'a> {
    /// Must have an ESPN id and a team.
    pub player: &'a Player,
    pub rushing_yards: u32,
    /// Tank01's own count of the points so far and its estimate of the final ones.
    pub points: f64,
    pub projected_points: f64,
}

/// One week's pregame projections. Everything they do not name is zero.
pub struct Projections<'a> {
    pub season_week: SeasonWeek,
    /// Must have an ESPN id.
    pub player: &'a Player,
    pub rushing_yards: f64,
    /// Allows 10 points.
    pub defense: TeamAbbr,
    pub sacks: f64,
}

impl FakeTank01 {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let data: Arc<Mutex<Data>> = Arc::default();

        let answers = Arc::clone(&data);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let data = answers.lock().unwrap();
                let body = match request.url.path() {
                    SCOREBOARD => Some(data.scoreboard(&query(request, "gameDate"))),
                    BOX_SCORE => data.box_scores.get(&query(request, "gameID")).cloned(),
                    INJURIES => Some(json!({"injList": data.injuries})),
                    PROJECTIONS => data.projections.clone(),
                    _ => None,
                };
                match body {
                    Some(body) => ResponseTemplate::new(200)
                        .set_body_json(json!({"statusCode": 200, "body": body})),
                    None => ResponseTemplate::new(404),
                }
            })
            .mount(&server)
            .await;

        Self { server, data }
    }

    /// The address to use as `Tank01Config::api_base_url`.
    pub fn uri(&self) -> String {
        self.server.uri()
    }

    /// From now on `game` is in its first quarter with 10:00 on the clock. The home team
    /// leads 7–0, and only `players` have done anything.
    pub fn report(&self, game: &Game, players: &[PlayerLine]) {
        let id = game_id(game);
        let (home, away) = (game.home_team.as_str(), game.away_team.as_str());
        let players: Map<String, Value> = players.iter().map(player_stats).collect();
        let box_score = json!({
            "gameID": id,
            "gameStatus": "Live - In Progress",
            "gameStatusCode": "1",
            "currentPeriod": "1st",
            "gameClock": "10:00",
            "home": home,
            "homePts": "7",
            "away": away,
            "awayPts": "0",
            "DST": {"home": defense(home, "0"), "away": defense(away, "7")},
            "teamStats": {"home": team_stats(home), "away": team_stats(away)},
            "playerStats": players,
        });
        self.data.lock().unwrap().box_scores.insert(id, box_score);
    }

    /// Puts `player` on the injury report as questionable.
    pub fn report_questionable(&self, player: &Player) {
        self.data.lock().unwrap().injuries.push(json!({
            "playerID": player.espn_id,
            "longName": player.full_name,
            "team": player.latest_team.map(|team| team.as_str().to_owned()),
            "pos": player.position,
            "designation": "Q",
        }));
    }

    /// Replaces the projections. Every week's request gets them, and the server ignores
    /// another week's.
    pub fn project(&self, projections: &Projections) {
        let espn_id = projections.player.espn_id.as_deref().expect("an ESPN id");
        let team = projections.defense.as_str();
        self.data.lock().unwrap().projections = Some(json!({
            "season": projections.season_week.season.to_string(),
            "week": projections.season_week.week.0.to_string(),
            "playerProjections": {espn_id: {
                "playerID": espn_id,
                "longName": projections.player.full_name,
                "Rushing": {"rushYds": projections.rushing_yards.to_string()},
            }},
            "teamDefenseProjections": {team: {
                "teamAbv": team,
                "sacks": projections.sacks.to_string(),
                "ptsAgainst": "10",
            }},
        }));
    }

    /// Waits until the server has asked for box scores ten more times.
    pub async fn wait_for_polls(&self) {
        let wanted = self.box_score_requests().await + 10;
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.box_score_requests().await < wanted {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("live games are polled");
    }

    pub async fn request_count(&self) -> usize {
        self.requests().await.len()
    }

    async fn box_score_requests(&self) -> usize {
        self.requests()
            .await
            .iter()
            .filter(|request| request.url.path() == BOX_SCORE)
            .count()
    }

    async fn requests(&self) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("requests are recorded")
    }
}

impl Data {
    fn scoreboard(&self, date: &str) -> Value {
        let games: Map<String, Value> = self
            .box_scores
            .iter()
            .filter(|(id, _)| id.starts_with(date))
            .map(|(id, game)| (id.clone(), game.clone()))
            .collect();
        games.into()
    }
}

fn query(request: &Request, name: &str) -> String {
    let (_, value) = request
        .url
        .query_pairs()
        .find(|(key, _)| key == name)
        .expect("Tank01 needs this parameter");
    value.into_owned()
}

fn game_id(game: &Game) -> String {
    let kickoff = to_eastern(game.kickoff.expect("a reported game has a kickoff time"));
    format!(
        "{}{:02}{:02}_{}@{}",
        kickoff.year(),
        u8::from(kickoff.month()),
        kickoff.day(),
        game.away_team.as_str(),
        game.home_team.as_str()
    )
}

fn defense(team: &str, points_allowed: &str) -> Value {
    json!({
        "teamAbv": team, "ptsAllowed": points_allowed, "defTD": "0", "sacks": "0",
        "defensiveInterceptions": "0", "fumblesRecovered": "0", "safeties": "0",
    })
}

fn team_stats(team: &str) -> Value {
    json!({
        "teamAbv": team, "blockedFG": "0", "blockedPunt": "0", "blockedXP": "0",
        "defensiveTwoPointConversionReturns": "0",
    })
}

fn player_stats(line: &PlayerLine) -> (String, Value) {
    let espn_id = line.player.espn_id.clone().expect("an ESPN id");
    let stats = json!({
        "playerID": espn_id,
        "longName": line.player.full_name,
        "teamAbv": line.player.latest_team.expect("a team").as_str(),
        "Rushing": {"carries": "10", "rushYds": line.rushing_yards.to_string(), "rushTD": "0"},
        "fantasyPoints": line.points.to_string(),
        "fantasyPoints_liveProjection": line.projected_points.to_string(),
    });
    (espn_id, stats)
}
