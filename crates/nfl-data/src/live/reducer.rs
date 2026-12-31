//! Folds live updates into per-game live state for the live slate, and
//! scores one player or defense against that state.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use nfl_model::{
    EspnPlayerId, Game, InjuryDesignation, LiveGame, LiveGamePhase, LiveGameSnapshot,
    LivePlayerStats, LiveTeamStats, NflPlayerId, PlayerWeekStats, TeamAbbr,
};
use time::OffsetDateTime;

use super::identity::{IdentityMatch, IdentityRecord, LiveIdentityIndex, normalize_name};
use super::{Coverage, GAME_REGULATION_MINUTES, GameClock, LiveUpdate, PickScore, ScoreSource};
use crate::scoring;
use crate::slates::SlateId;

/// How long an in-progress game's last observation stays fresh.
const OBSERVATION_FRESHNESS: time::Duration = time::Duration::seconds(60);

/// A leading team passes less in the rest of the game, and a trailing team more: 3.5% for each
/// point, up to 14 points, once the whole game has been played.
const PASSING_CHANGE_PER_POINT: f64 = 0.035;
const LARGEST_LEAD: f64 = 14.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveGameState {
    pub(crate) game: Game,
    pub(crate) phase: LiveGamePhase,
    pub(crate) period: Option<String>,
    pub(crate) clock: Option<String>,
    pub(crate) home_score: Option<i32>,
    pub(crate) away_score: Option<i32>,
    pub(crate) status_observed: bool,
    pub(crate) players: HashMap<NflPlayerId, PlayerWeekStats>,
    pub(crate) unmatched_players: UnmatchedPlayers,
    pub(crate) ruled_out: Option<Vec<EspnPlayerId>>,
    pub(crate) player_observed_at: Option<OffsetDateTime>,
    pub(crate) player_stale: bool,
    pub(crate) defenses: HashMap<TeamAbbr, LiveTeamStats>,
    pub(crate) defense_observed_at: HashMap<TeamAbbr, OffsetDateTime>,
    pub(crate) defense_stale: HashMap<TeamAbbr, bool>,
}

/// Identity evidence from unmatched box-score rows used to decide if an absent player scored zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UnmatchedPlayers {
    with_espn_id: bool,
    with_sleeper_id: bool,
    without_id: bool,
    normalized_names: BTreeSet<String>,
    ambiguous_candidates: BTreeSet<NflPlayerId>,
}

impl UnmatchedPlayers {
    fn record(&mut self, player: &LivePlayerStats, identity: &IdentityMatch) {
        if let IdentityMatch::Ambiguous(candidates) = identity {
            self.ambiguous_candidates.extend(candidates.iter().cloned());
        }
        if player.espn_id.is_some() {
            self.with_espn_id = true;
        } else if player.sleeper_id.is_some() {
            self.with_sleeper_id = true;
        } else {
            self.without_id = true;
        }
        if let Some(name) = &player.name {
            self.normalized_names.insert(normalize_name(name));
        }
    }

    // A row whose ID the player has always resolves to them, so only an unknown ID or
    // a missing one leaves room for doubt. A shared name guards against stale ID data.
    fn could_be(&self, player: &IdentityRecord) -> bool {
        self.ambiguous_candidates.contains(&player.gsis_id)
            || self.without_id
            || (self.with_espn_id && player.espn_ids.is_empty())
            || (self.with_sleeper_id && !player.has_sleeper_id)
            || !self.normalized_names.is_disjoint(&player.normalized_names)
    }
}

impl LiveGameState {
    fn new(game: Game, now: OffsetDateTime) -> Self {
        let phase = if game.kickoff_eastern().is_some_and(|kickoff| now < kickoff) {
            LiveGamePhase::Scheduled
        } else {
            LiveGamePhase::Unknown
        };
        Self {
            game,
            phase,
            period: None,
            clock: None,
            home_score: None,
            away_score: None,
            status_observed: false,
            players: HashMap::new(),
            unmatched_players: Default::default(),
            ruled_out: None,
            player_observed_at: None,
            player_stale: false,
            defenses: HashMap::new(),
            defense_observed_at: HashMap::new(),
            defense_stale: HashMap::new(),
        }
    }

