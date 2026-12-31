use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::Projections;

const PROJECTIONS: &str = "/getNFLProjections";

/// Tank01 with the answers a test has set. It answers 404 to any other request.
pub struct FakeTank01 {
    server: MockServer,
    data: Arc<Mutex<Data>>,
}

#[derive(Default)]
struct Data {
    projections: Option<Value>,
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
