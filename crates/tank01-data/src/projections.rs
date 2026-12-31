use nfl_model::{
    DefenseProjection, EspnPlayerId, PlayerProjection, ProjectedDefenseStats, ProjectedPlayerStats,
    ProjectionReport, SeasonWeek,
};
use serde_json::{Map, Value};

use crate::client::Tank01Client;
use crate::normalize::{display_value_opt, tank01_team};
use crate::response::{LiveProviderError, ProviderOutcome, ProviderResponse};

const PROJECTIONS_ENDPOINT: &str = "getNFLProjections";

impl Tank01Client {
    /// The league's pregame projections for one week. Tank01 keeps serving
    /// the pregame numbers after a game is played.
    pub async fn weekly_projections(
        &self,
        season_week: SeasonWeek,
    ) -> ProviderResponse<ProjectionReport> {
        let week = season_week.week.0.to_string();
        let season = season_week.season.0.to_string();
        let observation = self
            .request(
                PROJECTIONS_ENDPOINT,
                &[("week", &week), ("archiveSeason", &season)],
            )
            .await;
        let outcome = match Tank01Client::classify_http(&observation)
            .and_then(|value| parse(value, season_week))
        {
            Ok(report) => ProviderOutcome::Value(report),
            Err(error) => ProviderOutcome::Error(error),
        };
        Tank01Client::response(observation, outcome)
    }
}

fn parse(value: &Value, season_week: SeasonWeek) -> Result<ProjectionReport, LiveProviderError> {
    let invalid = |message: &str| LiveProviderError::Normalization {
        message: message.into(),
    };
    let body = value
        .get("body")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("projections body missing"))?;
    let labelled = |key: &str, expected: f64| {
        body.get(key)
            .and_then(as_number)
            .is_none_or(|value| value == expected)
    };
    if !labelled("season", season_week.season.0.into())
        || !labelled("week", season_week.week.0.into())
    {
        return Err(invalid("projections are for a different week"));
    }
    let players = body
        .get("playerProjections")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("playerProjections missing"))?;
    let defenses = body
        .get("teamDefenseProjections")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("teamDefenseProjections missing"))?;
    Ok(ProjectionReport {
        season_week,
        players: players
            .values()
            .filter_map(Value::as_object)
            .filter_map(player)
            .collect(),
        defenses: defenses
            .values()
            .filter_map(Value::as_object)
            .filter_map(defense)
            .collect(),
    })
}

fn player(row: &Map<String, Value>) -> Option<PlayerProjection> {
    let espn_id = text(row, "playerID")?;
    Some(PlayerProjection {
        espn_id: EspnPlayerId(espn_id),
        name: text(row, "longName").unwrap_or_default(),
        team: text(row, "team").and_then(|team| tank01_team(&team)),
        position: text(row, "pos"),
        stats: player_stats(row),
    })
}

/// One weekly row's stat line, shared by the league and single-player queries.
pub(crate) fn player_stats(row: &Map<String, Value>) -> ProjectedPlayerStats {
    let section = |name: &str, key: &str| {
        row.get(name)
            .and_then(Value::as_object)
            .map_or(0.0, |section| number(section, key))
    };
    ProjectedPlayerStats {
        passing_yards: section("Passing", "passYds"),
        passing_tds: section("Passing", "passTD"),
        passing_interceptions: section("Passing", "int"),
        rushing_yards: section("Rushing", "rushYds"),
        rushing_tds: section("Rushing", "rushTD"),
        receptions: section("Receiving", "receptions"),
        receiving_yards: section("Receiving", "recYds"),
        receiving_tds: section("Receiving", "recTD"),
        fumbles_lost: number(row, "fumblesLost"),
        two_point_conversions: number(row, "twoPointConversion"),
        special_teams_tds: 0.0,
        fumble_recovery_tds: 0.0,
    }
}

