//! Dev-only live provider: ramps each slate game's nflverse final line from
//! zero to the real box score, so a dev-data projection shows live scoring
//! through the real coordinator and reducer without a Tank01 API key, network,
//! or database writes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use time::{Date, OffsetDateTime};
use tokio::sync::Mutex;

use super::{Clock, live_game};
use crate::scoring;
use crate::{
    EspnPlayerId, Game, LiveGame, LiveGamePhase, LiveGameSnapshot, LivePlayerStats,
    LiveScoreProvider, LiveScoreboard, LiveScoreboardGame, LiveTeamStats, NflData, NflDataError,
    ProviderOutcome, ProviderResponse,
};

const DEV_TICKS: u64 = 40;
/// The net drop, in yards, the corrected field takes at its correction tick.
/// Sized above one tick of ramp gain so the dip survives into the displayed
/// points score; the field recovers to its true final line by tick 40.
const CORRECTION_PASSING_YARDS: i32 = -40;
const CORRECTION_RUSHING_YARDS: i32 = -20;
const PASSING_CORRECTION_TICK: u64 = 20;
const RUSHING_CORRECTION_TICK: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RampField {
    PassingYards,
    RushingYards,
}

#[derive(Debug, Clone)]
struct RampPlayer {
    identity: LivePlayerStats,
    finals: LivePlayerStats,
    final_points: f64,
}

impl RampPlayer {
    fn new(finals: LivePlayerStats) -> Self {
        Self {
            identity: identity_of(&finals),
            final_points: tank01_points(&finals),
            finals,
        }
    }
}

#[derive(Debug, Clone)]
struct Ramp {
    game: LiveGame,
    players: Vec<RampPlayer>,
    defenses: Vec<LiveTeamStats>,
    home_score: i32,
    away_score: i32,
    corrections: Vec<(usize, RampField, i32, u64)>,
}

impl Ramp {
    fn new(
        game: LiveGame,
        players: Vec<RampPlayer>,
        defenses: Vec<LiveTeamStats>,
        home_score: i32,
        away_score: i32,
    ) -> Self {
        let mut corrections = Vec::new();
        let passing = players
            .iter()
            .enumerate()
            .max_by_key(|(index, player)| (player.finals.passing_yards, std::cmp::Reverse(*index)));
        if let Some((index, player)) = passing
            && player.finals.passing_yards > 0
        {
            corrections.push((
                index,
                RampField::PassingYards,
                CORRECTION_PASSING_YARDS,
                PASSING_CORRECTION_TICK,
            ));
        }
        let rushing = players
            .iter()
            .enumerate()
            .max_by_key(|(index, player)| (player.finals.rushing_yards, std::cmp::Reverse(*index)));
        if let Some((index, player)) = rushing
            && player.finals.rushing_yards > 0
        {
            corrections.push((
                index,
                RampField::RushingYards,
                CORRECTION_RUSHING_YARDS,
                RUSHING_CORRECTION_TICK,
            ));
        }
        Self {
            game,
            players,
            defenses,
            home_score,
            away_score,
            corrections,
        }
    }

    fn snapshot_at(&self, tick: u64, observed_at: OffsetDateTime) -> LiveGameSnapshot {
        let tick = tick.min(DEV_TICKS);
        let players = self
            .players
            .iter()
            .enumerate()
            .map(|(index, player)| scaled_player(player, &self.corrections, index, tick))
            .collect::<Vec<_>>();
        let defenses = self
            .defenses
            .iter()
            .map(|defense| scaled_defense(defense, tick))
            .collect::<Vec<_>>();
        let (phase, period, clock) = game_state(tick);
        LiveGameSnapshot {
            game: self.game.clone(),
            observed_at,
            phase,
            period,
            clock,
            home_score: Some(self.home_score),
            away_score: Some(self.away_score),
            players: Some(players),
            defenses: Some(defenses),
        }
    }
}