    fn team_is_scheduled(&self, team: &TeamAbbr) -> bool {
        self.game.home_team == *team || self.game.away_team == *team
    }

    fn mark_stale(&mut self) {
        self.player_stale = true;
        for team in [self.game.home_team, self.game.away_team] {
            self.defense_stale.insert(team, true);
        }
    }

    fn player_is_stale_at(&self, now: OffsetDateTime) -> bool {
        self.phase_requires_observation()
            && (self.player_stale
                || self
                    .player_observed_at
                    .is_none_or(|at| now - at > OBSERVATION_FRESHNESS))
    }

    fn defense_is_stale_at(&self, team: &TeamAbbr, now: OffsetDateTime) -> bool {
        self.phase_requires_observation()
            && (self.defense_stale.get(team).copied().unwrap_or(false)
                || self
                    .defense_observed_at
                    .get(team)
                    .is_none_or(|at| now - *at > OBSERVATION_FRESHNESS))
    }

    fn phase_requires_observation(&self) -> bool {
        self.phase == LiveGamePhase::InProgress
    }

    fn clock(&self) -> GameClock {
        GameClock {
            phase: self.phase,
            period: self.period.clone(),
            clock: self.clock.clone(),
        }
    }

    fn minutes_remaining(&self, now: OffsetDateTime) -> f64 {
        match self.phase {
            // An unknowable phase is a data gap, not a late game: showing no
            // minutes would false-red every entry.
            LiveGamePhase::Scheduled | LiveGamePhase::Unknown => GAME_REGULATION_MINUTES,
            LiveGamePhase::Final => 0.0,
            LiveGamePhase::InProgress => {
                let label = self.period.as_deref();
                let (period, clock) = match label.and_then(quarter_break) {
                    Some(period) => (Some(period), Some(0)),
                    None => (period_number(label), clock_seconds(self.clock.as_deref())),
                };
                match (period, clock) {
                    (Some(n), _) if n >= 5 => 0.0,
                    (Some(n), Some(secs)) if (1..=4).contains(&n) => {
                        60.0 - 15.0 * (n - 1) as f64 - (900.0 - secs as f64) / 60.0
                    }
                    (Some(n), None) if (1..=4).contains(&n) => {
                        // A mid-quarter provider glitch; the next frame corrects it.
                        60.0 - 15.0 * (n - 1) as f64
                    }
                    _ => self.wall_clock_minutes_remaining(now),
                }
            }
        }
    }

    fn wall_clock_minutes_remaining(&self, now: OffsetDateTime) -> f64 {
        let Some(kickoff) = self.game.kickoff_eastern() else {
            return GAME_REGULATION_MINUTES;
        };
        let elapsed = (now - kickoff).whole_seconds() as f64;
        let drained = (elapsed / (3.0 * 3600.0)).clamp(0.0, 1.0);
        GAME_REGULATION_MINUTES * (1.0 - drained)
    }

    /// A pick's live projection. Before kickoff it is the pregame projection;
    /// once final, its points. In between it is the points so far plus `rest`,
    /// the points the pick is expected to add.
    fn projection(
        &self,
        points: Option<f64>,
        row: Row,
        pregame: Option<f64>,
        rest: Option<f64>,
        now: OffsetDateTime,
    ) -> Option<f64> {
        match (self.phase, row) {
            (_, Row::Out) if self.kicked_off(now) => points.or(Some(0.0)),
            (LiveGamePhase::Scheduled, _) | (_, Row::Out) => pregame,
            (LiveGamePhase::Final, Row::NoStats) => Some(0.0),
            (_, Row::NoStats) => rest,
            (LiveGamePhase::Final, _) => points,
            (_, Row::Missing) => pregame,
            (_, Row::Observed) => points.map(|points| points + rest.unwrap_or(0.0)),
        }
    }

