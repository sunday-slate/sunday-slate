use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use nfl_model::TeamAbbr;

use crate::Projections;

const PROJECTIONS: &str = "/getNFLProjections";
const SALARIES: &str = "/getNFLDFS";

/// One row of a salary list.
pub struct Tank01Salary<'a> {
    /// Empty for a defense.
    pub espn_id: &'a str,
    pub name: &'a str,
    pub team: TeamAbbr,
    pub position: &'a str,
    pub salary: u32,
}

/// Tank01 with the answers a test has set. It answers 404 to any other request.
pub struct FakeTank01 {
    server: MockServer,
    data: Arc<Mutex<Data>>,
}

#[derive(Default)]
struct Data {
    projections: Option<Value>,
    salaries: Option<Value>,
    salaries_on: HashMap<String, Value>,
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
                    PROJECTIONS => data.projections.clone(),
                    SALARIES => request
                        .url
                        .query_pairs()
                        .find(|(name, _)| name == "date")
                        .and_then(|(_, date)| data.salaries_on.get(date.as_ref()).cloned())
                        .or_else(|| data.salaries.clone()),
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

    pub async fn request_count(&self) -> usize {
        self.server
            .received_requests()
            .await
            .expect("requests are recorded")
            .len()
    }

    /// Replaces the FanDuel list of every day without its own. An empty one is answered like a
    /// day without a list.
    pub fn list_salaries(&self, salaries: &[Tank01Salary]) {
        self.data.lock().unwrap().salaries = Some(salary_list(salaries));
    }

    /// Replaces the FanDuel list of one day, written `YYYYMMDD`.
    pub fn list_salaries_on(&self, date: &str, salaries: &[Tank01Salary]) {
        let list = salary_list(salaries);
        self.data
            .lock()
            .unwrap()
            .salaries_on
            .insert(date.into(), list);
    }

    /// Answers requests for the FanDuel list with an error.
    pub fn refuse_salaries(&self) {
        self.data.lock().unwrap().salaries = None;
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
}

fn salary_list(salaries: &[Tank01Salary]) -> Value {
    if salaries.is_empty() {
        return json!({});
    }
    let list: Vec<Value> = salaries
        .iter()
        .map(|row| {
            json!({
                "longName": row.name,
                "playerID": row.espn_id,
                "pos": row.position,
                "salary": row.salary.to_string(),
                "team": row.team.as_str(),
            })
        })
        .collect();
    json!({"fanduel": list})
}
