use std::collections::{BTreeMap, BTreeSet};

use nfl_model::{
    EspnPlayerId, LiveGame, LiveGamePhase, LiveGameSnapshot, LivePlayerStats, LiveScoreboard,
    LiveScoreboardGame, LiveTeamStats, TeamAbbr,
};
use serde_json::{Map, Value};
use time::{Date, OffsetDateTime};

use crate::projections::as_number;
use crate::response::{LiveProviderError, ProviderResponse, RawBody};

const PLAYER_ID_KEYS: &[&str] = &["playerID", "playerId", "espnID", "espnId", "espn_id", "id"];
const PLAYER_NAME_KEYS: &[&str] = &["longName", "fullName", "playerName", "name"];
const PLAYER_TEAM_KEYS: &[&str] = &["team", "teamAbv", "teamAbbr", "teamName", "abbreviation"];
const PLAYER_POSITION_KEYS: &[&str] = &["position", "pos", "positionGroup"];
const GAME_ID_KEYS: &[&str] = &["gameID", "gameId", "id"];
const HOME_TEAM_KEYS: &[&str] = &["home", "homeTeam", "homeTeamAbv", "homeTeamAbbr"];
const AWAY_TEAM_KEYS: &[&str] = &["away", "awayTeam", "awayTeamAbv", "awayTeamAbbr"];
const HOME_SCORE_KEYS: &[&str] = &["homePts", "homeScore", "homePoints"];
const AWAY_SCORE_KEYS: &[&str] = &["awayPts", "awayScore", "awayPoints"];
const STATUS_CODE_KEYS: &[&str] = &[
    "gameStatusCode",
    "game_status_code",
    "statusCode",
    "status_code",
];
const STATUS_KEYS: &[&str] = &["gameStatus", "game_status", "status", "phase"];
const PERIOD_KEYS: &[&str] = &["currentPeriod", "current_period", "period", "quarter"];
const CLOCK_KEYS: &[&str] = &["gameClock", "game_clock", "clock", "time"];

const PASSING_YARDS: &[&str] = &[
    "passYards",
    "passingYards",
    "passingYds",
    "passYds",
    "yardsPassing",
];
const PASSING_TDS: &[&str] = &[
    "passTD",
    "passingTD",
    "passingTDs",
    "passTouchdowns",
    "passingTouchdowns",
];
const PASSING_INTERCEPTIONS: &[&str] = &[
    "int",
    "passInt",
    "passInts",
    "passingInt",
    "passingInts",
    "passingInterceptions",
];
const COMPLETIONS: &[&str] = &[
    "passCompletions",
    "passingCompletions",
    "completions",
    "complete",
];
const ATTEMPTS: &[&str] = &["passAttempts", "passingAttempts", "attempts"];
const RUSHING_ATTEMPTS: &[&str] = &[
    "carries",
    "rushAttempts",
    "rushingAttempts",
    "rushingCarries",
];
const RUSHING_YARDS: &[&str] = &[
    "rushYards",
    "rushingYards",
    "rushYds",
    "rushingYds",
    "yardsRushing",
];
const RUSHING_TDS: &[&str] = &[
    "rushTD",
    "rushTDs",
    "rushingTD",
    "rushingTDs",
    "rushTouchdowns",
    "rushingTouchdowns",
];
const TARGETS: &[&str] = &["targets", "target"];
const RECEPTIONS: &[&str] = &["receptions", "reception", "rec"];
const RECEIVING_YARDS: &[&str] = &[
    "recYards",
    "receivingYards",
    "recYds",
    "receivingYds",
    "yardsReceiving",
];
const RECEIVING_TDS: &[&str] = &[
    "recTD",
    "recTDs",
    "receivingTD",
    "receivingTDs",
    "recTouchdowns",
    "receivingTouchdowns",
];
const FUMBLES_LOST: &[&str] = &["fumblesLost", "lostFumbles", "fumbleLost"];
const PASSING_TWO_POINT: &[&str] = &[
    "passingTwoPointConversion",
    "passing2PT",
    "passing2PTs",
    "passing2Point",
    "passing2PointConversions",
    "pass2PT",
    "pass2PTs",
    "passTwo",
];
const RUSHING_TWO_POINT: &[&str] = &[
    "rushingTwoPointConversion",
    "rushing2PT",
    "rushing2PTs",
    "rushing2Point",
    "rushing2PointConversions",
    "rush2PT",
    "rush2PTs",
    "rushTwo",
];
const RECEIVING_TWO_POINT: &[&str] = &[
    "receivingTwoPointConversion",
    "receiving2PT",
    "receiving2PTs",
    "receiving2Point",
    "receiving2PointConversions",
    "rec2PT",
    "rec2PTs",
    "recTwo",
];
const TWO_POINT: &[&str] = &[
    "twoPointConversions",
    "twoPointConversion",
    "2PTConversions",
    "2PTConversion",
];
const SPECIAL_TEAMS_TDS: &[&str] = &[
    "specialTeamsTD",
    "specialTeamsTDs",
    "returnTD",
    "returnTDs",
    "kickReturnTD",
    "puntReturnTD",
];
const FUMBLE_RECOVERY_TDS: &[&str] = &[
    "fumbleRecoveryTD",
    "fumbleRecoveryTDs",
    "fumbleRecoveryTouchdowns",
    "fumbleReturnTD",
    "fumbleReturnTDs",
];

const SACKS: &[&str] = &["sacks", "sack", "defSacks", "defensiveSacks"];
const INTERCEPTIONS: &[&str] = &[
    "interceptions",
    "interception",
    "defInterceptions",
    "defInt",
    "defensiveInterceptions",
];
const FUMBLE_RECOVERIES: &[&str] = &[
    "fumbleRecoveries",
    "fumbleRecovery",
    "fumblesRecovered",
    "fumblesRecovery",
    "defFumbleRecoveries",
];
const SAFETIES: &[&str] = &["safeties", "safety", "defensiveSafeties"];
const DEFENSIVE_TDS: &[&str] = &[
    "touchdowns",
    "touchdown",
    "defTD",
    "defTDs",
    "defensiveTD",
    "defensiveTDs",
    "defensiveTouchdowns",
    "defensiveOrSpecialTeamsTDs",
];
const BLOCKED_KICKS: &[&str] = &[
    "blockedKicks",
    "blockedKick",
    "blockedFG",
    "blockedPunts",
    "blockedPunt",
    "blockedXP",
    "blockedFieldGoals",
    "blockedFieldGoal",
    "blockedExtraPoints",
    "blockedExtraPoint",
];
const CONVERSION_RETURNS: &[&str] = &[
    "conversionReturns",
    "conversionReturn",
    "twoPointReturns",
    "twoPointReturn",
    "defensiveTwoPointReturns",
    "defensiveTwoPointConversionReturns",
    "extraPointReturns",
    "extraPointReturn",
];
const POINTS_ALLOWED: &[&str] = &[
    "ptsAllowed",
    "pointsAllowed",
    "pointsAllowedCount",
    "defensivePointsAllowed",
];

