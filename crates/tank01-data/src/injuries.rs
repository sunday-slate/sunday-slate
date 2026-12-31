use nfl_model::{EspnPlayerId, InjuryDesignation, InjuryEntry, InjuryReport, TeamAbbr};
use serde::Deserialize;
use serde_json::Value;
use time::Date;

use crate::client::Tank01Client;
use crate::response::{LiveProviderError, ProviderOutcome, ProviderResponse};

const INJURIES_ENDPOINT: &str = "getNFLInjuriesByDate";

pub(crate) const COMPACT_DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year][month padding:zero][day padding:zero]");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBody {
    inj_list: Option<Vec<RawRow>>,
    inj_date: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRow {
    #[serde(rename = "playerID")]
    player_id: Option<String>,
    long_name: String,
    team: Option<String>,
    pos: Option<String>,
    designation: String,
}

impl Tank01Client {
    /// Keeps duplicate source rows.
    pub async fn current_injuries(&self) -> ProviderResponse<InjuryReport> {
        let observation = self.request(INJURIES_ENDPOINT, &[]).await;
        let parsed = Tank01Client::classify_http(&observation).and_then(Tank01Client::parse);
        match parsed {
            Ok(report) => Tank01Client::response(observation, ProviderOutcome::Value(report)),
            Err(LiveProviderError::Normalization { .. }) => Tank01Client::response(
                observation,
                ProviderOutcome::Pregame {
                    message: "injuries body unavailable".into(),
                },
            ),
            Err(error) => Tank01Client::response(observation, ProviderOutcome::Error(error)),
        }
    }

    fn parse(value: &Value) -> Result<InjuryReport, LiveProviderError> {
        let body = value
            .get("body")
            .filter(|body| body.is_object())
            .ok_or_else(|| LiveProviderError::Normalization {
                message: "injuries body missing".into(),
            })?;
        let raw = RawBody::deserialize(body).map_err(|error| LiveProviderError::Normalization {
            message: format!("injuries body malformed: {error}"),
        })?;
        let inj_list = raw
            .inj_list
            .ok_or_else(|| LiveProviderError::Normalization {
                message: "injList missing".into(),
            })?;

        Ok(InjuryReport {
            report_date: raw
                .inj_date
                .as_deref()
                .and_then(|raw| Date::parse(raw, COMPACT_DATE).ok()),
            entries: inj_list.iter().filter_map(map_row).collect(),
        })
    }
}

fn map_row(raw: &RawRow) -> Option<InjuryEntry> {
    let designation = match raw.designation.as_str() {
        "Q" => InjuryDesignation::Questionable,
        "D" => InjuryDesignation::Doubtful,
        "O" => InjuryDesignation::Out,
        "IR" => InjuryDesignation::InjuredReserve,
        other => {
            tracing::warn!(
                player = %raw.long_name,
                code = %other,
                "unknown injury designation; dropping row"
            );
            return None;
        }
    };
    let team = raw
        .team
        .as_deref()
        .map(str::trim)
        .filter(|team| !team.is_empty())
        .and_then(|team| team.parse::<TeamAbbr>().ok());
    let player_id = raw
        .player_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(|id| EspnPlayerId(id.into()));
    Some(InjuryEntry {
        espn_id: player_id,
        name: raw.long_name.clone(),
        team,
        position: raw.pos.clone(),
        designation,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::response::LiveProviderError;
    use utils::Secret;

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::Tank01Config;

    fn client(server: &MockServer) -> Tank01Client {
        Tank01Client::new(
            Tank01Config::new(Secret::new("secret-key"))
                .with_base_url(server.uri())
                .with_rapidapi_host("mock.rapidapi.example")
                .with_timeout(Duration::from_secs(5)),
        )
        .unwrap()
    }

    fn bodies() -> Vec<Value> {
        include_str!("../tests/fixtures/tank01_injury_bodies.ndjson")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let envelope: Value = serde_json::from_str(line).unwrap();
                envelope["body"].clone()
            })
            .collect()
    }

    #[tokio::test]
    async fn concrete_injuries_keep_every_normalized_row_in_source_order() {
        let server = MockServer::start().await;
        let body = bodies()[0].clone();
        Mock::given(method("GET"))
            .and(path("/getNFLInjuriesByDate"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_json(body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let response = client(&server).current_injuries().await;
        assert_eq!(response.http_status, Some(200));
        let report = match &response.outcome {
            ProviderOutcome::Value(report) => report,
            other => panic!("expected parsed injuries, got {other:?}"),
        };
        let observed: Vec<_> = report
            .entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.designation))
            .collect();
        assert_eq!(
            observed,
            [
                ("Matt Hennessy", InjuryDesignation::InjuredReserve),
                ("Cooper Kupp", InjuryDesignation::Questionable),
                ("Jalen Carter", InjuryDesignation::Out),
                ("Josh Allen", InjuryDesignation::Questionable),
                ("Cooper Kupp", InjuryDesignation::Doubtful),
            ],
            "every normalized row survives, including the conflicting duplicate, in source order"
        );
        assert_eq!(
            report.report_date,
            Some(time::macros::date!(2026 - 09 - 22))
        );

        let kupp = &report.entries[1];
        assert_eq!(kupp.espn_id, Some(EspnPlayerId("18538".into())));
        assert_eq!(kupp.team, Some(TeamAbbr::SEA));
        assert_eq!(kupp.position.as_deref(), Some("WR"));
    }

    #[tokio::test]
    async fn treats_body_without_inj_list_as_pregame() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLInjuriesByDate"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "statusCode": 200,
                "body": {}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let response = client(&server).current_injuries().await;
        assert!(
            matches!(&response.outcome, ProviderOutcome::Pregame { .. }),
            "expected pregame, got {:?}",
            response.outcome
        );
        let serialized = serde_json::to_string(&response).unwrap();
        assert!(!serialized.contains("secret-key"));
    }

    #[tokio::test]
    async fn surfaces_http_failures_as_provider_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLInjuriesByDate"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .expect(1)
            .mount(&server)
            .await;

        let response = client(&server).current_injuries().await;
        assert!(matches!(
            &response.outcome,
            ProviderOutcome::Error(LiveProviderError::Http { status: 500, .. })
        ));
    }
}