fn scaled_u32(final_value: u32, tick: u64) -> u32 {
    (u64::from(final_value) * tick / DEV_TICKS) as u32
}

fn scaled_i32(final_value: i32, tick: u64) -> i32 {
    (i64::from(final_value) * tick as i64 / DEV_TICKS as i64) as i32
}

fn game_state(tick: u64) -> (LiveGamePhase, Option<String>, Option<String>) {
    if tick >= DEV_TICKS {
        return (
            LiveGamePhase::Final,
            Some("4".to_string()),
            Some("00:00".to_string()),
        );
    }
    let elapsed = tick * 3600 / DEV_TICKS;
    let period = (elapsed / 900).min(3) + 1;
    let remaining = 900 - (elapsed % 900);
    (
        LiveGamePhase::InProgress,
        Some(period.to_string()),
        Some(format!("{:02}:{:02}", remaining / 60, remaining % 60)),
    )
}

fn corrected_value(final_value: i32, tick: u64, from_tick: u64, correction: i32) -> i32 {
    let scaled = |t: u64| scaled_i32(final_value, t);
    if tick < from_tick {
        return scaled(tick);
    }
    let dipped = scaled(from_tick.saturating_sub(1)) + correction;
    let target = final_value;
    if tick >= DEV_TICKS {
        return target;
    }
    let span = (DEV_TICKS - from_tick) as i64;
    let steps = (tick - from_tick) as i64;
    (i64::from(dipped) + (i64::from(target) - i64::from(dipped)) * steps / span) as i32
}

fn scaled_player(
    player: &RampPlayer,
    corrections: &[(usize, RampField, i32, u64)],
    index: usize,
    tick: u64,
) -> LivePlayerStats {
    let RampPlayer {
        identity, finals, ..
    } = player;
    let field_value = |field: RampField, final_value: i32| -> i32 {
        match corrections
            .iter()
            .find(|(candidate, candidate_field, _, _)| {
                *candidate == index && *candidate_field == field
            }) {
            Some((_, _, correction, from_tick)) => {
                corrected_value(final_value, tick, *from_tick, *correction)
            }
            None => scaled_i32(final_value, tick),
        }
    };
    let scaled = LivePlayerStats {
        espn_id: identity.espn_id.clone(),
        name: identity.name.clone(),
        team: identity.team,
        position: identity.position.clone(),
        opponent: identity.opponent,
        completions: scaled_u32(finals.completions, tick),
        attempts: scaled_u32(finals.attempts, tick),
        passing_tds: scaled_u32(finals.passing_tds, tick),
        passing_interceptions: scaled_u32(finals.passing_interceptions, tick),
        rushing_attempts: scaled_u32(finals.rushing_attempts, tick),
        rushing_tds: scaled_u32(finals.rushing_tds, tick),
        targets: scaled_u32(finals.targets, tick),
        receptions: scaled_u32(finals.receptions, tick),
        receiving_tds: scaled_u32(finals.receiving_tds, tick),
        fumbles_lost: scaled_u32(finals.fumbles_lost, tick),
        two_point_conversions: scaled_u32(finals.two_point_conversions, tick),
        special_teams_tds: scaled_u32(finals.special_teams_tds, tick),
        fumble_recovery_tds: scaled_u32(finals.fumble_recovery_tds, tick),
        passing_yards: field_value(RampField::PassingYards, finals.passing_yards).max(0),
        rushing_yards: field_value(RampField::RushingYards, finals.rushing_yards).max(0),
        receiving_yards: scaled_i32(finals.receiving_yards, tick),
        fantasy_points: None,
        fantasy_points_projection: None,
    };
    let points = tank01_points(&scaled);
    // Tank01-style rest of game: the final line's share of the remaining
    // ticks, so a projection wobbles as stats land and ends at the actual.
    let rest = player.final_points * (DEV_TICKS - tick) as f64 / DEV_TICKS as f64;
    LivePlayerStats {
        fantasy_points: Some(points),
        fantasy_points_projection: Some(points + rest),
        ..scaled
    }
}