const PLAYER_SECTION_KEYS: &[&str] = &[
    "passing",
    "rushing",
    "receiving",
    "kicking",
    "defense",
    "fumbles",
];
const PLAYER_STAT_KEYS: &[&[&str]] = &[
    PASSING_YARDS,
    PASSING_TDS,
    PASSING_INTERCEPTIONS,
    COMPLETIONS,
    ATTEMPTS,
    RUSHING_ATTEMPTS,
    RUSHING_YARDS,
    RUSHING_TDS,
    TARGETS,
    RECEPTIONS,
    RECEIVING_YARDS,
    RECEIVING_TDS,
    FUMBLES_LOST,
    PASSING_TWO_POINT,
    RUSHING_TWO_POINT,
    RECEIVING_TWO_POINT,
    TWO_POINT,
    SPECIAL_TEAMS_TDS,
    FUMBLE_RECOVERY_TDS,
];
const DST_STAT_KEYS: &[&[&str]] = &[
    SACKS,
    INTERCEPTIONS,
    FUMBLE_RECOVERIES,
    SAFETIES,
    DEFENSIVE_TDS,
    BLOCKED_KICKS,
    CONVERSION_RETURNS,
    POINTS_ALLOWED,
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NormalizeError {
    #[error("normalization failed: {0}")]
    Invalid(String),
    #[error("identity conflict: {0}")]
    IdentityConflict(String),
}

impl NormalizeError {
    pub(crate) fn into_provider_error(self) -> LiveProviderError {
        match self {
            Self::Invalid(message) => LiveProviderError::Normalization { message },
            Self::IdentityConflict(message) => LiveProviderError::IdentityConflict { message },
        }
    }
}

pub(crate) fn normalize_scoreboard(value: &Value) -> Result<LiveScoreboard, NormalizeError> {
    reject_tank01_errors(value)?;
    let body = endpoint_body(value);
    let records = scoreboard_records(body)?;

    records
        .into_iter()
        .map(|(hint, record)| normalize_scoreboard_game(record, hint.as_deref()))
        .collect::<Result<Vec<_>, _>>()
        .map(|games| LiveScoreboard { games })
}

pub(crate) fn normalize_box_score(
    value: &Value,
    game: &LiveGame,
    observed_at: OffsetDateTime,
) -> Result<LiveGameSnapshot, NormalizeError> {
    let body_value = box_body(value, Some(&game.tank01_game_id))?;
    let body = body_value
        .as_object()
        .ok_or_else(|| NormalizeError::Invalid("box score body is not an object".into()))?;
    reject_unknown_error(body)?;
    let tank01_game_id = direct_string(body, GAME_ID_KEYS)?;
    if let Some(tank01_game_id) = tank01_game_id.as_deref()
        && tank01_game_id != game.tank01_game_id
    {
        return Err(NormalizeError::Invalid(format!(
            "box response game id {tank01_game_id:?} does not match requested {:?}",
            game.tank01_game_id
        )));
    }

    let phase = game_phase(body);
    let period = optional_display(body, PERIOD_KEYS)?;
    let clock = optional_display(body, CLOCK_KEYS)?;
    let home_score = optional_score(body, HOME_SCORE_KEYS)?;
    let away_score = optional_score(body, AWAY_SCORE_KEYS)?;
    let players = normalize_players(body, game)?;
    let defenses = normalize_defenses(body, game, home_score, away_score)?;

    Ok(LiveGameSnapshot {
        game: game.clone(),
        observed_at,
        phase,
        period,
        clock,
        home_score,
        away_score,
        players,
        defenses,
    })
}

#[cfg(test)]
pub(crate) fn pregame_message(value: &Value) -> Option<String> {
    pregame_message_for(value, None).ok().flatten()
}

pub(crate) fn pregame_message_for(
    value: &Value,
    requested: Option<&str>,
) -> Result<Option<String>, NormalizeError> {
    let body = box_body(value, requested)?;
    let object = body
        .as_object()
        .ok_or_else(|| NormalizeError::Invalid("box score body is not an object".into()))?;
    let Some(message) = direct_scalar(object, &["error", "message"]) else {
        return Ok(None);
    };
    let message = display_value(message)?;
    let lower = message.to_ascii_lowercase();
    Ok((lower.contains("hasn't started")
        || lower.contains("has not started")
        || lower.contains("not started")
        || lower.contains("will start"))
    .then_some(message))
}

pub(crate) fn stable_projection(value: &Value) -> Value {
    let body = box_body(value, None).unwrap_or(value);
    let relevant = if let Value::Object(object) = body {
        let selected = object
            .iter()
            .filter(|(key, _)| is_stable_section(key))
            .map(|(key, value)| (key.clone(), canonicalize(value)))
            .collect::<BTreeMap<_, _>>();
        if selected.is_empty() {
            object
                .iter()
                .filter(|(key, _)| !is_volatile_metadata(key))
                .map(|(key, value)| (key.clone(), canonicalize(value)))
                .collect::<BTreeMap<_, _>>()
        } else {
            selected
        }
    } else {
        BTreeMap::from([(String::from("body"), canonicalize(body))])
    };
    Value::Object(relevant.into_iter().collect())
}
pub(crate) fn response_projection(
    response: &ProviderResponse<LiveGameSnapshot>,
    snapshot: &LiveGameSnapshot,
) -> Value {
    match &response.raw_body {
        Some(RawBody::Json(value)) => stable_projection(value),
        _ => serde_json::json!({"players": snapshot.players, "defenses": snapshot.defenses}),
    }
}

pub(crate) fn compact_date(date: Date) -> String {
    date.format(time::macros::format_description!(
        "[year][month padding:zero][day padding:zero]"
    ))
    .expect("compact date format is valid")
}

fn normalize_scoreboard_game(
    record: &Value,
    hint: Option<&str>,
) -> Result<LiveScoreboardGame, NormalizeError> {
    let object = record
        .as_object()
        .ok_or_else(|| NormalizeError::Invalid("scoreboard game is not an object".into()))?;
    reject_unknown_error(object)?;
    let explicit_tank01_game_id = direct_string(object, GAME_ID_KEYS)?;
    if let (Some(hint), Some(explicit)) = (hint, explicit_tank01_game_id.as_deref())
        && hint != explicit
    {
        return Err(NormalizeError::IdentityConflict(format!(
            "scoreboard map id {hint:?} disagrees with game id {explicit:?}"
        )));
    }
    let tank01_game_id = explicit_tank01_game_id
        .or_else(|| hint.map(str::to_owned))
        .ok_or_else(|| NormalizeError::Invalid("scoreboard game has no Tank01 game id".into()))?;
    let home_team = scoreboard_team(object, HOME_TEAM_KEYS, "home")?;
    let away_team = scoreboard_team(object, AWAY_TEAM_KEYS, "away")?;
    if home_team == away_team {
        return Err(NormalizeError::Invalid(format!(
            "scoreboard game {tank01_game_id:?} has the same home and away team"
        )));
    }
    Ok(LiveScoreboardGame {
        tank01_game_id,
        phase: game_phase(object),
        period: scoreboard_period(object)?,
        clock: optional_display(object, CLOCK_KEYS)?,
        home_team,
        away_team,
        home_score: optional_score(object, HOME_SCORE_KEYS)?,
        away_score: optional_score(object, AWAY_SCORE_KEYS)?,
    })
}

/// Tank01's scoreboard nests the period in `lineScore`, which it sends only once a game starts.
fn scoreboard_period(object: &Map<String, Value>) -> Result<Option<String>, NormalizeError> {
    if let Some(period) = optional_display(object, PERIOD_KEYS)? {
        return Ok(Some(period));
    }
    match direct_value(object, &["lineScore"]).and_then(Value::as_object) {
        Some(line_score) => optional_display(line_score, PERIOD_KEYS),
        None => Ok(None),
    }
}

fn scoreboard_records(body: &Value) -> Result<Vec<(Option<String>, &Value)>, NormalizeError> {
    if let Some(object) = body.as_object()
        && let Some(section) = direct_value(object, &["games", "scores", "events"])
    {
        return collection_records(section, "scoreboard");
    }
    match body {
        Value::Array(records) => Ok(records.iter().map(|record| (None, record)).collect()),
        Value::Object(object) => {
            if looks_like_scoreboard_record(object) {
                return Ok(vec![(None, body)]);
            }
            let records = object
                .iter()
                .filter(|(key, value)| {
                    !is_wrapper_metadata(key) && matches!(value, Value::Object(_) | Value::Array(_))
                })
                .map(|(key, value)| (Some(key.clone()), value))
                .collect::<Vec<_>>();
            Ok(records)
        }
        _ => Err(NormalizeError::Invalid(
            "scoreboard body is not an object or list".into(),
        )),
    }
}

fn collection_records<'a>(
    section: &'a Value,
    name: &str,
) -> Result<Vec<(Option<String>, &'a Value)>, NormalizeError> {
    match section {
        Value::Array(records) => Ok(records.iter().map(|record| (None, record)).collect()),
        Value::Object(object) => {
            if looks_like_scoreboard_record(object) {
                Ok(vec![(None, section)])
            } else {
                Ok(object
                    .iter()
                    .map(|(key, value)| (Some(key.clone()), value))
                    .collect())
            }
        }
        Value::Null => Ok(Vec::new()),
        _ => Err(NormalizeError::Invalid(format!(
            "{name} section is not a list or object"
        ))),
    }
}

fn looks_like_scoreboard_record(object: &Map<String, Value>) -> bool {
    has_any_key(object, GAME_ID_KEYS)
        || has_any_key(object, HOME_TEAM_KEYS)
        || has_any_key(object, AWAY_TEAM_KEYS)
        || has_any_key(object, STATUS_KEYS)
        || has_any_key(object, STATUS_CODE_KEYS)
}

fn endpoint_body(value: &Value) -> &Value {
    let mut current = value;
    for _ in 0..3 {
        let Some(object) = current.as_object() else {
            break;
        };
        let Some(next) = direct_value(object, &["body", "data"]) else {
            break;
        };
        if next.is_object() || next.is_array() {
            current = next;
        } else {
            break;
        }
    }
    current
}

fn box_body<'a>(value: &'a Value, requested: Option<&str>) -> Result<&'a Value, NormalizeError> {
    let mut body = endpoint_body(value);
    for _ in 0..3 {
        let Some(object) = body.as_object() else {
            break;
        };
        if let Some(game) = direct_value(object, &["game"])
            && game.is_object()
        {
            body = game;
            continue;
        }
        if let Some(requested) = requested
            && let Some(game) = object.get(requested)
            && game.is_object()
        {
            body = game;
            continue;
        }
        let candidates = object
            .iter()
            .filter(|(key, value)| {
                !is_wrapper_metadata(key)
                    && matches!(value, Value::Object(_))
                    && value.as_object().is_some_and(looks_like_box_record)
            })
            .collect::<Vec<_>>();
        if let Some(requested) = requested
            && !candidates.is_empty()
            && !candidates.iter().any(|(key, _)| key.as_str() == requested)
        {
            return Err(NormalizeError::IdentityConflict(format!(
                "box response map has no requested game id {requested:?}"
            )));
        }
        if candidates.len() == 1 {
            let (key, candidate) = candidates[0];
            if let Some(requested) = requested
                && key.as_str() != requested
            {
                return Err(NormalizeError::IdentityConflict(format!(
                    "box response map id {key:?} does not match requested {requested:?}"
                )));
            }
            body = candidate;
            continue;
        }
        break;
    }
    if body.is_object() {
        Ok(body)
    } else {
        Err(NormalizeError::Invalid(
            "box score body is not an object".into(),
        ))
    }
}

fn looks_like_box_record(object: &Map<String, Value>) -> bool {
    has_any_key(
        object,
        &[
            "playerStats",
            "DST",
            "teamStats",
            "scoringPlays",
            "allPlayByPlay",
            "error",
            "message",
        ],
    ) || has_any_key(object, GAME_ID_KEYS)
        || has_any_key(object, STATUS_KEYS)
        || has_any_key(object, STATUS_CODE_KEYS)
}
fn reject_tank01_errors(value: &Value) -> Result<(), NormalizeError> {
    let mut current = value;
    for _ in 0..=3 {
        let Some(object) = current.as_object() else {
            break;
        };
        reject_unknown_error(object)?;
        let Some(next) = direct_value(object, &["body", "data"]) else {
            break;
        };
        if !next.is_object() && !next.is_array() {
            break;
        }
        current = next;
    }
    Ok(())
}

fn reject_unknown_error(body: &Map<String, Value>) -> Result<(), NormalizeError> {
    let Some(error) = direct_value(body, &["error"]) else {
        return Ok(());
    };
    if error.is_null() || is_empty_marker(error) {
        return Ok(());
    }
    let message = display_value(error).unwrap_or_else(|_| {
        serde_json::to_string(error).unwrap_or_else(|_| String::from("<unprintable>"))
    });
    Err(NormalizeError::Invalid(format!(
        "Tank01 returned an unrecognized error: {message}"
    )))
}

fn game_phase(body: &Map<String, Value>) -> LiveGamePhase {
    if let Some(code) = direct_scalar(body, STATUS_CODE_KEYS)
        && let Some(code) = parse_status_code(code)
    {
        return match code {
            0 => LiveGamePhase::Scheduled,
            1 => LiveGamePhase::InProgress,
            2 => LiveGamePhase::Final,
            _ => LiveGamePhase::Unknown,
        };
    }
    let Some(status) = direct_scalar(body, STATUS_KEYS)
        .and_then(display_value_opt)
        .or_else(|| direct_scalar(body, PERIOD_KEYS).and_then(display_value_opt))
    else {
        return LiveGamePhase::Unknown;
    };
    let status = status.to_ascii_lowercase();
    if status.contains("not started")
        || status.contains("scheduled")
        || status.contains("pregame")
        || status == "0"
    {
        LiveGamePhase::Scheduled
    } else if status.contains("live")
        || status.contains("in progress")
        || status.contains("halftime")
        || status == "1"
    {
        LiveGamePhase::InProgress
    } else if status.contains("final") || status.contains("completed") || status == "2" {
        LiveGamePhase::Final
    } else {
        LiveGamePhase::Unknown
    }
}

fn parse_status_code(value: &Value) -> Option<i64> {
    let value = integer_value(value).ok()?;
    (0..=2).contains(&value).then_some(value)
}

