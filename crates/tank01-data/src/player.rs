//! Per-player endpoints behind the player page. Tank01 player ids are ESPN ids.

use std::collections::HashMap;

use crate::response::LiveProviderError;
use nfl_model::{ProjectedPlayerStats, Season, Week};
use serde_json::{Map, Value};
use time::Date;

use crate::client::Tank01Client;
use crate::injuries::COMPACT_DATE;
use crate::projections::{as_number, player_stats, text};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerStatus {
    /// `"Dec 8: Lamb is working through an ankle injury..."`
    pub injury_note: Option<String>,
    pub return_date: Option<Date>,
    /// RotoWire's player page name, like `"ceedee-lamb-14411"`.
    pub rotowire_slug: Option<String>,
}

/// The points a sportsbook's spread and total imply for each side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImpliedTotals {
    pub away: f64,
    pub home: f64,
}

impl Tank01Client {
    pub async fn player_status(&self, espn_id: &str) -> Result<PlayerStatus, LiveProviderError> {
        let observation = self
            .request("getNFLPlayerInfo", &[("playerID", espn_id)])
            .await;
        Ok(parse_status(body(Self::classify_http(&observation)?)?))
    }

    /// The games a player appeared in, by Tank01 game id, with the share of
    /// offensive snaps when reported. Games the player missed are absent.
    pub async fn snap_shares(
        &self,
        espn_id: &str,
        season: Season,
    ) -> Result<HashMap<String, Option<f64>>, LiveProviderError> {
        let season = season.to_string();
        let observation = self
            .request(
                "getNFLGamesForPlayer",
                &[("playerID", espn_id), ("season", &season)],
            )
            .await;
        let games = body(Self::classify_http(&observation)?)?;
        Ok(games
            .iter()
            .map(|(game_id, game)| {
                let share = game.pointer("/snapCounts/offSnapPct").and_then(as_number);
                (game_id.clone(), share)
            })
            .collect())
    }

    /// Every weekly projection Tank01 has for a player in its current season;
    /// this query takes no season.
    pub async fn player_projections(
        &self,
        espn_id: &str,
    ) -> Result<HashMap<Week, ProjectedPlayerStats>, LiveProviderError> {
        let observation = self
            .request("getNFLProjections", &[("playerID", espn_id)])
            .await;
        let body = body(Self::classify_http(&observation)?)?;
        let rows = body
            .get("projections")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("player projections missing"))?;
        Ok(rows
            .iter()
            .filter_map(Value::as_object)
            .filter_map(|row| {
                let week = text(row, "week")?.strip_prefix("Week_")?.parse().ok()?;
                Some((Week(week), player_stats(row)))
            })
            .collect())
    }

    pub async fn implied_totals(
        &self,
        tank01_game_id: &str,
    ) -> Result<Option<ImpliedTotals>, LiveProviderError> {
        let observation = self
            .request(
                "getNFLBettingOdds",
                &[("gameID", tank01_game_id), ("impliedTotals", "true")],
            )
            .await;
        let body = body(Self::classify_http(&observation)?)?;
        Ok(body
            .get(tank01_game_id)
            .and_then(Value::as_object)
            .and_then(parse_implied_totals))
    }
}

fn invalid(message: &str) -> LiveProviderError {
    LiveProviderError::Normalization {
        message: message.into(),
    }
}

fn body(value: &Value) -> Result<&Map<String, Value>, LiveProviderError> {
    value
        .get("body")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("body is not an object"))
}

