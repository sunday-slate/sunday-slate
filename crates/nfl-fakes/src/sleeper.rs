use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use nfl_model::{Game, Player, SeasonWeek, TeamAbbr};
use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::{PlayerLine, Projections};

/// Sleeper with the stats and projections a test has set, each for one week. It answers 404 to
/// any other request.
pub struct FakeSleeper {
    server: MockServer,
    /// By the first part of the path.
    data: Arc<Mutex<HashMap<&'static str, Week>>>,
}

struct Week {
    season_week: SeasonWeek,
    rows: Value,
}

impl FakeSleeper {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let data: Arc<Mutex<HashMap<&'static str, Week>>> = Arc::default();
        let answers = Arc::clone(&data);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let data = answers.lock().unwrap();
                data.iter()
                    .find(|(kind, week)| asks_for(request, kind, week.season_week))
                    .map_or(ResponseTemplate::new(404), |(_, week)| {
                        ResponseTemplate::new(200).set_body_json(&week.rows)
                    })
            })
            .mount(&server)
            .await;
        Self { server, data }
    }

    pub fn uri(&self) -> String {
        self.server.uri()
    }

    fn set(&self, kind: &'static str, season_week: SeasonWeek, rows: Value) {
        self.data
            .lock()
            .unwrap()
            .insert(kind, Week { season_week, rows });
    }

    /// Sets a week's stats, a recorded response.
    pub fn set_stats(&self, season_week: SeasonWeek, response: &str) {
        let rows = serde_json::from_str(response).expect("a JSON response");
        self.set("stats", season_week, rows);
    }

    /// Sets a week's projections, a recorded response.
    pub fn set_projections(&self, season_week: SeasonWeek, response: &str) {
        let rows = serde_json::from_str(response).expect("a JSON response");
        self.set("projections", season_week, rows);
    }

    /// From now on `game` is the only one. The home team leads 7–0, and only `players` have
    /// done anything.
    pub fn report(&self, game: &Game, players: &[PlayerLine]) {
        let players = players.iter().map(|line| {
            player(
                line.player,
                json!({"gp": 1.0, "rush_yd": line.rushing_yards}),
            )
        });
        let defenses = [(game.home_team, 0), (game.away_team, 7)]
            .map(|(team, allowed)| defense(team, json!({"gp": 1.0, "pts_allow": allowed})));
        self.set("stats", game.season_week, players.chain(defenses).collect());
    }

    /// Replaces the projections.
    pub fn project(&self, projections: &Projections) {
        let rows = json!([
            player(
                projections.player,
                json!({"gp": 1.0, "rush_yd": projections.rushing_yards}),
            ),
            defense(
                projections.defense,
                json!({"gp": 1.0, "sack": projections.sacks, "pts_allow": 10}),
            ),
        ]);
        self.set("projections", projections.season_week, rows);
    }

    /// Answers 404 to everything from now on.
    pub fn stop_answering(&self) {
        self.data.lock().unwrap().clear();
    }
}

/// The player's id at Sleeper is `sleeper-` and their GSIS id.
fn player(player: &Player, stats: Value) -> Value {
    json!({
        "player_id": format!("sleeper-{}", player.gsis_id),
        "player": {
            "first_name": player.full_name,
            "last_name": "",
            "position": player.position.as_deref().expect("a position"),
        },
        "team": player.latest_team.expect("a team").as_str(),
        "stats": stats,
    })
}

fn defense(team: TeamAbbr, stats: Value) -> Value {
    json!({
        "player_id": team.as_str(),
        "player": {"first_name": team.as_str(), "last_name": "", "position": "DEF"},
        "team": team.as_str(),
        "stats": stats,
    })
}

fn asks_for(request: &Request, kind: &str, week: SeasonWeek) -> bool {
    let (season_type, number) = match week.week.0 {
        regular @ 1..=18 => ("regular", regular),
        playoffs => ("post", playoffs - 18),
    };
    request.url.path() == format!("/{kind}/nfl/{}/{number}", week.season)
        && request
            .url
            .query_pairs()
            .any(|(key, value)| key == "season_type" && value == season_type)
}