fn normalize_players(
    body: &Map<String, Value>,
    game: &LiveGame,
) -> Result<Option<Vec<LivePlayerStats>>, NormalizeError> {
    let Some(section) = direct_value(body, &["playerStats"]) else {
        return Ok(None);
    };
    if section.is_null() {
        return Ok(None);
    }
    if !section.is_object() && !section.is_array() {
        return Err(NormalizeError::Invalid(
            "playerStats section is not a list or object".into(),
        ));
    }
    let mut rows = Vec::new();
    walk_player_records(section, None, &mut rows);
    let mut players = Vec::with_capacity(rows.len());
    for (hint, row) in rows {
        players.push(normalize_player(row, hint.as_deref(), game)?);
    }
    Ok(Some(players))
}

fn walk_player_records<'a>(
    value: &'a Value,
    hint: Option<&str>,
    rows: &mut Vec<(Option<String>, &'a Map<String, Value>)>,
) {
    match value {
        Value::Array(values) => {
            for value in values {
                walk_player_records(value, hint, rows);
            }
        }
        Value::Object(object) => {
            if looks_like_player_record(object) {
                rows.push((hint.map(str::to_owned), object));
                return;
            }
            for (key, child) in object {
                if matches!(child, Value::Object(_) | Value::Array(_)) {
                    let child_hint = is_id_hint(key).then_some(key.as_str());
                    walk_player_records(child, child_hint, rows);
                }
            }
        }
        _ => {}
    }
}

fn looks_like_player_record(object: &Map<String, Value>) -> bool {
    has_any_key(object, PLAYER_ID_KEYS)
        || has_any_key(object, PLAYER_NAME_KEYS)
        || object.keys().any(|key| {
            let normalized = normalize_key(key);
            PLAYER_SECTION_KEYS
                .iter()
                .any(|section| normalized == normalize_key(section))
                || PLAYER_STAT_KEYS
                    .iter()
                    .flat_map(|aliases| aliases.iter())
                    .any(|alias| normalized == normalize_key(alias))
        })
}

fn normalize_player(
    object: &Map<String, Value>,
    hint: Option<&str>,
    game: &LiveGame,
) -> Result<LivePlayerStats, NormalizeError> {
    let espn_id = player_id(object, hint)?;
    let name = optional_display(object, PLAYER_NAME_KEYS)?;
    let team = optional_team(object, PLAYER_TEAM_KEYS, game)?;
    let position = optional_position(object)?;
    let opponent = team.as_ref().map(|team| {
        if canonical_team(game.home_team.as_str()) == canonical_team(team.as_str()) {
            game.away_team
        } else {
            game.home_team
        }
    });

    let completions = metric_u32(object, COMPLETIONS, Some("passing"), None, "completions")?;
    let attempts = metric_u32(object, ATTEMPTS, Some("passing"), None, "attempts")?;
    let passing_tds = metric_u32(
        object,
        PASSING_TDS,
        Some("passing"),
        Some(&["td", "tds", "touchdowns", "touchdown"]),
        "passing_tds",
    )?;
    let passing_interceptions = metric_u32(
        object,
        PASSING_INTERCEPTIONS,
        Some("passing"),
        Some(&["int", "ints", "interceptions", "interception"]),
        "passing_interceptions",
    )?;
    let rushing_attempts = metric_u32(
        object,
        RUSHING_ATTEMPTS,
        Some("rushing"),
        None,
        "rushing_attempts",
    )?;
    let rushing_tds = metric_u32(
        object,
        RUSHING_TDS,
        Some("rushing"),
        Some(&["td", "tds", "touchdowns", "touchdown"]),
        "rushing_tds",
    )?;
    let targets = metric_u32(object, TARGETS, Some("receiving"), None, "targets")?;
    let receptions = metric_u32(
        object,
        RECEPTIONS,
        Some("receiving"),
        Some(&["receptions", "reception", "rec"]),
        "receptions",
    )?;
    let receiving_tds = metric_u32(
        object,
        RECEIVING_TDS,
        Some("receiving"),
        Some(&["td", "tds", "touchdowns", "touchdown"]),
        "receiving_tds",
    )?;
    let mut two_point_conversions = 0u32;
    let mut phase_present = false;
    for (aliases, context, name) in [
        (
            PASSING_TWO_POINT,
            "passing",
            "passing_two_point_conversions",
        ),
        (
            RUSHING_TWO_POINT,
            "rushing",
            "rushing_two_point_conversions",
        ),
        (
            RECEIVING_TWO_POINT,
            "receiving",
            "receiving_two_point_conversions",
        ),
    ] {
        let (value, present) =
            metric_u32_with_presence(object, aliases, Some(context), None, name)?;
        two_point_conversions = two_point_conversions
            .checked_add(value)
            .ok_or_else(|| NormalizeError::Invalid(format!("{name} exceeds u32")))?;
        phase_present |= present;
    }
    if !phase_present {
        two_point_conversions = metric_u32(object, TWO_POINT, None, None, "two_point_conversions")?;
    }

    Ok(LivePlayerStats {
        espn_id,
        name,
        team,
        position,
        opponent,
        completions,
        attempts,
        passing_tds,
        passing_interceptions,
        rushing_attempts,
        rushing_tds,
        targets,
        receptions,
        receiving_tds,
        fumbles_lost: metric_u32(object, FUMBLES_LOST, None, None, "fumbles_lost")?,
        two_point_conversions,
        special_teams_tds: metric_u32(object, SPECIAL_TEAMS_TDS, None, None, "special_teams_tds")?,
        fumble_recovery_tds: metric_u32(
            object,
            FUMBLE_RECOVERY_TDS,
            None,
            None,
            "fumble_recovery_tds",
        )?,
        passing_yards: metric_i32(
            object,
            PASSING_YARDS,
            Some("passing"),
            Some(&["yards", "yds"]),
            "passing_yards",
        )?,
        rushing_yards: metric_i32(
            object,
            RUSHING_YARDS,
            Some("rushing"),
            Some(&["yards", "yds"]),
            "rushing_yards",
        )?,
        receiving_yards: metric_i32(
            object,
            RECEIVING_YARDS,
            Some("receiving"),
            Some(&["yards", "yds"]),
            "receiving_yards",
        )?,
        fantasy_points: object.get("fantasyPoints").and_then(as_number),
        fantasy_points_projection: object
            .get("fantasyPoints_liveProjection")
            .and_then(as_number),
    })
}