/// Points without yardage bonuses, as Tank01 scores a line.
fn tank01_points(stats: &LivePlayerStats) -> f64 {
    scoring::score_projected_player(&stats.into())
}

fn scaled_defense(defense: &LiveTeamStats, tick: u64) -> LiveTeamStats {
    LiveTeamStats {
        team: defense.team,
        opponent: defense.opponent,
        sacks: scaled_u32(defense.sacks, tick),
        interceptions: scaled_u32(defense.interceptions, tick),
        fumble_recoveries: scaled_u32(defense.fumble_recoveries, tick),
        safeties: scaled_u32(defense.safeties, tick),
        touchdowns: scaled_u32(defense.touchdowns, tick),
        blocked_kicks: scaled_u32(defense.blocked_kicks, tick),
        conversion_returns: scaled_u32(defense.conversion_returns, tick),
        points_allowed: defense
            .points_allowed
            .map(|points| scaled_i32(points, tick)),
        dst_present: true,
        team_stats_present: true,
    }
}

fn identity_of(finals: &LivePlayerStats) -> LivePlayerStats {
    LivePlayerStats {
        espn_id: finals.espn_id.clone(),
        name: finals.name.clone(),
        team: finals.team,
        position: finals.position.clone(),
        opponent: finals.opponent,
        completions: 0,
        attempts: 0,
        passing_tds: 0,
        passing_interceptions: 0,
        rushing_attempts: 0,
        rushing_tds: 0,
        targets: 0,
        receptions: 0,
        receiving_tds: 0,
        fumbles_lost: 0,
        two_point_conversions: 0,
        special_teams_tds: 0,
        fumble_recovery_tds: 0,
        passing_yards: 0,
        rushing_yards: 0,
        receiving_yards: 0,
        fantasy_points: None,
        fantasy_points_projection: None,
    }
}

/// Real-game wall span the feed treats as "in progress at now".
const GAME_LENGTH: ::time::Duration = ::time::Duration::hours(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    NotStarted,
    InFlight,
    EndedBeforeNow,
}

fn lane(game: &Game, now: OffsetDateTime) -> Lane {
    let Some(kickoff) = game.kickoff_eastern() else {
        return Lane::InFlight;
    };
    if now - kickoff >= GAME_LENGTH {
        Lane::EndedBeforeNow
    } else if kickoff > now {
        Lane::NotStarted
    } else {
        Lane::InFlight
    }
}

/// Fixed when polling starts, so every game ramps from the same moment.
struct Start {
    now: OffsetDateTime,
    at: Instant,
}

#[derive(Clone)]
pub(super) struct DevFeed {
    nfl: Weak<NflData>,
    clock: Clock,
    tick: Duration,
    start: Arc<std::sync::OnceLock<Start>>,
    ramps: Arc<Mutex<HashMap<String, Option<Arc<Ramp>>>>>,
}

impl DevFeed {
    pub(super) fn new(nfl: Weak<NflData>, clock: Clock, tick: Duration) -> Self {
        Self {
            nfl,
            clock,
            tick,
            start: Arc::default(),
            ramps: Arc::default(),
        }
    }

    fn start(&self) -> &Start {
        self.start.get_or_init(|| Start {
            now: self.clock.now(),
            at: Instant::now(),
        })
    }

    /// The ramp step a game shows now, `None` before its kickoff.
    fn tick_for(&self, game: &Game) -> Option<u64> {
        let start = self.start();
        match lane(game, start.now) {
            Lane::NotStarted => None,
            Lane::EndedBeforeNow => Some(DEV_TICKS),
            Lane::InFlight => {
                let elapsed = start.at.elapsed().as_millis() / self.tick.as_millis().max(1);
                Some((elapsed as u64).min(DEV_TICKS))
            }
        }
    }