    /// A provider's pregame status wins over the schedule; without a known
    /// phase the scheduled kickoff decides.
    fn kicked_off(&self, now: OffsetDateTime) -> bool {
        match self.phase {
            LiveGamePhase::InProgress | LiveGamePhase::Final => true,
            LiveGamePhase::Scheduled if self.status_observed => false,
            LiveGamePhase::Scheduled | LiveGamePhase::Unknown => self
                .game
                .kickoff_eastern()
                .is_some_and(|kickoff| now >= kickoff),
        }
    }

    fn remaining_share(&self, pregame: Option<f64>, now: OffsetDateTime) -> Option<f64> {
        pregame.map(|pregame| pregame * self.minutes_remaining(now) / GAME_REGULATION_MINUTES)
    }

    fn player_rest_of_game(
        &self,
        team: &TeamAbbr,
        position: Option<&str>,
        pregame: Option<f64>,
        now: OffsetDateTime,
    ) -> Option<f64> {
        let rest = self.remaining_share(pregame, now)?;
        if !matches!(position, Some("QB" | "WR" | "TE")) {
            return Some(rest);
        }
        let home_lead = f64::from(self.home_score.unwrap_or(0) - self.away_score.unwrap_or(0));
        let lead = if *team == self.game.home_team {
            home_lead
        } else {
            -home_lead
        }
        .clamp(-LARGEST_LEAD, LARGEST_LEAD);
        let played = 1.0 - self.minutes_remaining(now) / GAME_REGULATION_MINUTES;
        Some(rest * (1.0 - PASSING_CHANGE_PER_POINT * lead * played))
    }

    /// Negative when the expected points allowed cost more than the plays add.
    fn defense_rest_of_game(
        &self,
        stats: &LiveTeamStats,
        pregame: Option<f64>,
        pregame_allowed: Option<f64>,
        now: OffsetDateTime,
    ) -> Option<f64> {
        let tier = scoring::points_allowed_points;
        let allowed = f64::from(stats.points_allowed?);
        let plays = self.remaining_share(Some(pregame? - tier(pregame_allowed?)), now)?;
        let expected = allowed + self.remaining_share(pregame_allowed, now)?;
        Some(plays + tier(expected) - tier(allowed))
    }

    /// Before the game is under way a pick scores a known zero, unless its
    /// kickoff has passed with no status ever observed.
    fn scheduled_contribution(&self, now: OffsetDateTime) -> Contribution {
        if self.status_observed
            || self
                .game
                .kickoff_eastern()
                .is_some_and(|kickoff| now < kickoff)
        {
            Contribution::ScheduledZero
        } else {
            Contribution::Unavailable
        }
    }
}

fn period_number(period: Option<&str>) -> Option<u32> {
    let period = period?;
    if period.ends_with("OT") {
        return Some(5);
    }
    let digits: String = period.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The quarter just ended when the source reports a break, which comes without
/// a clock: "Halftime" or "End of 1st".
fn quarter_break(period: &str) -> Option<u32> {
    if period.eq_ignore_ascii_case("halftime") {
        return Some(2);
    }
    period
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("end of"))
        .then(|| period_number(Some(period)))
        .flatten()
}

fn clock_seconds(clock: Option<&str>) -> Option<u32> {
    let (minutes, seconds) = clock?.split_once(':')?;
    let minutes: u64 = minutes.trim().parse().ok()?;
    let seconds: u64 = seconds.trim().parse().ok()?;
    Some((minutes * 60 + seconds).min(900) as u32)
}

/// The live slate's state as one publication: every game's latest view and
/// the identity index its box-score rows were matched with.
#[derive(Debug, Clone)]
pub struct LiveSlateSnapshot {
    pub(crate) slate: SlateId,
    pub(crate) games: Vec<Game>,
    pub(crate) game_states: HashMap<String, LiveGameState>,
    pub(crate) identity: Arc<LiveIdentityIndex>,
}