fn player_id(
    object: &Map<String, Value>,
    hint: Option<&str>,
) -> Result<Option<EspnPlayerId>, NormalizeError> {
    let mut ids = BTreeSet::new();
    for value in direct_values(object, PLAYER_ID_KEYS) {
        if let Some(id) = nonempty_display(value)? {
            ids.insert(id);
        }
    }
    if ids.len() > 1 {
        return Err(NormalizeError::IdentityConflict(format!(
            "player identity fields disagree: {}",
            ids.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    let explicit = ids.into_iter().next();
    if let (Some(hint), Some(explicit)) = (hint, explicit.as_deref())
        && hint != explicit
    {
        return Err(NormalizeError::IdentityConflict(format!(
            "player map id {hint:?} disagrees with player identity {explicit:?}"
        )));
    }
    Ok(explicit
        .or_else(|| hint.filter(|hint| !hint.is_empty()).map(str::to_owned))
        .map(EspnPlayerId))
}

fn normalize_defenses(
    body: &Map<String, Value>,
    game: &LiveGame,
    home_score: Option<i32>,
    away_score: Option<i32>,
) -> Result<Option<Vec<LiveTeamStats>>, NormalizeError> {
    let dst = direct_value(body, &["DST"]);
    let team_stats = direct_value(body, &["teamStats"]);
    if dst.is_none_or(Value::is_null) && team_stats.is_none_or(Value::is_null) {
        return Ok(None);
    }
    let dst_records = dst
        .map(|section| team_records(section, "DST"))
        .transpose()?
        .unwrap_or_default();
    let team_records = team_stats
        .map(|section| team_records(section, "teamStats"))
        .transpose()?
        .unwrap_or_default();
    let mut by_team: BTreeMap<String, TeamParts<'_>> = BTreeMap::new();
    for (hint, record) in dst_records {
        let team = record_team(record, hint.as_deref(), game)?;
        by_team.entry(team).or_default().dst.push(record);
    }
    for (hint, record) in team_records {
        let team = record_team(record, hint.as_deref(), game)?;
        by_team.entry(team).or_default().team_stats.push(record);
    }
    let mut defenses = Vec::with_capacity(by_team.len());
    let mut from_plays = None;
    for (canonical, parts) in by_team {
        let team = team_label_for_game(&canonical, game);
        let (opponent, opponent_index, opponent_score) = if team == game.home_team {
            (game.away_team, 1, away_score)
        } else {
            (game.home_team, 0, home_score)
        };
        let play_points = from_plays.get_or_insert_with(|| {
            points_allowed_from_scoring_plays(body, game, home_score, away_score)
        })[opponent_index];
        let points_allowed = match play_points {
            Some(points) => Some(points),
            None => merged_metric_i32(&parts, POINTS_ALLOWED, "points_allowed")
                .ok()
                .flatten()
                .filter(|&points| {
                    points >= 0 && opponent_score.is_none_or(|score| points <= score)
                }),
        };
        defenses.push(LiveTeamStats {
            team,
            opponent,
            sacks: merged_metric_u32(&parts, SACKS, "sacks")?,
            interceptions: merged_metric_u32(&parts, INTERCEPTIONS, "interceptions")?,
            fumble_recoveries: merged_metric_u32(&parts, FUMBLE_RECOVERIES, "fumble_recoveries")?,
            safeties: merged_metric_u32(&parts, SAFETIES, "safeties")?,
            touchdowns: merged_metric_u32(&parts, DEFENSIVE_TDS, "touchdowns")?,
            blocked_kicks: merged_sum_metric_u32(&parts, BLOCKED_KICKS, "blocked_kicks")?,
            conversion_returns: merged_sum_metric_u32(
                &parts,
                CONVERSION_RETURNS,
                "conversion_returns",
            )?,
            points_allowed,
            dst_present: !parts.dst.is_empty(),
            team_stats_present: !parts.team_stats.is_empty(),
        });
    }
    Ok(Some(defenses))
}

/// Reconcile the entire scoring summary to the box score before trusting its deltas.
/// A play we cannot classify leaves that scoring team's contribution unknown.
fn points_allowed_from_scoring_plays(
    body: &Map<String, Value>,
    game: &LiveGame,
    home_score: Option<i32>,
    away_score: Option<i32>,
) -> [Option<i32>; 2] {
    let Some(final_score) = home_score.zip(away_score).map(|(home, away)| [home, away]) else {
        return [None; 2];
    };
    let Some(plays) = body.get("scoringPlays").and_then(Value::as_array) else {
        return [None; 2];
    };
    let mut previous = [0, 0];
    let mut charged = [Some(0); 2];
    for play in plays {
        let Some((team, score)) = scoring_play_score(play, game) else {
            return [None; 2];
        };
        if score[1 - team] != previous[1 - team]
            || score[team] <= previous[team]
            || score[team] > final_score[team]
        {
            return [None; 2];
        }
        let delta = score[team] - previous[team];
        charged[team] = charged[team]
            .zip(charged_scoring_play_points(body, play, team, delta))
            .map(|(total, points)| total + points);
        previous = score;
    }
    if previous == final_score {
        charged
    } else {
        [None; 2]
    }
}

fn scoring_play_score(play: &Value, game: &LiveGame) -> Option<(usize, [i32; 2])> {
    let play = play.as_object()?;
    let scorer = team_for_game(play.get("team")?.as_str()?, game).ok()?;
    let team = usize::from(scorer != game.home_team);
    let home = optional_score(play, HOME_SCORE_KEYS).ok()??;
    let away = optional_score(play, AWAY_SCORE_KEYS).ok()??;
    Some((team, [home, away]))
}

fn charged_scoring_play_points(
    body: &Map<String, Value>,
    play: &Value,
    team: usize,
    delta: i32,
) -> Option<i32> {
    match (play.get("scoreType")?.as_str()?, delta) {
        ("FG", 3) | ("XP", 1) | ("2PT", 2) => Some(delta),
        ("SF" | "SAF" | "Safety" | "D2P", 2) => Some(0),
        ("TD", 6..=8) => {
            let summary = play.get("score")?.as_str()?.trim();
            let description = summary.to_ascii_lowercase();
            let touchdown = description.split(" (").next()?.trim_end();
            if [
                "interception return",
                "fumble return",
                "punt return",
                "kickoff return",
                "blocked field goal return",
                "return of blocked punt",
            ]
            .iter()
            .any(|kind| touchdown.contains(kind))
            {
                // The return touchdown is excluded; the subsequent try counts.
                Some(delta - 6)
            } else if touchdown.contains(" yd pass from ")
                || touchdown.ends_with(" yd rush")
                || touchdown.ends_with(" yd run")
                || (touchdown.contains(" complete pass to ") && touchdown.contains(", lateral to "))
                || (touchdown.contains(" up the middle for ") && touchdown.contains(", touchdown."))
            {
                Some(delta)
            } else if touchdown.contains(" fumble recovery") {
                let offensive = fumble_recovery_on_offense(body, play, team, summary)?;
                Some(if offensive { delta } else { delta - 6 })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn fumble_recovery_on_offense(
    body: &Map<String, Value>,
    scoring_play: &Value,
    team: usize,
    summary: &str,
) -> Option<bool> {
    let period = scoring_play.get("scorePeriod")?.as_str()?;
    let clock = scoring_play.get("scoreTime")?.as_str()?;
    if period.is_empty() || clock.is_empty() {
        return None;
    }
    let team_ids = ["teamIDHome", "teamIDAway"].map(|key| body.get(key).and_then(Value::as_str));
    let [Some(home), Some(away)] = team_ids else {
        return None;
    };
    if home == away || home.is_empty() || away.is_empty() {
        return None;
    }

    // Tank01's play-by-play teamID is the team in possession at the snap.
    let mut matches = body
        .get("allPlayByPlay")?
        .as_array()?
        .iter()
        .filter(|play| {
            play.get("playPeriod").and_then(Value::as_str) == Some(period)
                && play.get("playClock").and_then(Value::as_str) == Some(clock)
                && play
                    .get("play")
                    .and_then(Value::as_str)
                    .is_some_and(|text| {
                        let text = text.trim();
                        text == summary || {
                            let text = text.to_ascii_lowercase();
                            text.contains("fumble")
                                && text.contains("recovered by")
                                && text.contains("touchdown")
                        }
                    })
        });
    let possession = matches.next()?.get("teamID")?.as_str()?;
    if matches.next().is_some() || ![home, away].contains(&possession) {
        return None;
    }
    Some(possession == [home, away][team])
}

#[derive(Default)]
struct TeamParts<'a> {
    dst: Vec<&'a Map<String, Value>>,
    team_stats: Vec<&'a Map<String, Value>>,
}
type TeamRecord<'a> = (Option<String>, &'a Map<String, Value>);

fn team_records<'a>(section: &'a Value, name: &str) -> Result<Vec<TeamRecord<'a>>, NormalizeError> {
    let mut records = Vec::new();
    walk_team_records(section, None, &mut records);
    if records.is_empty()
        && !matches!(section, Value::Object(object) if object.is_empty())
        && !matches!(section, Value::Array(values) if values.is_empty())
    {
        return Err(NormalizeError::Invalid(format!(
            "{name} contained no team records"
        )));
    }
    Ok(records)
}

fn walk_team_records<'a>(value: &'a Value, hint: Option<&str>, records: &mut Vec<TeamRecord<'a>>) {
    match value {
        Value::Array(values) => {
            for value in values {
                walk_team_records(value, hint, records);
            }
        }
        Value::Object(object) => {
            if looks_like_team_record(object) {
                records.push((hint.map(str::to_owned), object));
            } else {
                for (key, child) in object {
                    if matches!(child, Value::Object(_) | Value::Array(_)) {
                        walk_team_records(child, Some(key), records);
                    }
                }
            }
        }
        _ => {}
    }
}

fn looks_like_team_record(object: &Map<String, Value>) -> bool {
    has_any_key(object, PLAYER_TEAM_KEYS)
        || object.keys().any(|key| {
            let normalized = normalize_key(key);
            DST_STAT_KEYS
                .iter()
                .flat_map(|aliases| aliases.iter())
                .any(|alias| normalized == normalize_key(alias))
        })
}

fn record_team(
    object: &Map<String, Value>,
    hint: Option<&str>,
    game: &LiveGame,
) -> Result<String, NormalizeError> {
    let mut candidates = Vec::new();
    for value in direct_values(object, PLAYER_TEAM_KEYS) {
        if let Some(value) = nonempty_display(value)? {
            candidates.push(value);
        }
    }
    if let Some(hint) = hint
        && !is_structural_team_hint(hint)
        && (candidates.is_empty() || canonical_team(hint).is_some())
    {
        candidates.push(hint.to_owned());
    }
    let mut normalized = BTreeSet::new();
    for candidate in candidates {
        normalized.insert(canonical_team_for_game(&candidate, game)?);
    }
    match normalized.len() {
        0 => Err(NormalizeError::Invalid(
            "team record has no team identity".into(),
        )),
        1 => Ok(normalized.into_iter().next().unwrap().into()),
        _ => Err(NormalizeError::IdentityConflict(
            "team record has ambiguous team identity".into(),
        )),
    }
}
fn is_structural_team_hint(value: &str) -> bool {
    matches!(
        normalize_key(value).as_str(),
        "home" | "away" | "hometeam" | "awayteam"
    )
}

fn merged_metric_u32(
    parts: &TeamParts<'_>,
    aliases: &[&str],
    name: &str,
) -> Result<u32, NormalizeError> {
    if let Some(value) = source_metric_u32(&parts.dst, aliases, name)? {
        return Ok(value);
    }
    Ok(source_metric_u32(&parts.team_stats, aliases, name)?.unwrap_or(0))
}

fn merged_sum_metric_u32(
    parts: &TeamParts<'_>,
    aliases: &[&str],
    name: &str,
) -> Result<u32, NormalizeError> {
    if let Some(value) = source_sum_metric_u32(&parts.dst, aliases, name)? {
        return Ok(value);
    }
    Ok(source_sum_metric_u32(&parts.team_stats, aliases, name)?.unwrap_or(0))
}

fn merged_metric_i32(
    parts: &TeamParts<'_>,
    aliases: &[&str],
    name: &str,
) -> Result<Option<i32>, NormalizeError> {
    if let Some(value) = source_metric_i32(&parts.dst, aliases, name)? {
        return Ok(Some(value));
    }
    source_metric_i32(&parts.team_stats, aliases, name)
}

fn source_metric_u32(
    records: &[&Map<String, Value>],
    aliases: &[&str],
    name: &str,
) -> Result<Option<u32>, NormalizeError> {
    for record in records {
        let (value, present) = metric_u32_with_presence(record, aliases, None, None, name)?;
        if present {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn source_sum_metric_u32(
    records: &[&Map<String, Value>],
    aliases: &[&str],
    name: &str,
) -> Result<Option<u32>, NormalizeError> {
    let mut total = 0u32;
    let mut present = false;
    let mut seen_aliases = BTreeSet::new();
    for record in records {
        let rows = metric_rows(record, aliases, None, None);
        for (key, value) in rows {
            let normalized = normalize_key(&key);
            if !seen_aliases.insert(normalized) {
                continue;
            }
            total = total
                .checked_add(parse_u32(value, name)?)
                .ok_or_else(|| NormalizeError::Invalid(format!("{name} exceeds u32")))?;
            present = true;
        }
    }
    Ok(present.then_some(total))
}

fn source_metric_i32(
    records: &[&Map<String, Value>],
    aliases: &[&str],
    name: &str,
) -> Result<Option<i32>, NormalizeError> {
    for record in records {
        let rows = metric_rows(record, aliases, None, None);
        if let Some((_, value)) = rows.into_iter().next() {
            if value.is_null() || is_empty_marker(value) {
                continue;
            }
            return Ok(Some(parse_i32(value, name)?));
        }
    }
    Ok(None)
}

fn metric_u32(
    object: &Map<String, Value>,
    aliases: &[&str],
    context: Option<&str>,
    generic: Option<&[&str]>,
    name: &str,
) -> Result<u32, NormalizeError> {
    Ok(metric_u32_with_presence(object, aliases, context, generic, name)?.0)
}

fn metric_u32_with_presence(
    object: &Map<String, Value>,
    aliases: &[&str],
    context: Option<&str>,
    generic: Option<&[&str]>,
    name: &str,
) -> Result<(u32, bool), NormalizeError> {
    let rows = metric_rows(object, aliases, context, generic);
    let Some((_, value)) = rows.into_iter().next() else {
        return Ok((0, false));
    };
    Ok((parse_u32(value, name)?, true))
}

fn metric_i32(
    object: &Map<String, Value>,
    aliases: &[&str],
    context: Option<&str>,
    generic: Option<&[&str]>,
    name: &str,
) -> Result<i32, NormalizeError> {
    let rows = metric_rows(object, aliases, context, generic);
    let Some((_, value)) = rows.into_iter().next() else {
        return Ok(0);
    };
    parse_i32(value, name)
}

fn metric_rows<'a>(
    object: &'a Map<String, Value>,
    aliases: &[&str],
    context: Option<&str>,
    generic: Option<&[&str]>,
) -> Vec<(String, &'a Value)> {
    let mut rows = Vec::new();
    for (key, value) in object {
        flatten_scalars(value, key.clone(), &mut rows);
    }
    let wanted = aliases
        .iter()
        .map(|alias| normalize_key(alias))
        .collect::<BTreeSet<_>>();
    let exact = rows
        .iter()
        .filter(|(path, key, _)| wanted.contains(key) && path_matches_context(path, context))
        .map(|(_, key, value)| (key.clone(), *value))
        .collect::<Vec<_>>();
    if !exact.is_empty() {
        return exact;
    }
    let Some(generic) = generic else {
        return Vec::new();
    };
    let generic = generic
        .iter()
        .map(|alias| normalize_key(alias))
        .collect::<BTreeSet<_>>();
    rows.into_iter()
        .filter(|(path, key, _)| generic.contains(key) && path_matches_context(path, context))
        .map(|(_, key, value)| (key, value))
        .collect()
}

fn flatten_scalars<'a>(
    value: &'a Value,
    path: String,
    rows: &mut Vec<(String, String, &'a Value)>,
) {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                flatten_scalars(child, child_path, rows);
            }
        }
        Value::Array(values) => {
            for (index, child) in values.iter().enumerate() {
                flatten_scalars(child, format!("{path}[{index}]"), rows);
            }
        }
        _ => rows.push((
            path.clone(),
            normalize_key(path.rsplit('.').next().unwrap_or(&path)),
            value,
        )),
    }
}

fn path_contains(path: &str, context: &str) -> bool {
    let context = normalize_key(context);
    path.split(['.', '[', ']'])
        .any(|part| normalize_key(part) == context)
}
fn path_matches_context(path: &str, context: Option<&str>) -> bool {
    context.is_none_or(|context| path_contains(path, context) || is_top_level_path(path))
}

fn is_top_level_path(path: &str) -> bool {
    !path.contains('.') && !path.contains('[')
}

fn parse_u32(value: &Value, name: &str) -> Result<u32, NormalizeError> {
    let value = integer_value(value)?;
    if value < 0 {
        return Err(NormalizeError::Invalid(format!(
            "known count {name} cannot be negative"
        )));
    }
    u32::try_from(value).map_err(|_| NormalizeError::Invalid(format!("{name} exceeds u32")))
}

fn parse_i32(value: &Value, name: &str) -> Result<i32, NormalizeError> {
    let value = integer_value(value)?;
    i32::try_from(value).map_err(|_| NormalizeError::Invalid(format!("{name} exceeds i32")))
}

fn integer_value(value: &Value) -> Result<i64, NormalizeError> {
    match value {
        Value::Null => Ok(0),
        Value::Bool(_) => Err(NormalizeError::Invalid(
            "boolean is not an integer-valued statistic".into(),
        )),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(value)
            } else if let Some(value) = number.as_u64() {
                i64::try_from(value)
                    .map_err(|_| NormalizeError::Invalid("numeric statistic exceeds i64".into()))
            } else if let Some(value) = number.as_f64() {
                if value.is_finite()
                    && value.fract() == 0.0
                    && value >= i64::MIN as f64
                    && value <= i64::MAX as f64
                {
                    Ok(value as i64)
                } else {
                    Err(NormalizeError::Invalid(
                        "statistic is not integer-valued".into(),
                    ))
                }
            } else {
                Err(NormalizeError::Invalid("statistic is not numeric".into()))
            }
        }
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() || matches!(text, "-" | "--" | "N/A" | "n/a") {
                return Ok(0);
            }
            if let Ok(value) = text.parse::<i64>() {
                return Ok(value);
            }
            if let Ok(value) = text.parse::<f64>()
                && value.is_finite()
                && value.fract() == 0.0
                && value >= i64::MIN as f64
                && value <= i64::MAX as f64
            {
                return Ok(value as i64);
            }
            Err(NormalizeError::Invalid(format!(
                "malformed numeric value {text:?}"
            )))
        }
        Value::Array(_) | Value::Object(_) => Err(NormalizeError::Invalid(
            "object or list is not an integer-valued statistic".into(),
        )),
    }
}