fn defense(row: &Map<String, Value>) -> Option<DefenseProjection> {
    let team = text(row, "teamAbv").and_then(|team| tank01_team(&team))?;
    Some(DefenseProjection {
        team,
        stats: ProjectedDefenseStats {
            sacks: number(row, "sacks"),
            interceptions: number(row, "interceptions"),
            fumble_recoveries: number(row, "fumbleRecoveries"),
            touchdowns: number(row, "defTD") + number(row, "returnTD"),
            safeties: number(row, "safeties"),
            blocked_kicks: number(row, "blockKick"),
            conversion_returns: 0.0,
            points_allowed: row.get("ptsAgainst").and_then(as_number),
        },
    })
}

pub(crate) fn text(row: &Map<String, Value>, key: &str) -> Option<String> {
    display_value_opt(row.get(key)?).map(|text| text.trim().to_owned())
}

fn number(row: &Map<String, Value>, key: &str) -> f64 {
    row.get(key).and_then(as_number).unwrap_or(0.0)
}

/// Tank01 sends numbers as strings.
pub(crate) fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|number: &f64| number.is_finite())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nfl_model::{Season, TeamAbbr, Week};
    use utils::Secret;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::Tank01Config;

    const WEEK: SeasonWeek = SeasonWeek {
        season: Season(2026),
        week: Week(16),
    };

    fn client(server: &MockServer) -> Tank01Client {
        Tank01Client::new(
            Tank01Config::new(Secret::new("secret-key"))
                .with_base_url(server.uri())
                .with_rapidapi_host("mock.rapidapi.example")
                .with_timeout(Duration::from_secs(5)),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn parses_player_and_defense_rows_with_tank01_team_codes() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLProjections"))
            .and(query_param("week", "16"))
            .and(query_param("archiveSeason", "2026"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                include_str!("../tests/fixtures/tank01_projections_body.json"),
                "application/json",
            ))
            .expect(1)
            .mount(&server)
            .await;

        let response = client(&server).weekly_projections(WEEK).await;
        let ProviderOutcome::Value(report) = response.outcome else {
            panic!("expected projections, got {:?}", response.outcome);
        };
        assert_eq!(report.season_week, WEEK);

        let stafford = report
            .players
            .iter()
            .find(|player| player.espn_id == EspnPlayerId("12483".into()))
            .expect("Stafford is projected");
        assert_eq!(stafford.team, Some(TeamAbbr::LA), "LAR maps to LA");
        assert_eq!(
            stafford.stats,
            ProjectedPlayerStats {
                passing_yards: 209.0,
                passing_tds: 1.4,
                passing_interceptions: 0.8,
                rushing_yards: 4.3,
                fumbles_lost: 0.2,
                two_point_conversions: 0.1,
                ..Default::default()
            }
        );
        let kicker = report
            .players
            .iter()
            .find(|player| player.name == "Nick Folk")
            .expect("a kicker row still parses");
        assert_eq!(kicker.stats, ProjectedPlayerStats::default());

        let mut teams: Vec<_> = report.defenses.iter().map(|d| d.team).collect();
        teams.sort();
        assert_eq!(teams, [TeamAbbr::ARI, TeamAbbr::LA, TeamAbbr::WAS]);
        let arizona = &report.defenses.iter().find(|d| d.team == TeamAbbr::ARI);
        let arizona = &arizona.expect("ARI").stats;
        assert_eq!(arizona.points_allowed, Some(21.9));
        assert!((arizona.touchdowns - 0.1).abs() < 1e-9, "defTD + returnTD");
    }

    #[tokio::test]
    async fn a_body_without_projections_or_for_another_week_is_an_error() {
        let mut other_week: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/tank01_projections_body.json"
        ))
        .unwrap();
        other_week["body"]["week"] = "15".into();
        for body in [
            serde_json::json!({"statusCode": 200, "body": {}}),
            other_week,
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/getNFLProjections"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;

            let response = client(&server).weekly_projections(WEEK).await;
            assert!(matches!(
                response.outcome,
                ProviderOutcome::Error(LiveProviderError::Normalization { .. })
            ));
        }
    }
}