impl LiveSlateSnapshot {
    fn game_for_team(&self, team: &TeamAbbr) -> Option<&LiveGameState> {
        self.game_states
            .values()
            .find(|state| state.team_is_scheduled(team))
    }

    pub(crate) fn scored_games(&self) -> Vec<Game> {
        self.games
            .iter()
            .map(|game| {
                let mut game = game.clone();
                if let Some(state) = self.game_states.get(&game.game_id) {
                    game.home_score = state.home_score;
                    game.away_score = state.away_score;
                }
                game
            })
            .collect()
    }

    pub(crate) fn has_active_game(&self) -> bool {
        self.game_states
            .values()
            .any(|state| state.phase == LiveGamePhase::InProgress)
    }

    pub(crate) fn all_games_final(&self) -> bool {
        self.game_states
            .values()
            .all(|state| state.phase == LiveGamePhase::Final)
    }

    pub(crate) fn is_delayed(&self, now: OffsetDateTime) -> bool {
        self.game_states.values().any(|state| {
            state.player_is_stale_at(now)
                || state.defense_is_stale_at(&state.game.home_team, now)
                || state.defense_is_stale_at(&state.game.away_team, now)
        })
    }

    /// `pregame` is the player's stored pregame projection and `injury` his
    /// latest report designation.
    pub(crate) fn player_score(
        &self,
        id: &NflPlayerId,
        pregame: Option<f64>,
        injury: Option<InjuryDesignation>,
        now: OffsetDateTime,
    ) -> PickScore {
        let record = self.identity.record(id);
        let team = self.identity.scheduled_team(id);
        let state = team.and_then(|team| self.game_for_team(team));
        let contribution = match state {
            None => Contribution::Unavailable,
            Some(state) => match state.phase {
                LiveGamePhase::Scheduled => state.scheduled_contribution(now),
                LiveGamePhase::InProgress | LiveGamePhase::Final | LiveGamePhase::Unknown => {
                    if let Some(stats) = state.players.get(id) {
                        Contribution::Observed(scoring::score_player(stats).total)
                    } else if state.player_observed_at.is_some()
                        && let Some(record) = record
                        && !state.unmatched_players.could_be(record)
                    {
                        Contribution::Observed(0.0)
                    } else {
                        Contribution::Unavailable
                    }
                }
            },
        };
        // A row matched by ESPN id still names the player's game when the
        // identity index has no team for them.
        let row = self
            .game_states
            .values()
            .find_map(|state| state.players.get(id));
        let stats = row.filter(|_| contribution.counts_stats());
        let points = contribution.points();
        let projected_points = match team.zip(state) {
            None => pregame,
            Some((team, state)) => {
                // The injury report can be half an hour old.
                let out = match &state.ruled_out {
                    Some(ids) => record
                        .is_some_and(|record| ids.iter().any(|id| record.espn_ids.contains(&id.0))),
                    None => injury == Some(InjuryDesignation::Out),
                };
                let row = if out {
                    Row::Out
                } else if state.players.contains_key(id) {
                    Row::Observed
                } else {
                    Row::NoStats
                };
                let position = self.identity.position(id);
                let rest = state.player_rest_of_game(team, position, pregame, now);
                state.projection(points, row, pregame, rest, now)
            }
        };
        PickScore {
            points,
            projected_points,
            coverage: contribution.coverage(),
            score: stats.map(scoring::score_player).unwrap_or_default(),
            team: row.map(|row| row.team),
            opponent: row.and_then(|row| row.opponent),
            stats: stats.cloned(),
            has_stats: stats.is_some(),
            game: state.map(LiveGameState::clock),
            stale: state.is_some_and(|state| state.player_is_stale_at(now)),
            minutes_remaining: state.map_or(GAME_REGULATION_MINUTES, |state| {
                state.minutes_remaining(now)
            }),
            source: Some(ScoreSource::Provisional),
        }
    }