fn optional_score(
    object: &Map<String, Value>,
    aliases: &[&str],
) -> Result<Option<i32>, NormalizeError> {
    let Some(value) = direct_value(object, aliases) else {
        return Ok(None);
    };
    if matches!(value, Value::Null) || is_empty_marker(value) {
        return Ok(None);
    }
    Ok(Some(parse_i32(value, "score")?))
}

fn optional_display(
    object: &Map<String, Value>,
    aliases: &[&str],
) -> Result<Option<String>, NormalizeError> {
    let Some(value) = direct_value(object, aliases) else {
        return Ok(None);
    };
    if matches!(value, Value::Null) || is_empty_marker(value) {
        return Ok(None);
    }
    Ok(Some(display_value(value)?))
}

fn optional_position(object: &Map<String, Value>) -> Result<Option<String>, NormalizeError> {
    let Some(position) = optional_display(object, PLAYER_POSITION_KEYS)? else {
        return Ok(None);
    };
    let normalized = normalize_key(&position).to_ascii_uppercase();
    let normalized = match normalized.as_str() {
        "WIDERECEIVER" => "WR",
        "RUNNINGBACK" => "RB",
        "QUARTERBACK" => "QB",
        "TIGHTEND" => "TE",
        "FULLBACK" => "FB",
        "DEFENSIVEEND" => "DE",
        "DEFENSIVETACKLE" => "DT",
        "LINEBACKER" => "LB",
        "CORNERBACK" => "CB",
        "SAFETY" => "S",
        _ => normalized.as_str(),
    };
    Ok(Some(normalized.to_owned()))
}

fn optional_team(
    object: &Map<String, Value>,
    aliases: &[&str],
    game: &LiveGame,
) -> Result<Option<TeamAbbr>, NormalizeError> {
    let values = direct_values(object, aliases);
    if values.is_empty() {
        return Ok(None);
    }
    let mut teams = BTreeSet::new();
    for value in values {
        if let Some(value) = team_display(value, "player team")? {
            teams.insert(team_for_game(&value, game)?);
        }
    }
    match teams.len() {
        0 => Ok(None),
        1 => Ok(Some(teams.into_iter().next().unwrap())),
        _ => Err(NormalizeError::IdentityConflict(
            "player team fields disagree".into(),
        )),
    }
}

fn scoreboard_team(
    object: &Map<String, Value>,
    aliases: &[&str],
    side: &str,
) -> Result<TeamAbbr, NormalizeError> {
    let value = direct_value(object, aliases)
        .ok_or_else(|| NormalizeError::Invalid(format!("scoreboard game has no {side} team")))?;
    let value = team_display(value, side)?.ok_or_else(|| {
        NormalizeError::Invalid(format!("scoreboard game has an empty {side} team"))
    })?;
    let value = canonical_team(&value)
        .ok_or_else(|| NormalizeError::Invalid(format!("unknown team abbreviation {value:?}")))?;
    value
        .parse::<TeamAbbr>()
        .map_err(|_| NormalizeError::Invalid(format!("unknown team abbreviation {value:?}")))
}

fn team_display(value: &Value, field: &str) -> Result<Option<String>, NormalizeError> {
    if let Some(object) = value.as_object() {
        let value = direct_scalar(
            object,
            &["teamAbv", "teamAbbr", "abbreviation", "abbr", "name", "id"],
        )
        .ok_or_else(|| NormalizeError::Invalid(format!("{field} object has no scalar value")))?;
        return nonempty_display(value);
    }
    nonempty_display(value)
}

fn team_for_game(value: &str, game: &LiveGame) -> Result<TeamAbbr, NormalizeError> {
    let value = canonical_team_for_game(value, game)?;
    Ok(team_label_for_game(value, game))
}

fn canonical_team_for_game(value: &str, game: &LiveGame) -> Result<&'static str, NormalizeError> {
    let value = canonical_team(value)
        .ok_or_else(|| NormalizeError::Invalid(format!("unknown team abbreviation {value:?}")))?;
    let home = canonical_team(game.home_team.as_str()).ok_or_else(|| {
        NormalizeError::Invalid(format!("unknown requested home team {:?}", game.home_team))
    })?;
    let away = canonical_team(game.away_team.as_str()).ok_or_else(|| {
        NormalizeError::Invalid(format!("unknown requested away team {:?}", game.away_team))
    })?;
    if value != home && value != away {
        return Err(NormalizeError::Invalid(format!(
            "team {value:?} is not one of requested game teams"
        )));
    }
    Ok(value)
}

fn team_label_for_game(value: &str, game: &LiveGame) -> TeamAbbr {
    if canonical_team(game.home_team.as_str()) == Some(value) {
        game.home_team
    } else {
        game.away_team
    }
}

/// A Tank01 team code (`WSH`, `LAR`, ...) as our team.
pub(crate) fn tank01_team(value: &str) -> Option<TeamAbbr> {
    canonical_team(value)?.parse().ok()
}

fn canonical_team(value: &str) -> Option<&'static str> {
    let normalized = normalize_key(value).to_ascii_uppercase();
    match normalized.as_str() {
        "ARI" => Some("ARI"),
        "ATL" => Some("ATL"),
        "BAL" => Some("BAL"),
        "BUF" => Some("BUF"),
        "CAR" => Some("CAR"),
        "CHI" => Some("CHI"),
        "CIN" => Some("CIN"),
        "CLE" => Some("CLE"),
        "DAL" => Some("DAL"),
        "DEN" => Some("DEN"),
        "DET" => Some("DET"),
        "GB" => Some("GB"),
        "HOU" => Some("HOU"),
        "IND" => Some("IND"),
        "JAX" | "JAC" => Some("JAX"),
        "KC" => Some("KC"),
        "LAC" | "SD" | "SDG" => Some("LAC"),
        "LAR" | "LA" => Some("LA"),
        "LV" | "OAK" => Some("LV"),
        "MIA" => Some("MIA"),
        "MIN" => Some("MIN"),
        "NE" => Some("NE"),
        "NO" => Some("NO"),
        "NYG" => Some("NYG"),
        "NYJ" => Some("NYJ"),
        "PHI" => Some("PHI"),
        "PIT" => Some("PIT"),
        "SEA" => Some("SEA"),
        "SF" | "SFO" => Some("SF"),
        "TB" | "TAM" => Some("TB"),
        "TEN" => Some("TEN"),
        "WAS" | "WSH" => Some("WAS"),
        _ => None,
    }
}