    async fn ramp(&self, game: &Game) -> Option<Arc<Ramp>> {
        let mut ramps = self.ramps.lock().await;
        if let Some(ramp) = ramps.get(&game.game_id) {
            return ramp.clone();
        }
        let nfl = self.nfl.upgrade()?;
        let ramp = match plan_ramp(&nfl, game).await {
            Ok(ramp) => ramp.map(Arc::new),
            Err(error) => {
                tracing::warn!(error = %error, game = %game.game_id, "live dev feed: ramp failed");
                return None;
            }
        };
        ramps.insert(game.game_id.clone(), ramp.clone());
        ramp
    }

    fn games_on(&self, date: Date) -> Vec<Game> {
        let Some(nfl) = self.nfl.upgrade() else {
            return Vec::new();
        };
        let snapshot = nfl.snapshot();
        let Some(slate) = snapshot.live_slate() else {
            return Vec::new();
        };
        snapshot
            .games_for_slate(&slate.id)
            .iter()
            .filter(|game| {
                game.kickoff_eastern()
                    .is_some_and(|kickoff| kickoff.date() == date)
            })
            .cloned()
            .collect()
    }

    fn response<T>(&self, outcome: ProviderOutcome<T>) -> ProviderResponse<T> {
        let now = self.clock.now();
        ProviderResponse {
            requested_at: now,
            received_at: now,
            elapsed_ms: 0,
            http_status: Some(200),
            headers: BTreeMap::new(),
            raw_body: None,
            outcome,
        }
    }
}

impl LiveScoreProvider for DevFeed {
    async fn scoreboard(&self, date: Date) -> ProviderResponse<LiveScoreboard> {
        let mut games = Vec::new();
        for game in self.games_on(date) {
            let (Some(live), Some(ramp)) = (live_game(&game), self.ramp(&game).await) else {
                continue;
            };
            let (phase, period, clock, home_score, away_score) = match self.tick_for(&game) {
                None => (LiveGamePhase::Scheduled, None, None, None, None),
                Some(tick) => {
                    let snapshot = ramp.snapshot_at(tick, self.clock.now());
                    (
                        snapshot.phase,
                        snapshot.period,
                        snapshot.clock,
                        snapshot.home_score,
                        snapshot.away_score,
                    )
                }
            };
            games.push(LiveScoreboardGame {
                tank01_game_id: live.tank01_game_id,
                phase,
                period,
                clock,
                home_team: game.home_team,
                away_team: game.away_team,
                home_score,
                away_score,
            });
        }
        self.response(ProviderOutcome::Value(LiveScoreboard { games }))
    }

    async fn box_score(
        &self,
        game: &LiveGame,
        _play_by_play: bool,
    ) -> ProviderResponse<LiveGameSnapshot> {
        let games = game
            .kickoff
            .map(|kickoff| self.games_on(crate::to_eastern(kickoff).date()))
            .unwrap_or_default();
        let Some(slate_game) = games
            .iter()
            .find(|candidate| candidate.game_id == game.game_id)
        else {
            return self.response(ProviderOutcome::Pregame {
                message: "not on the live slate".into(),
            });
        };
        let (Some(ramp), Some(tick)) = (self.ramp(slate_game).await, self.tick_for(slate_game))
        else {
            return self.response(ProviderOutcome::Pregame {
                message: "no dev ramp".into(),
            });
        };
        let mut snapshot = ramp.snapshot_at(tick, self.clock.now());
        snapshot.game = game.clone();
        self.response(ProviderOutcome::Value(snapshot))
    }
}