    /// `pregame` and `pregame_allowed` are the defense's stored projected points
    /// and points allowed.
    pub(crate) fn defense_score(
        &self,
        team: &TeamAbbr,
        pregame: Option<f64>,
        pregame_allowed: Option<f64>,
        now: OffsetDateTime,
    ) -> PickScore {
        let state = self.game_for_team(team);
        let stats = state.and_then(|state| state.defenses.get(team));
        let contribution = match state {
            None => Contribution::Unavailable,
            Some(state) => match state.phase {
                LiveGamePhase::Scheduled => state.scheduled_contribution(now),
                LiveGamePhase::InProgress | LiveGamePhase::Final | LiveGamePhase::Unknown => stats
                    .map(|stats| {
                        let points = scoring::score_live_defense(stats).total;
                        if stats.points_allowed.is_some() {
                            Contribution::Observed(points)
                        } else {
                            Contribution::Partial(points)
                        }
                    })
                    .unwrap_or(Contribution::Unavailable),
            },
        };
        let row = stats;
        let stats = row.filter(|_| contribution.counts_stats());
        let points = contribution.points();
        PickScore {
            points,
            projected_points: match state {
                None => pregame,
                Some(state) => {
                    let rest = row.and_then(|stats| {
                        state
                            .defense_rest_of_game(stats, pregame, pregame_allowed, now)
                            .or_else(|| state.remaining_share(pregame, now))
                    });
                    let row = row.map_or(Row::Missing, |_| Row::Observed);
                    state.projection(points, row, pregame, rest, now)
                }
            },
            coverage: contribution.coverage(),
            score: stats.map(scoring::score_live_defense).unwrap_or_default(),
            team: row.map(|row| row.team),
            opponent: row.map(|row| row.opponent),
            stats: None,
            has_stats: stats.is_some(),
            game: state.map(LiveGameState::clock),
            stale: state.is_some_and(|state| state.defense_is_stale_at(team, now)),
            minutes_remaining: state.map_or(GAME_REGULATION_MINUTES, |state| {
                state.minutes_remaining(now)
            }),
            source: Some(ScoreSource::Provisional),
        }
    }
}

/// Whether a pick has a box-score row.
#[derive(Debug, Clone, Copy)]
enum Row {
    /// A defense's row has not arrived: a data gap, so its pregame line stands.
    Missing,
    /// A source lists a player only once he records a stat, so a player without
    /// a row has scored nothing yet.
    NoStats,
    /// A player who is ruled out, with or without a row.
    Out,
    Observed,
}

#[derive(Debug, Clone, Copy)]
enum Contribution {
    ScheduledZero,
    Observed(f64),
    Partial(f64),
    Unavailable,
}

impl Contribution {
    fn points(self) -> Option<f64> {
        match self {
            Self::ScheduledZero => Some(0.0),
            Self::Observed(points) | Self::Partial(points) => Some(points),
            Self::Unavailable => None,
        }
    }

    fn coverage(self) -> Coverage {
        match self {
            Self::Unavailable => Coverage::Unavailable,
            Self::Partial(_) => Coverage::Partial,
            Self::ScheduledZero | Self::Observed(_) => Coverage::Complete,
        }
    }

    /// Whether the box-score row behind the points is worth showing.
    fn counts_stats(self) -> bool {
        matches!(self, Self::Observed(_) | Self::Partial(_))
    }
}

pub(crate) struct SnapshotReducer {
    slate: SlateId,
    games: Vec<Game>,
    identity: Arc<LiveIdentityIndex>,
    game_states: HashMap<String, LiveGameState>,
}

impl SnapshotReducer {
    pub(crate) fn new(
        slate: SlateId,
        games: Vec<Game>,
        identity: Arc<LiveIdentityIndex>,
        now: OffsetDateTime,
    ) -> Self {
        let game_states = games
            .iter()
            .map(|game| (game.game_id.clone(), LiveGameState::new(game.clone(), now)))
            .collect();
        Self {
            slate,
            games,
            identity,
            game_states,
        }
    }