fn direct_value<'a>(object: &'a Map<String, Value>, aliases: &[&str]) -> Option<&'a Value> {
    let wanted = aliases
        .iter()
        .map(|alias| normalize_key(alias))
        .collect::<BTreeSet<_>>();
    object
        .iter()
        .find(|(key, _)| wanted.contains(&normalize_key(key)))
        .map(|(_, value)| value)
}
fn direct_string(
    object: &Map<String, Value>,
    aliases: &[&str],
) -> Result<Option<String>, NormalizeError> {
    direct_value(object, aliases)
        .map(nonempty_display)
        .transpose()
        .map(|value| value.flatten())
}

fn direct_values<'a>(object: &'a Map<String, Value>, aliases: &[&str]) -> Vec<&'a Value> {
    let wanted = aliases
        .iter()
        .map(|alias| normalize_key(alias))
        .collect::<BTreeSet<_>>();
    object
        .iter()
        .filter(|(key, _)| wanted.contains(&normalize_key(key)))
        .map(|(_, value)| value)
        .collect()
}

fn direct_scalar<'a>(object: &'a Map<String, Value>, aliases: &[&str]) -> Option<&'a Value> {
    direct_value(object, aliases).filter(|value| !value.is_object() && !value.is_array())
}

fn display_value(value: &Value) -> Result<String, NormalizeError> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(value) => Ok(value.to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Null => Err(NormalizeError::Invalid("null has no display value".into())),
        Value::Array(_) | Value::Object(_) => Err(NormalizeError::Invalid(
            "display field is not scalar".into(),
        )),
    }
}

pub(crate) fn display_value_opt(value: &Value) -> Option<String> {
    display_value(value)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn nonempty_display(value: &Value) -> Result<Option<String>, NormalizeError> {
    if value.is_null() || is_empty_marker(value) {
        return Ok(None);
    }
    let value = display_value(value)?;
    Ok((!value.trim().is_empty()).then_some(value))
}

fn is_empty_marker(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|value| matches!(value.trim(), "" | "-" | "--" | "N/A" | "n/a"))
}

fn has_any_key(object: &Map<String, Value>, aliases: &[&str]) -> bool {
    aliases.iter().any(|alias| {
        object
            .keys()
            .any(|key| normalize_key(key) == normalize_key(alias))
    })
}

fn is_id_hint(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|character| character.is_ascii_digit())
}

fn normalize_key(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_wrapper_metadata(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "statuscode" | "status" | "message" | "error" | "success" | "data"
    )
}

fn is_stable_section(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "playerstats" | "dst" | "teamstats" | "scoringplays" | "allplaybyplay"
    )
}

fn is_volatile_metadata(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "gamestatus"
            | "gamestatuscode"
            | "currentperiod"
            | "quarter"
            | "phase"
            | "period"
            | "clock"
            | "gameclock"
            | "time"
            | "status"
            | "statuscode"
            | "score"
            | "homescore"
            | "awayscore"
            | "homepoints"
            | "awaypoints"
            | "homepts"
            | "awaypts"
            | "lastplay"
            | "updatedat"
            | "timestamp"
            | "requestedat"
            | "receivedat"
            | "elapsedms"
            | "requesttiming"
            | "sequence"
            | "requestid"
            | "gametime"
    )
}

fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), canonicalize(value)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(canonicalize).collect()),
        value => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfl_model::{LiveGame, LiveGamePhase, Season, TeamAbbr, Week};
    use serde_json::json;
    use time::macros::{date, datetime};

    fn game() -> LiveGame {
        LiveGame {
            game_id: "2026_01_SF_LAR".into(),
            tank01_game_id: "20260910_SF@LAR".into(),
            season_week: nfl_model::SeasonWeek {
                season: Season(2026),
                week: Week(1),
            },
            kickoff: Some(datetime!(2026-09-10 20:35:00 -04:00)),
            home_team: TeamAbbr::LA,
            away_team: TeamAbbr::SF,
        }
    }

    #[test]
    fn recovers_washington_points_allowed_from_halftime_scoring_plays() {
        let game = LiveGame {
            game_id: "2026_12_WAS_ARI".into(),
            tank01_game_id: "20261129_WSH@ARI".into(),
            home_team: TeamAbbr::ARI,
            away_team: TeamAbbr::WAS,
            ..game()
        };
        // Trimmed from the live Tank01 box score (no allPlayByPlay needed).
        let body = json!({
            "gameID": "20261129_WSH@ARI", "currentPeriod": "Halftime",
            "homePts": "7", "awayPts": "7",
            "DST": {
                "away": {"teamAbv": "WSH", "ptsAllowed": "-11", "defensiveInterceptions": "3"},
                "home": {"teamAbv": "ARI", "ptsAllowed": "7", "defTD": "3"}
            },
            "teamStats": {"away": {"team": "WSH"}, "home": {"team": "ARI"}},
            "scoringPlays": [
                {"awayScore": "7", "homeScore": "0", "team": "WSH", "scoreType": "TD",
                 "score": "Jacory Croskey-Merritt 5 Yd Rush (Drew Stevens Kick)"},
                {"awayScore": "7", "homeScore": "7", "team": "ARI", "scoreType": "TD",
                 "score": "Tyler Allgeier 13 Yd pass from Josh Johnson Hjalte Froholdt Fumble Josh Johnson 0 Yd Fumble Recovery Josh Johnson Rush, No Gain (Chad Ryland Kick)"}
            ]
        });
        let snapshot = normalize_box_score(&body, &game, datetime!(2026-11-29 22:50 UTC)).unwrap();
        let defenses = snapshot.defenses.unwrap();
        let washington = defenses
            .iter()
            .find(|row| row.team == TeamAbbr::WAS)
            .unwrap();
        assert_eq!(washington.points_allowed, Some(7));
        assert_eq!(washington.interceptions, 3);
    }

    #[test]
    fn verified_scoring_plays_override_even_plausible_points_allowed() {
        let mut body = json!({
            "homePts": "10", "awayPts": "0",
            "DST": {"away": {"teamAbv": "SF"}},
            "scoringPlays": [
                {"awayScore": "0", "homeScore": "7", "team": "LAR", "scoreType": "TD",
                 "score": "Player 25 Yd Interception Return (Kicker Kick)"},
                {"awayScore": "0", "homeScore": "10", "team": "LAR", "scoreType": "FG",
                 "score": "Kicker 35 Yd Field Goal"}
            ]
        });
        for provider_points in ["10", "11", "unavailable"] {
            body["DST"]["away"]["ptsAllowed"] = json!(provider_points);
            let snapshot = normalize_box_score(&body, &game(), OffsetDateTime::UNIX_EPOCH).unwrap();
            assert_eq!(snapshot.defenses.unwrap()[0].points_allowed, Some(4));
        }
    }

    #[test]
    fn incomplete_or_unclassified_scoring_plays_require_a_plausible_fallback() {
        for play in [
            json!({"awayScore": "0", "homeScore": "3", "team": "LAR", "scoreType": "FG"}),
            json!({"awayScore": "0", "homeScore": "7", "team": "LAR", "scoreType": "TD",
                   "score": "Player Touchdown (Kicker Kick)"}),
        ] {
            for (provider_points, expected) in
                [("-11", None), ("unavailable", None), ("7", Some(7))]
            {
                let body = json!({
                    "homePts": "7", "awayPts": "0",
                    "DST": {"away": {"teamAbv": "SF", "ptsAllowed": provider_points}},
                    "scoringPlays": [play]
                });
                let snapshot =
                    normalize_box_score(&body, &game(), OffsetDateTime::UNIX_EPOCH).unwrap();
                assert_eq!(snapshot.defenses.unwrap()[0].points_allowed, expected);
            }
        }
    }

    #[test]
    fn scores_observed_touchdown_and_defensive_try_variants() {
        for (kind, score, delta, expected) in [
            ("TD", "Josh Allen 1 Yd Run (Tyler Bass Kick)", 7, 7),
            (
                "TD",
                "Malik Willis 1 Yd Run (Riley Patterson PAT failed)",
                6,
                6,
            ),
            ("TD", "Ollie Gordon II 1 Yd Run (Zane Gonzalez Kick)", 7, 7),
            ("TD", "Devin Singletary 30 Yd Rush ", 6, 6),
            (
                "TD",
                "Brock Purdy complete pass to Mike Evans for 2 yards, lateral to Deebo Samuel for 80 yards (Eddy Pineiro Kick)",
                7,
                7,
            ),
            (
                "TD",
                " J.Gibbs up the middle for 1 yard, TOUCHDOWN. J.Bates extra point is GOOD, Center-H.Hatten, Holder-J.Fox.",
                7,
                7,
            ),
            (
                "TD",
                "Oluwafemi Oladejo 14 Yd return of blocked punt (J.Slye kick)",
                7,
                1,
            ),
            ("D2P", "Zyon McCollum Defensive PAT Conversion", 2, 0),
        ] {
            let body = json!({
                "homePts": delta, "awayPts": 0,
                "DST": {"away": {"teamAbv": "SF", "ptsAllowed": "-11"}},
                "scoringPlays": [{"awayScore": 0, "homeScore": delta, "team": "LAR",
                                  "scoreType": kind, "score": score}]
            });
            let snapshot = normalize_box_score(&body, &game(), OffsetDateTime::UNIX_EPOCH).unwrap();
            assert_eq!(
                snapshot.defenses.unwrap()[0].points_allowed,
                Some(expected),
                "{score}"
            );
        }
    }

    #[test]
    fn fumble_recovery_touchdowns_require_matching_possession_evidence() {
        let summary = "Adetomiwa Adebawore Fumble Recovery in End Zone (Spencer Shrader Kick)";
        let defensive = json!({"playPeriod": "Q3", "playClock": "14:48", "teamID": "28",
            "play": "K.McCord sacked. FUMBLES, RECOVERED by LAR-A.Adebawore. TOUCHDOWN. Extra point is GOOD."});
        let offensive =
            json!({"playPeriod": "Q3", "playClock": "14:48", "teamID": "19", "play": summary});
        let unrelated =
            json!({"playPeriod": "Q2", "playClock": "14:48", "teamID": "28", "play": summary});
        let mut body = json!({
            "homePts": 7, "awayPts": 0, "teamIDHome": "19", "teamIDAway": "28",
            "DST": {"away": {"teamAbv": "SF", "ptsAllowed": "5"}},
            "scoringPlays": [{"awayScore": 0, "homeScore": 7, "team": "LAR", "teamID": "19",
                              "scoreType": "TD", "score": summary, "scorePeriod": "Q3", "scoreTime": "14:48"}]
        });
        for (plays, expected) in [
            (json!([defensive, unrelated]), 1),
            (json!([offensive]), 7),
            (json!([unrelated]), 5),
            (json!([defensive, offensive]), 5),
            (
                json!([{"playPeriod": "Q3", "playClock": "14:48", "teamID": "28", "play": "Punt"}]),
                5,
            ),
            (Value::Null, 5),
        ] {
            body["allPlayByPlay"] = plays;
            let snapshot = normalize_box_score(&body, &game(), OffsetDateTime::UNIX_EPOCH).unwrap();
            assert_eq!(
                snapshot.defenses.unwrap()[0].points_allowed,
                Some(expected),
                "{body}"
            );
        }
    }

    #[test]
    fn normalizes_observed_box_aliases_and_omitted_zeros() {
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "gameStatus": "Halftime",
            "currentPeriod": "2nd",
            "gameClock": "00:00",
            "homePts": "7",
            "awayPts": 3,
            "playerStats": {
                "123": {
                    "longName": "Player",
                    "playerID": "123",
                    "teamAbv": "SF",
                    "Passing": {"passCompletions": "2", "passAttempts": "4", "passYds": "-3", "passTD": "1", "int": "0"},
                    "Rushing": {"carries": "", "rushYds": "--", "rushTD": null},
                    "Receiving": {"targets": "N/A", "receptions": "1", "recYds": 8, "recTD": 0}
                }
            }
        });
        let snapshot =
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        assert_eq!(snapshot.phase, LiveGamePhase::InProgress);
        assert_eq!(snapshot.home_score, Some(7));
        let player = &snapshot.players.unwrap()[0];
        assert_eq!(player.completions, 2);
        assert_eq!(player.attempts, 4);
        assert_eq!(player.passing_yards, -3);
        assert_eq!(player.rushing_attempts, 0);
        assert_eq!(player.targets, 0);
        assert_eq!(player.receiving_yards, 8);
        assert_eq!(player.passing_tds, 1);
        assert_eq!(player.rushing_tds, 0);
        assert_eq!(player.receiving_tds, 0);
    }
    #[test]
    fn normalizes_observed_week_three_two_point_conversions() {
        let game = LiveGame {
            game_id: "2026_03_CAR_CLE".into(),
            tank01_game_id: "20260927_CAR@CLE".into(),
            season_week: nfl_model::SeasonWeek {
                season: Season(2026),
                week: Week(3),
            },
            kickoff: Some(datetime!(2026-09-27 17:00:00 UTC)),
            home_team: TeamAbbr::CLE,
            away_team: TeamAbbr::CAR,
        };
        // Trimmed player stats from the Tank01 box score fetched through MCP.
        let value = json!({
            "statusCode": 200,
            "body": {
                "gameID": "20260927_CAR@CLE",
                "gameStatusCode": "2",
                "playerStats": {
                    "3122840": {
                        "playerID": "3122840",
                        "longName": "Deshaun Watson",
                        "teamAbv": "CLE",
                        "Passing": {
                            "passingTwoPointConversion": "1",
                            "passCompletions": "16",
                            "passAttempts": "30",
                            "passYds": "144",
                            "passTD": "2",
                            "int": "0"
                        },
                        "Rushing": {"carries": "11", "rushYds": "45", "rushTD": "0"}
                    },
                    "4832800": {
                        "playerID": "4832800",
                        "longName": "Denzel Boston",
                        "teamAbv": "CLE",
                        "Receiving": {
                            "receivingTwoPointConversion": "1",
                            "receptions": "2",
                            "targets": "4",
                            "recYds": "41",
                            "recTD": "0"
                        }
                    }
                }
            }
        });
        let snapshot =
            normalize_box_score(&value, &game, datetime!(2026-09-27 21:00:00 UTC)).unwrap();
        let players = snapshot.players.unwrap();
        assert_eq!(players.len(), 2);
        for espn_id in ["3122840", "4832800"] {
            let player = players
                .iter()
                .find(|player| player.espn_id.as_ref().is_some_and(|id| id.0 == espn_id))
                .unwrap();
            assert_eq!(player.two_point_conversions, 1, "ESPN player {espn_id}");
        }
    }

    #[test]
    fn normalizes_observed_rushing_two_point_conversion() {
        // Tank01's Week 2 Travis Etienne stats use the same singular field form.
        let value = json!({
            "playerStats": {
                "4239996": {
                    "playerID": "4239996",
                    "longName": "Travis Etienne Jr.",
                    "Rushing": {
                        "rushAvg": "3.1",
                        "rushYds": "25",
                        "rushingTwoPointConversion": "1",
                        "carries": "8",
                        "longRush": "8",
                        "rushTD": "0"
                    }
                }
            }
        });
        let snapshot =
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        let player = &snapshot.players.unwrap()[0];
        assert_eq!(player.two_point_conversions, 1);
        assert_eq!(player.rushing_attempts, 8);
        assert_eq!(player.rushing_yards, 25);
    }

    #[test]
    fn normalizes_two_point_conversion_totals_without_double_counting() {
        let cases = [
            (
                json!({
                    "Passing": {"passingTwoPointConversion": "1"},
                    "Rushing": {"rushingTwoPointConversion": "2"},
                    "Receiving": {"receivingTwoPointConversion": "1"},
                    "twoPointConversions": "4"
                }),
                4,
            ),
            (
                json!({"Passing": {"passingTwoPointConversion": "0"}, "twoPointConversions": "1"}),
                0,
            ),
            (json!({"twoPointConversions": "2"}), 2),
            (json!({"passTwo": "1", "rushTwo": "1", "recTwo": "1"}), 3),
            (json!({"playerID": "1"}), 0),
        ];
        for (stats, expected) in cases {
            let value = json!({"playerStats": {"1": stats}});
            let snapshot =
                normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
            let player = &snapshot.players.unwrap()[0];
            assert_eq!(player.two_point_conversions, expected, "stats: {stats}");
        }
    }

    #[test]
    fn rejects_invalid_two_point_conversion_counts() {
        for (category, field) in [
            ("Passing", "passingTwoPointConversion"),
            ("Rushing", "rushingTwoPointConversion"),
            ("Receiving", "receivingTwoPointConversion"),
        ] {
            for count in [json!("-1"), json!("1.5"), json!("invalid"), json!(true)] {
                let value = json!({"playerStats": {"1": {category: {field: count}}}});
                assert!(
                    matches!(
                        normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)),
                        Err(NormalizeError::Invalid(_))
                    ),
                    "{category}.{field}: {count}"
                );
            }
        }
    }

    #[test]
    fn falls_back_to_flat_exact_metric_aliases_without_context() {
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "playerStats": [{
                "playerID": "1",
                "team": "SF",
                "passYds": "42",
                "rushYds": "-3"
            }]
        });
        let snapshot =
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        let player = &snapshot.players.unwrap()[0];
        assert_eq!(player.passing_yards, 42);
        assert_eq!(player.rushing_yards, -3);
    }

    #[test]
    fn does_not_bleed_generic_metrics_between_categories() {
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "playerStats": [{
                "playerID": "1",
                "team": "SF",
                "Passing": {},
                "Rushing": {},
                "Receiving": {"td": "1"},
                "Defense": {"int": "2"}
            }]
        });
        let snapshot =
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        let player = &snapshot.players.unwrap()[0];
        assert_eq!(player.passing_tds, 0);
        assert_eq!(player.passing_interceptions, 0);
        assert_eq!(player.rushing_tds, 0);
        assert_eq!(player.receiving_tds, 1);
    }

    #[test]
    fn keeps_requested_game_team_spelling_across_tank01_aliases() {
        let mut game = game();
        game.home_team = TeamAbbr::LA;
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "playerStats": [{
                "playerID": "1",
                "team": "LAR",
                "Rushing": {"rushYds": "4"}
            }],
            "DST": {"home": {"teamAbv": "LAR", "defensiveInterceptions": "1"}},
            "teamStats": {"home": {"team": "LAR", "ptsAllowed": "7"}}
        });
        let snapshot =
            normalize_box_score(&value, &game, datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        let player = &snapshot.players.unwrap()[0];
        assert_eq!(player.team, Some(TeamAbbr::LA));
        assert_eq!(player.opponent, Some(TeamAbbr::SF));
        let defense = &snapshot.defenses.unwrap()[0];
        assert_eq!(defense.team, TeamAbbr::LA);
        assert_eq!(defense.opponent, TeamAbbr::SF);
        assert_eq!(defense.interceptions, 1);
    }
    #[test]
    fn normalizes_tank01_fantasy_points_and_live_projections() {
        let game = LiveGame {
            game_id: "2026_15_ATL_CLE".into(),
            tank01_game_id: "20261213_ATL@CLE".into(),
            season_week: nfl_model::SeasonWeek {
                season: Season(2026),
                week: Week(15),
            },
            kickoff: Some(datetime!(2026-12-13 13:00:00 -05:00)),
            home_team: TeamAbbr::CLE,
            away_team: TeamAbbr::ATL,
        };
        let player = |snapshot: &LiveGameSnapshot, espn_id: &str| {
            snapshot
                .players
                .iter()
                .flatten()
                .find(|player| player.espn_id == Some(EspnPlayerId(espn_id.into())))
                .cloned()
                .expect("player row")
        };
        for line in include_str!("../tests/fixtures/tank01_box_projection_bodies.ndjson").lines() {
            let record: Value = serde_json::from_str(line).unwrap();
            let snapshot =
                normalize_box_score(&record["body"], &game, datetime!(2026-12-13 21:00 UTC))
                    .unwrap();
            match record["kind"].as_str().unwrap() {
                "final" => {
                    assert_eq!(snapshot.phase, LiveGamePhase::Final);
                    let london = player(&snapshot, "4426502");
                    assert_eq!(london.receiving_yards, 126);
                    assert_eq!(london.fantasy_points, Some(22.6));
                    assert_eq!(
                        london.fantasy_points_projection,
                        Some(22.6),
                        "a final game projects its actual points"
                    );
                }
                kind => panic!("unexpected fixture kind {kind}"),
            }
        }
    }

    #[test]
    fn normalizes_trimmed_synthetic_tank01_capture() {
        let mut game = game();
        game.home_team = TeamAbbr::LA;
        let mut final_snapshot = None;
        let mut saw_play_by_play = false;
        for line in include_str!("../tests/fixtures/tank01_box_bodies.ndjson").lines() {
            let record: Value = serde_json::from_str(line).unwrap();
            let kind = record["kind"].as_str().unwrap();
            let body = &record["body"];
            if kind == "pregame" {
                assert!(pregame_message(body).is_some());
                continue;
            }
            if kind == "play_by_play" {
                saw_play_by_play = body["allPlayByPlay"]
                    .as_array()
                    .is_some_and(|plays| !plays.is_empty());
            }
            let snapshot =
                normalize_box_score(body, &game, datetime!(2026-09-11 01:00:00 UTC)).unwrap();
            if kind == "final" {
                final_snapshot = Some(snapshot);
            } else {
                assert_eq!(snapshot.phase, LiveGamePhase::InProgress);
            }
        }
        assert!(saw_play_by_play);
        let snapshot = final_snapshot.expect("fixture must contain a final snapshot");
        assert_eq!(snapshot.phase, LiveGamePhase::Final);
        assert_eq!(snapshot.home_score, Some(7));
        assert_eq!(snapshot.away_score, Some(27));

        let players = snapshot.players.unwrap();
        let stafford = players
            .iter()
            .find(|player| {
                player
                    .espn_id
                    .as_ref()
                    .is_some_and(|espn_id| espn_id.0 == "12483")
            })
            .unwrap();
        assert_eq!(stafford.passing_yards, 155);
        assert_eq!(stafford.rushing_yards, -1);
        assert_eq!(stafford.attempts, 25);
        assert_eq!(stafford.completions, 15);
        assert_eq!(stafford.passing_interceptions, 1);

        let evans = players
            .iter()
            .find(|player| {
                player
                    .espn_id
                    .as_ref()
                    .is_some_and(|espn_id| espn_id.0 == "16737")
            })
            .unwrap();
        assert_eq!(evans.receiving_yards, 49);
        assert_eq!(evans.receptions, 6);
        assert_eq!(evans.receiving_tds, 1);

        let defenses = snapshot.defenses.unwrap();
        let sf = defenses
            .iter()
            .find(|defense| defense.team == TeamAbbr::SF)
            .unwrap();
        assert_eq!(sf.interceptions, 1);
        assert_eq!(sf.fumble_recoveries, 1);
        assert_eq!(sf.points_allowed, Some(7));
        assert_eq!(sf.interceptions * 2 + sf.fumble_recoveries * 2 + 4, 8);

        let la = defenses
            .iter()
            .find(|defense| defense.team == TeamAbbr::LA)
            .unwrap();
        assert_eq!(la.interceptions, 1);
        assert_eq!(la.points_allowed, Some(27));
        assert_eq!(la.interceptions * 2, 2);
    }

    #[test]
    fn preserves_absent_and_present_empty_sections() {
        let absent = normalize_box_score(
            &json!({"gameID":"20260910_SF@LAR"}),
            &game(),
            datetime!(2026-09-11 01:00:00 UTC),
        )
        .unwrap();
        assert_eq!(absent.players, None);
        assert_eq!(absent.defenses, None);
        let empty = normalize_box_score(
            &json!({"gameID":"20260910_SF@LAR", "playerStats": {}, "DST": [], "teamStats": {}}),
            &game(),
            datetime!(2026-09-11 01:00:00 UTC),
        )
        .unwrap();
        assert_eq!(empty.players, Some(Vec::new()));
        assert_eq!(empty.defenses, Some(Vec::new()));
    }

    #[test]
    fn rejects_negative_counts_and_conflicting_identity() {
        let negative = json!({"gameID":"20260910_SF@LAR", "playerStats":[{"playerID":"1", "team":"SF", "Passing":{"passAttempts":"-1"}}]});
        assert!(matches!(
            normalize_box_score(&negative, &game(), datetime!(2026-09-11 01:00:00 UTC)),
            Err(NormalizeError::Invalid(_))
        ));
        let conflict = json!({"gameID":"20260910_SF@LAR", "playerStats":[{"playerID":"1", "espnId":"2", "team":"SF"}]});
        assert!(matches!(
            normalize_box_score(&conflict, &game(), datetime!(2026-09-11 01:00:00 UTC)),
            Err(NormalizeError::IdentityConflict(_))
        ));
        let map_conflict = json!({
            "gameID": "20260910_SF@LAR",
            "playerStats": {"1": {"playerID": "2", "team": "SF"}}
        });
        assert!(matches!(
            normalize_box_score(&map_conflict, &game(), datetime!(2026-09-11 01:00:00 UTC)),
            Err(NormalizeError::IdentityConflict(_))
        ));
        let wrong_game = json!({
            "OTHER_GAME": {
                "playerStats": [{"playerID": "1", "team": "SF"}]
            },
            "OTHER_GAME_2": {
                "DST": []
            }
        });
        assert!(matches!(
            normalize_box_score(&wrong_game, &game(), datetime!(2026-09-11 01:00:00 UTC)),
            Err(NormalizeError::IdentityConflict(_))
        ));
    }

    #[test]
    fn merges_dst_over_team_stats_without_player_defender_aggregation() {
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "playerStats": [{"playerID":"99", "team":"SF", "Defense":{"sacks":"99"}}],
            "DST": {"away": {"teamAbv":"SF", "sacks":"1", "defensiveInterceptions":"2", "blockedFG":"1"}},
            "teamStats": {"away": {"teamAbv":"SF", "sacks":"9", "fumblesRecovered":"3", "blockedPunt":"2"}}
        });
        let snapshot =
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)).unwrap();
        let defense = &snapshot.defenses.unwrap()[0];
        assert_eq!(defense.sacks, 1);
        assert_eq!(defense.interceptions, 2);
        assert_eq!(defense.fumble_recoveries, 3);
        assert_eq!(defense.blocked_kicks, 1);
        assert!(defense.dst_present && defense.team_stats_present);
    }
    #[test]
    fn rejects_conflicting_defense_map_identity() {
        let value = json!({
            "gameID": "20260910_SF@LAR",
            "DST": {"SF": {"team": "LAR", "sacks": "1"}}
        });
        assert!(matches!(
            normalize_box_score(&value, &game(), datetime!(2026-09-11 01:00:00 UTC)),
            Err(NormalizeError::IdentityConflict(_))
        ));
    }

    #[test]
    fn maps_scoreboard_status_and_unknown_status() {
        let scoreboard = normalize_scoreboard(&json!({
            "a": {"gameID":"a", "home":"LAR", "away":"SF", "gameStatusCode":"0"},
            "b": {"gameID":"b", "home":"KC", "away":"BUF", "gameStatus":"mystery"}
        }))
        .unwrap();
        assert_eq!(scoreboard.games[0].phase, LiveGamePhase::Scheduled);
        assert_eq!(scoreboard.games[1].phase, LiveGamePhase::Unknown);
        let nested = normalize_scoreboard(&json!({
            "games": [{
                "gameID": "c",
                "homeTeam": {"abbreviation": "LA"},
                "awayTeam": {"teamAbbr": "SFO"},
                "status": "scheduled"
            }]
        }))
        .unwrap();
        assert_eq!(nested.games[0].home_team, TeamAbbr::LA);
        assert_eq!(nested.games[0].away_team, TeamAbbr::SF);
        assert!(
            normalize_scoreboard(&json!({"games": []}))
                .unwrap()
                .games
                .is_empty()
        );
        assert!(matches!(
            normalize_scoreboard(&json!({"error": "quota exceeded"})),
            Err(NormalizeError::Invalid(_))
        ));
        assert!(matches!(
            normalize_scoreboard(&json!({
                "a": {"gameID": "b", "home": "LAR", "away": "SF"}
            })),
            Err(NormalizeError::IdentityConflict(_))
        ));
    }

    #[test]
    fn stable_projection_ignores_clock_but_keeps_stats_and_unknown_fields() {
        let first = json!({
            "gameStatus": "Live",
            "gameClock": "10:00",
            "phase": "1",
            "quarter": "1",
            "playerStats": {"1": {"rushing": {"rushYds": "4"}}},
            "scoringPlays": [{"id": 1}],
            "allPlayByPlay": [{"id": 1}],
            "unknown": "kept"
        });
        let clock = json!({
            "gameStatus": "Live",
            "gameClock": "09:00",
            "phase": "2",
            "quarter": "2",
            "playerStats": {"1": {"rushing": {"rushYds": "4"}}},
            "scoringPlays": [{"id": 1}],
            "allPlayByPlay": [{"id": 1}],
            "unknown": "changed-but-excluded"
        });
        let stat = json!({
            "gameStatus": "Live",
            "gameClock": "09:00",
            "playerStats": {"1": {"rushing": {"rushYds": "5"}}},
            "scoringPlays": [{"id": 1}],
            "allPlayByPlay": [{"id": 1}]
        });
        let scoring = json!({
            "gameStatus": "Live",
            "gameClock": "09:00",
            "playerStats": {"1": {"rushing": {"rushYds": "4"}}},
            "scoringPlays": [{"id": 2}],
            "allPlayByPlay": [{"id": 1}]
        });
        let play = json!({
            "gameStatus": "Live",
            "gameClock": "09:00",
            "playerStats": {"1": {"rushing": {"rushYds": "4"}}},
            "scoringPlays": [{"id": 1}],
            "allPlayByPlay": [{"id": 2}]
        });
        let volatile_first = json!({
            "gameStatus": "Live",
            "gameClock": "10:00",
            "phase": "1",
            "quarter": "1",
            "homePts": "7",
            "awayPts": "3",
            "rawUnknown": {"a": 1}
        });
        let volatile_changed = json!({
            "gameStatus": "Completed",
            "gameClock": "",
            "phase": "Final",
            "quarter": "4",
            "homePts": "8",
            "awayPts": "3",
            "rawUnknown": {"a": 1}
        });
        assert_eq!(
            stable_projection(&volatile_first),
            stable_projection(&volatile_changed)
        );
        assert_eq!(stable_projection(&first), stable_projection(&clock));
        assert_ne!(stable_projection(&first), stable_projection(&stat));
        assert_ne!(stable_projection(&first), stable_projection(&scoring));
        assert_ne!(stable_projection(&first), stable_projection(&play));
        let fallback =
            stable_projection(&json!({"status":"Live", "clock":"1", "rawUnknown": {"b":1,"a":2}}));
        assert_eq!(fallback["rawUnknown"]["a"], 2);
    }

    #[test]
    fn recognizes_pregame_error() {
        assert_eq!(
            pregame_message_for(
                &json!({
                    "20260910_SF@LAR": {
                        "error": "Game hasn't started yet, it will start at 8:35p(ET)."
                    }
                }),
                Some("20260910_SF@LAR")
            )
            .unwrap(),
            Some("Game hasn't started yet, it will start at 8:35p(ET).".into())
        );
        assert_eq!(
            pregame_message(
                &json!({"error":"Game hasn't started yet, it will start at 8:35p(ET)."})
            ),
            Some("Game hasn't started yet, it will start at 8:35p(ET).".into())
        );
        assert_eq!(
            pregame_message(&json!({"error":"unknown provider failure"})),
            None
        );
    }

    #[test]
    fn date_is_serializable_for_live_contract() {
        let slate = nfl_model::LiveSlate {
            date: date!(2026 - 09 - 10),
            games: vec![game()],
        };
        let encoded = serde_json::to_string(&slate).unwrap();
        assert!(encoded.contains("2026-09-10"));
    }
}