async fn plan_ramp(nfl: &NflData, game: &Game) -> Result<Option<Ramp>, NflDataError> {
    let Some(live) = live_game(game) else {
        tracing::warn!(game = %game.game_id, "live dev feed: game has no Tank01 game id");
        return Ok(None);
    };
    let season_week = game.season_week;
    let home = game.home_team;
    let away = game.away_team;

    let mut rosters = HashMap::new();
    for team in [&home, &away] {
        for entry in nfl.weekly_roster(season_week, team).await? {
            if let Some(gsis_id) = entry.gsis_id.as_deref().filter(|id| !id.is_empty()) {
                rosters.insert(gsis_id.to_owned(), entry);
            }
        }
    }

    let mut players = Vec::new();
    for row in nfl.player_week_stats(season_week).await? {
        let matches_home = row.team == home && row.opponent.as_ref() == Some(&away);
        let matches_away = row.team == away && row.opponent.as_ref() == Some(&home);
        if !matches_home && !matches_away {
            continue;
        }
        let roster = rosters.get(&row.gsis_id);
        let finals = LivePlayerStats {
            espn_id: roster
                .and_then(|entry| entry.espn_id.clone())
                .map(EspnPlayerId),
            name: roster.map(|entry| entry.full_name.clone()),
            team: Some(row.team),
            position: roster.and_then(|entry| entry.position.clone()),
            opponent: row.opponent,
            completions: row.completions,
            attempts: row.attempts,
            passing_tds: row.passing_tds,
            passing_interceptions: row.passing_interceptions,
            rushing_attempts: row.rushing_attempts,
            rushing_tds: row.rushing_tds,
            targets: row.targets,
            receptions: row.receptions,
            receiving_tds: row.receiving_tds,
            fumbles_lost: row.fumbles_lost,
            two_point_conversions: row.two_point_conversions,
            special_teams_tds: row.special_teams_tds,
            fumble_recovery_tds: row.fumble_recovery_tds,
            passing_yards: row.passing_yards,
            rushing_yards: row.rushing_yards,
            receiving_yards: row.receiving_yards,
            fantasy_points: None,
            fantasy_points_projection: None,
        };
        players.push(RampPlayer::new(finals));
    }

    let mut defenses = Vec::new();
    for row in nfl.team_week_stats(season_week).await? {
        if row.game_id != game.game_id {
            continue;
        }
        defenses.push(LiveTeamStats {
            team: row.team,
            opponent: row.opponent,
            sacks: row.sacks,
            interceptions: row.interceptions,
            fumble_recoveries: row.fumble_recoveries,
            safeties: row.safeties,
            touchdowns: row.touchdowns,
            blocked_kicks: row.blocked_kicks,
            conversion_returns: row.conversion_returns,
            points_allowed: Some(row.points_allowed),
            dst_present: true,
            team_stats_present: true,
        });
    }

    if players.is_empty() || defenses.is_empty() {
        tracing::warn!(
            game = %game.game_id,
            "live dev feed: no nflverse stats for game"
        );
        return Ok(None);
    }

    let home_score = defenses
        .iter()
        .find(|defense| defense.team == away)
        .and_then(|defense| defense.points_allowed)
        .unwrap_or_default();
    let away_score = defenses
        .iter()
        .find(|defense| defense.team == home)
        .and_then(|defense| defense.points_allowed)
        .unwrap_or_default();

    Ok(Some(Ramp::new(
        live, players, defenses, home_score, away_score,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TeamAbbr;
    use crate::test::factories;

    fn finals(
        team: &str,
        opponent: &str,
        passing_yards: i32,
        rushing_yards: i32,
    ) -> LivePlayerStats {
        LivePlayerStats {
            espn_id: Some(EspnPlayerId(format!("espn-{team}"))),
            name: Some(format!("Player {team}")),
            team: Some(team.parse().unwrap()),
            position: Some("QB".into()),
            opponent: Some(opponent.parse().unwrap()),
            completions: 20,
            attempts: 30,
            passing_tds: 2,
            passing_interceptions: 1,
            rushing_attempts: 5,
            rushing_tds: 1,
            targets: 0,
            receptions: 0,
            receiving_tds: 0,
            fumbles_lost: 1,
            two_point_conversions: 0,
            special_teams_tds: 0,
            fumble_recovery_tds: 0,
            passing_yards,
            rushing_yards,
            receiving_yards: 0,
            fantasy_points: None,
            fantasy_points_projection: None,
        }
    }

    fn ramp() -> Ramp {
        let game = factories::game_at("2025_01_BUF_KC", 1, OffsetDateTime::UNIX_EPOCH);
        let game = live_game(&game).expect("Tank01 game id");
        let home = finals("KC", "BUF", 300, 40);
        let away = finals("BUF", "KC", 250, 60);
        let players = vec![RampPlayer::new(home), RampPlayer::new(away)];
        let defenses = vec![
            LiveTeamStats {
                team: TeamAbbr::KC,
                opponent: TeamAbbr::BUF,
                sacks: 2,
                interceptions: 1,
                fumble_recoveries: 0,
                safeties: 0,
                touchdowns: 0,
                blocked_kicks: 0,
                conversion_returns: 0,
                points_allowed: Some(17),
                dst_present: true,
                team_stats_present: true,
            },
            LiveTeamStats {
                team: TeamAbbr::BUF,
                opponent: TeamAbbr::KC,
                sacks: 1,
                interceptions: 0,
                fumble_recoveries: 1,
                safeties: 0,
                touchdowns: 0,
                blocked_kicks: 0,
                conversion_returns: 0,
                points_allowed: Some(24),
                dst_present: true,
                team_stats_present: true,
            },
        ];
        Ramp::new(game, players, defenses, 17, 24)
    }

    fn passing(snapshot: &LiveGameSnapshot, index: usize) -> i32 {
        snapshot.players.as_ref().expect("players")[index].passing_yards
    }

    fn rushing(snapshot: &LiveGameSnapshot, index: usize) -> i32 {
        snapshot.players.as_ref().expect("players")[index].rushing_yards
    }

    fn all_stat_fields_zero(player: &LivePlayerStats) -> bool {
        player.completions == 0
            && player.attempts == 0
            && player.passing_tds == 0
            && player.passing_interceptions == 0
            && player.rushing_attempts == 0
            && player.rushing_tds == 0
            && player.targets == 0
            && player.receptions == 0
            && player.receiving_tds == 0
            && player.fumbles_lost == 0
            && player.two_point_conversions == 0
            && player.special_teams_tds == 0
            && player.fumble_recovery_tds == 0
            && player.passing_yards == 0
            && player.rushing_yards == 0
            && player.receiving_yards == 0
    }

    #[test]
    fn ramp_starts_at_kickoff_and_ends_at_finals() {
        let ramp = ramp();
        let start = ramp.snapshot_at(0, OffsetDateTime::UNIX_EPOCH);
        assert_eq!(start.phase, LiveGamePhase::InProgress);
        assert_eq!(start.period.as_deref(), Some("1"));
        assert_eq!(start.clock.as_deref(), Some("15:00"));
        for player in start.players.as_ref().expect("players") {
            assert!(
                all_stat_fields_zero(player),
                "tick 0 is scoreless: {player:?}"
            );
            assert!(player.espn_id.is_some());
            assert!(player.name.is_some());
            assert!(player.team.is_some());
            assert!(player.position.is_some());
            assert!(player.opponent.is_some());
        }
        for defense in start.defenses.as_ref().expect("defenses") {
            assert_eq!(defense.points_allowed, Some(0));
            assert!(defense.dst_present && defense.team_stats_present);
        }

        let end = ramp.snapshot_at(DEV_TICKS, OffsetDateTime::UNIX_EPOCH);
        assert_eq!(end.phase, LiveGamePhase::Final);
        assert_eq!(end.period.as_deref(), Some("4"));
        assert_eq!(end.clock.as_deref(), Some("00:00"));
        assert_eq!(passing(&end, 0), 300);
        assert_eq!(passing(&end, 1), 250);
        assert_eq!(rushing(&end, 0), 40);
        assert_eq!(rushing(&end, 1), 60);
        let last = &end.players.as_ref().expect("players")[0];
        assert_eq!(last.completions, 20);
        assert_eq!(last.attempts, 30);
        assert_eq!(last.passing_tds, 2);
        assert_eq!(last.passing_interceptions, 1);
        assert_eq!(last.rushing_attempts, 5);
        assert_eq!(last.rushing_tds, 1);
        assert_eq!(last.fumbles_lost, 1);
        assert_eq!(
            last.espn_id.as_ref().map(|id| id.0.as_str()),
            Some("espn-KC")
        );

        let projections = |snapshot: &LiveGameSnapshot| -> Vec<_> {
            snapshot
                .players
                .iter()
                .flatten()
                .map(|player| (player.fantasy_points, player.fantasy_points_projection))
                .collect()
        };
        for ((start_points, start_projected), (end_points, end_projected)) in
            projections(&start).into_iter().zip(projections(&end))
        {
            assert_eq!(start_points, Some(0.0));
            assert_eq!(
                start_projected, end_points,
                "kickoff projects the final line"
            );
            assert_eq!(
                end_projected, end_points,
                "a final line projects its points"
            );
        }
    }

    #[test]
    fn ramp_dips_only_at_correction_ticks() {
        let ramp = ramp();
        let mut previous = ramp.snapshot_at(0, OffsetDateTime::UNIX_EPOCH);
        for tick in 1..=DEV_TICKS {
            let current = ramp.snapshot_at(tick, OffsetDateTime::UNIX_EPOCH);
            for (index, field) in [(0, RampField::PassingYards), (1, RampField::RushingYards)] {
                let before = match field {
                    RampField::PassingYards => passing(&previous, index),
                    RampField::RushingYards => rushing(&previous, index),
                };
                let after = match field {
                    RampField::PassingYards => passing(&current, index),
                    RampField::RushingYards => rushing(&current, index),
                };
                let correction = match field {
                    RampField::PassingYards => CORRECTION_PASSING_YARDS,
                    RampField::RushingYards => CORRECTION_RUSHING_YARDS,
                };
                let expected_correction_tick = match field {
                    RampField::PassingYards => PASSING_CORRECTION_TICK,
                    RampField::RushingYards => RUSHING_CORRECTION_TICK,
                };
                if tick == expected_correction_tick {
                    assert_eq!(
                        after - before,
                        correction,
                        "tick {tick} drops {field:?} by the scripted correction"
                    );
                } else {
                    assert!(
                        after >= before,
                        "tick {tick} keeps {field:?} non-decreasing (was {before}, now {after})"
                    );
                }
            }
            previous = current;
        }
    }

    #[test]
    fn ramp_stays_within_four_quarters() {
        let ramp = ramp();
        for tick in 0..=DEV_TICKS {
            let snapshot = ramp.snapshot_at(tick, OffsetDateTime::UNIX_EPOCH);
            let period = snapshot.period.clone().expect("period");
            let clock = snapshot.clock.clone().expect("clock");
            assert!(period.as_str() <= "4", "tick {tick} period {period}");
            assert!(clock.as_str() <= "15:00", "tick {tick} clock {clock}");
        }
    }

    #[test]
    fn lane_classifies_against_the_pinned_now() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let at = |offset: ::time::Duration| factories::game_at("2025_01_BUF_KC", 1, now + offset);
        assert_eq!(
            lane(&at(::time::Duration::ZERO), now),
            Lane::InFlight,
            "kickoff == now counts as in flight, matching Slate::locked"
        );
        assert_eq!(lane(&at(-::time::Duration::hours(1)), now), Lane::InFlight);
        assert_eq!(
            lane(&at(-(GAME_LENGTH - ::time::Duration::seconds(1))), now),
            Lane::InFlight,
            "games 3h59m past kickoff still ramp"
        );
        assert_eq!(
            lane(&at(-GAME_LENGTH), now),
            Lane::EndedBeforeNow,
            "a game spanning the full wall length is final at now"
        );
        assert_eq!(
            lane(&at(::time::Duration::seconds(1)), now),
            Lane::NotStarted
        );
    }
}