    pub(crate) fn apply(&mut self, update: &LiveUpdate, feed_games: &[LiveGame]) {
        match update {
            LiveUpdate::Game(snapshot) => self.apply_game(snapshot),
            LiveUpdate::Failed => {
                for game in feed_games {
                    if let Some(state) = self.game_states.get_mut(&game.game_id) {
                        state.mark_stale();
                    }
                }
            }
        }
    }

    pub(crate) fn snapshot(&self) -> LiveSlateSnapshot {
        LiveSlateSnapshot {
            slate: self.slate,
            games: self.games.clone(),
            game_states: self.game_states.clone(),
            identity: self.identity.clone(),
        }
    }

    fn apply_game(&mut self, snapshot: &LiveGameSnapshot) {
        let Some(state) = self.game_states.get_mut(&snapshot.game.game_id) else {
            return;
        };
        state.phase = snapshot.phase;
        state.period = snapshot.period.clone();
        state.clock = snapshot.clock.clone();
        state.home_score = snapshot.home_score;
        state.away_score = snapshot.away_score;
        state.status_observed = true;
        if let Some(players) = &snapshot.players {
            state.players.clear();
            state.unmatched_players = UnmatchedPlayers::default();
            for player in players {
                match self.identity.resolve_player(player) {
                    IdentityMatch::Matched(gsis_id) => {
                        let stats = adapt_player(
                            snapshot,
                            player,
                            gsis_id.clone(),
                            self.identity.scheduled_team(&gsis_id),
                        );
                        state.players.insert(gsis_id, stats);
                    }
                    other => state.unmatched_players.record(player, &other),
                }
            }
            state.ruled_out = snapshot.ruled_out.clone();
            state.player_observed_at = Some(snapshot.observed_at);
            state.player_stale = false;
        }
        for defense in snapshot.defenses.iter().flatten() {
            state.defenses.insert(defense.team, defense.clone());
            state
                .defense_observed_at
                .insert(defense.team, snapshot.observed_at);
            state.defense_stale.insert(defense.team, false);
        }
    }
}

fn opposing_team<'a>(game: &'a LiveGame, team: &TeamAbbr) -> &'a TeamAbbr {
    if *team == game.home_team {
        &game.away_team
    } else {
        &game.home_team
    }
}

pub(super) fn adapt_player(
    snapshot: &LiveGameSnapshot,
    row: &LivePlayerStats,
    gsis_id: NflPlayerId,
    known_team: Option<&TeamAbbr>,
) -> PlayerWeekStats {
    let team = known_team
        .or(row.team.as_ref())
        .unwrap_or(&snapshot.game.home_team);
    PlayerWeekStats {
        season_week: snapshot.game.season_week,
        gsis_id: gsis_id.0,
        team: *team,
        opponent: Some(*opposing_team(&snapshot.game, team)),
        completions: row.completions,
        attempts: row.attempts,
        passing_yards: row.passing_yards,
        passing_tds: row.passing_tds,
        passing_interceptions: row.passing_interceptions,
        rushing_attempts: row.rushing_attempts,
        rushing_yards: row.rushing_yards,
        rushing_tds: row.rushing_tds,
        targets: row.targets,
        receptions: row.receptions,
        receiving_yards: row.receiving_yards,
        receiving_tds: row.receiving_tds,
        fumbles_lost: row.fumbles_lost,
        two_point_conversions: row.two_point_conversions,
        special_teams_tds: row.special_teams_tds,
        fumble_recovery_tds: row.fumble_recovery_tds,
    }
}

pub(crate) fn live_game(game: &Game) -> LiveGame {
    LiveGame {
        game_id: game.game_id.clone(),
        season_week: game.season_week,
        kickoff: game.kickoff,
        home_team: game.home_team,
        away_team: game.away_team,
    }
}