fn parse_status(player: &Map<String, Value>) -> PlayerStatus {
    let injury = |key| {
        player
            .get("injury")
            .and_then(Value::as_object)
            .and_then(|injury| text(injury, key))
    };
    PlayerStatus {
        injury_note: injury("description"),
        return_date: injury("injReturnDate").and_then(|date| Date::parse(&date, COMPACT_DATE).ok()),
        rotowire_slug: text(player, "rotoWirePlayerIDFull")
            .filter(|slug| slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')),
    }
}

/// FanDuel's line when it has one, since the league plays FanDuel scoring;
/// otherwise the first sportsbook that does.
fn parse_implied_totals(game: &Map<String, Value>) -> Option<ImpliedTotals> {
    let totals = |book: &Value| {
        let side = |key| book.get("impliedTotals")?.get(key).and_then(as_number);
        Some(ImpliedTotals {
            away: side("awayTotal")?,
            home: side("homeTotal")?,
        })
    };
    game.get("fanduel")
        .and_then(totals)
        .or_else(|| game.values().find_map(totals))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::date;
    use utils::Secret;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::Tank01Config;

    async fn client(
        endpoint: &str,
        query: (&str, &str),
        body: Value,
    ) -> (Tank01Client, MockServer) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/{endpoint}")))
            .and(query_param(query.0, query.1))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"statusCode": 200, "body": body})),
            )
            .mount(&server)
            .await;
        let config = Tank01Config::new(Secret::new("key")).with_base_url(server.uri());
        (Tank01Client::new(config).unwrap(), server)
    }

    #[tokio::test]
    async fn status_reads_the_injury_and_rejects_an_unsafe_slug() {
        let (tank01, _server) = client(
            "getNFLPlayerInfo",
            ("playerID", "1"),
            json!({
                "injury": {"description": "Dec 8: Lamb (ankle) sat out.", "injReturnDate": "20261220"},
                "rotoWirePlayerIDFull": "ceedee-lamb-14411"
            }),
        )
        .await;
        assert_eq!(
            tank01.player_status("1").await.unwrap(),
            PlayerStatus {
                injury_note: Some("Dec 8: Lamb (ankle) sat out.".into()),
                return_date: Some(date!(2026 - 12 - 20)),
                rotowire_slug: Some("ceedee-lamb-14411".into()),
            }
        );

        let healthy = json!({
            "injury": {"description": "", "injReturnDate": ""},
            "rotoWirePlayerIDFull": "../elsewhere"
        });
        assert_eq!(
            parse_status(healthy.as_object().unwrap()),
            PlayerStatus::default()
        );
    }

    #[tokio::test]
    async fn snap_shares_keep_games_without_a_count() {
        let (tank01, _server) = client(
            "getNFLGamesForPlayer",
            ("season", "2026"),
            json!({
                "20261101_BAL@BUF": {"snapCounts": {"offSnapPct": "0.02"}},
                "20261004_TEN@BAL": {}
            }),
        )
        .await;
        let shares = tank01.snap_shares("1", Season(2026)).await.unwrap();
        assert_eq!(shares["20261101_BAL@BUF"], Some(0.02));
        assert_eq!(shares["20261004_TEN@BAL"], None);
        assert_eq!(shares.len(), 2);
    }

    #[tokio::test]
    async fn player_projections_skip_the_season_row() {
        let (tank01, _server) = client(
            "getNFLProjections",
            ("playerID", "1"),
            json!({"projections": [
                {"week": "Week_14", "Rushing": {"rushYds": "78.5"}},
                {"week": "season", "Rushing": {"rushYds": "1200"}}
            ]}),
        )
        .await;
        let projections = tank01.player_projections("1").await.unwrap();
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[&Week(14)].rushing_yards, 78.5);
    }

    #[tokio::test]
    async fn implied_totals_prefer_fanduel_and_allow_no_line() {
        let book = |away: &str, home: &str| json!({"impliedTotals": {"awayTotal": away, "homeTotal": home}});
        let (tank01, _server) = client(
            "getNFLBettingOdds",
            ("impliedTotals", "true"),
            json!({"G": {"gameDate": "20261220", "bet365": book("20", "21"), "fanduel": book("29.5", "26.0")}}),
        )
        .await;
        assert_eq!(
            tank01.implied_totals("G").await.unwrap(),
            Some(ImpliedTotals {
                away: 29.5,
                home: 26.0
            })
        );
        let unpriced = json!({"fanduel": {"impliedTotals": {}}, "bet365": book("20", "21")});
        assert_eq!(
            parse_implied_totals(unpriced.as_object().unwrap()).map(|totals| totals.home),
            Some(21.0)
        );
        assert_eq!(tank01.implied_totals("OTHER").await.unwrap(), None);
    }
}
