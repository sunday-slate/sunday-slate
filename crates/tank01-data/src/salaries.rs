use nfl_model::{DfsPosition, EspnPlayerId, TeamAbbr};
use serde_json::{Map, Value};
use time::Date;
use time::macros::format_description;

use crate::client::Tank01Client;
use crate::error::LiveProviderError;
use crate::projections::{team, text};

const SALARIES_ENDPOINT: &str = "getNFLDFS";

/// One FanDuel salary in Tank01's list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedSalary {
    /// `None` for a defense.
    pub espn_id: Option<EspnPlayerId>,
    pub name: String,
    pub team: TeamAbbr,
    pub position: DfsPosition,
    pub salary: u32,
}

impl Tank01Client {
    /// The FanDuel list Tank01 took on `date`. Empty until it has one.
    pub async fn fanduel_salaries(
        &self,
        date: Date,
    ) -> Result<Vec<ListedSalary>, LiveProviderError> {
        let date = date
            .format(format_description!("[year][month][day]"))
            .expect("a date has these parts");
        let response = self
            .get(
                SALARIES_ENDPOINT,
                &[("date", &date), ("includeTeamDefense", "true")],
            )
            .await?;
        let body = response
            .get("body")
            .and_then(Value::as_object)
            .ok_or_else(|| LiveProviderError::Normalization {
                message: "salaries body missing".into(),
            })?;
        Ok(body
            .get("fanduel")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .filter_map(salary)
            .collect())
    }
}

fn salary(row: &Map<String, Value>) -> Option<ListedSalary> {
    Some(ListedSalary {
        espn_id: text(row, "playerID").map(|id| EspnPlayerId(id.into())),
        name: text(row, "longName")?.into(),
        team: text(row, "team").and_then(team)?,
        position: position(text(row, "pos")?),
        salary: text(row, "salary")?.parse().ok()?,
    })
}

/// Tank01 has the NFL position. FanDuel's lists have long snappers as TE, defensive players as
/// WR and most fullbacks as RB.
fn position(nfl_position: &str) -> DfsPosition {
    match nfl_position {
        "FB" => DfsPosition::Rb,
        "LS" => DfsPosition::Te,
        other => other.parse().unwrap_or(DfsPosition::Wr),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::date;
    use utils::Secret;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::Tank01Config;

    async fn salaries(answer: Value) -> Result<Vec<ListedSalary>, LiveProviderError> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLDFS"))
            .and(query_param("date", "20270105"))
            .and(query_param("includeTeamDefense", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
        let config = Tank01Config::new(Secret::new("key")).with_base_url(server.uri());
        Tank01Client::new(config)
            .unwrap()
            .fanduel_salaries(date!(2027 - 01 - 05))
            .await
    }

    #[tokio::test]
    async fn reads_the_fanduel_list_with_fanduels_positions() {
        let row = |id: &str, pos: &str| {
            json!({"longName": "Some Name", "playerID": id, "pos": pos,
                   "salary": "5700", "team": "WSH", "teamID": "32"})
        };
        let list = salaries(json!({"statusCode": 200, "body": {
            "date": "20270105",
            "draftkings": [row("9", "QB")],
            "fanduel": [
                row("1", "QB"), row("2", "FB"), row("3", "LS"), row("4", "CB"), row("", "DEF"),
            ],
        }}))
        .await
        .unwrap();

        assert_eq!(
            list[0],
            ListedSalary {
                espn_id: Some(EspnPlayerId("1".into())),
                name: "Some Name".into(),
                team: TeamAbbr::WAS,
                position: DfsPosition::Qb,
                salary: 5700,
            }
        );
        let positions: Vec<_> = list.iter().map(|row| row.position).collect();
        assert_eq!(
            positions,
            [
                DfsPosition::Qb,
                DfsPosition::Rb,
                DfsPosition::Te,
                DfsPosition::Wr,
                DfsPosition::Dst
            ]
        );
        assert_eq!(list[4].espn_id, None);
    }

    #[tokio::test]
    async fn a_day_without_a_list_is_empty() {
        let list = salaries(json!({
            "statusCode": 200, "body": {}, "error": "No DFS salaries found for 20270105",
        }))
        .await;
        assert_eq!(list, Ok(vec![]));
    }
}
