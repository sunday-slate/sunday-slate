//! How a lineup's rows, stat lines and scores look on the lineup, draft,
//! contest and player pages.

use crate::assets;
use crate::injuries::{self, InjuryChip};
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use time::macros::datetime;

use nfl_data::salaried_players::SalariedPlayer;
use nfl_data::slates::SlateId;
use nfl_data::{PickScore, PlayerIdentity, ScoreSource, SlateScores};
use nfl_model::{
    Game, InjuryDesignation, LiveGamePhase, NflPlayerId, PlayerOrDefenseId,
    PlayerWeekStats as NflPlayerWeekStats,
};

use crate::avatars::Avatars;
use crate::entries::ownership::{Ownership, share_str};
use crate::entries::{Lineup, RosterSlot};
use crate::fantasy_teams;
use crate::format::{
    displayed_projection, format_points, format_projection, format_thousands, short_kickoff,
};
use crate::live::{self, Coverage, LineupScore, PregameProjection};
use crate::media::Media;
use crate::scoring;
use nfl_data::scoring::{Score, ScoreLine};

pub struct EntryPage {
    pub team_name: String,
    pub owner_name: String,
    pub logo_url: Option<String>,
    pub contest_id: SlateId,
    pub contest_name: String,
    pub rank: Option<u32>,
    pub score: ScoreMeta,
    pub picks: Option<Picks>,
}

impl EntryPage {
    /// Up to two initials from the fantasy team name, for the logo fallback.
    pub fn monogram(&self) -> String {
        fantasy_teams::monogram(&self.team_name)
    }

    /// The entry's total, or `None` while the picks stay hidden.
    pub fn total_str(&self) -> Option<String> {
        self.picks.as_ref().and_then(|p| p.total_str())
    }

    /// The rank as `"3"`, or `None` before results.
    pub fn rank_str(&self) -> Option<String> {
        self.rank.map(|r| r.to_string())
    }
}

pub struct ScoreMeta {
    pub coverage: Coverage,
    pub events_url: Option<String>,
    pub active: bool,
    pub delayed: bool,
    pub official: bool,
    /// The lineup's live projection and minutes left, while scores are live.
    pub live: Option<LineupScore>,
    /// The lineup's pregame projection, once scores are official.
    pub pregame_projection: Option<PregameProjection>,
}

impl ScoreMeta {
    /// The page's scoring state; `lineup` is the entry's own score, and its
    /// live projection is toned against a complete `pregame_projection`.
    pub(super) fn new(
        scores: SlateScores,
        mut lineup: LineupScore,
        pregame_projection: Option<PregameProjection>,
        events_url: Option<String>,
    ) -> Self {
        let official = scores.status == nfl_data::ScoreStatus::Official;
        lineup.original_projected = pregame_projection.and_then(PregameProjection::complete);
        Self {
            coverage: lineup.coverage,
            events_url,
            active: scores.active,
            delayed: scores.delayed,
            official,
            live: (scores.status == nfl_data::ScoreStatus::Live).then_some(lineup),
            pregame_projection: pregame_projection.filter(|_| official),
        }
    }
}

/// The nine scored lineup rows and their total.
pub struct Picks {
    pub rows: Vec<SlotRow>,
    total: Option<f64>,
}

impl Picks {
    /// The entry's total as `"20.00"`.
    pub fn total_str(&self) -> Option<String> {
        self.total.map(format_points)
    }

    pub(super) fn pregame_projection(&self) -> Option<PregameProjection> {
        PregameProjection::sum(self.rows.iter().map(|row| row.pregame_projection))
    }
}

/// The game-score line for a row: both teams with their (optional) scores and
/// which side is the pick's team, for bolding.
pub struct GameLine {
    pub away: String,
    pub away_score: Option<i32>,
    pub home: String,
    pub home_score: Option<i32>,
    pub home_is_pick: bool,
}

impl GameLine {
    /// `"BUF 13"`, or `"BUF"` before the game has a score.
    pub fn away_str(&self) -> String {
        side_str(&self.away, self.away_score)
    }
    pub fn home_str(&self) -> String {
        side_str(&self.home, self.home_score)
    }
}

fn side_str(team: &str, score: Option<i32>) -> String {
    match score {
        Some(s) => format!("{team} {s}"),
        None => team.to_string(),
    }
}

/// The slate game the given team plays in, as a display line. `None` when no
/// slate game features the team — the row falls back to its matchup text.
pub fn game_line(slate: &[Game], team: &str) -> Option<GameLine> {
    slate
        .iter()
        .find(|g| g.home_team.as_str() == team || g.away_team.as_str() == team)
        .map(|g| GameLine {
            away: g.away_team.as_str().to_owned(),
            away_score: g.away_score,
            home: g.home_team.as_str().to_owned(),
            home_score: g.home_score,
            home_is_pick: g.home_team.as_str() == team,
        })
}

/// How a row shows its subject: a player photo, a DST team logo, or the
/// silhouette placeholder when a player has no photo.
enum Avatar {
    Headshot(String),
    TeamLogo(String),
    Silhouette,
}

impl Avatar {
    fn new(is_defense: bool, media: Option<&Media>) -> Self {
        if is_defense {
            Avatar::TeamLogo(media.map_or_else(|| SILHOUETTE.to_string(), |media| media.url()))
        } else {
            match media {
                Some(media) => Avatar::Headshot(media.url()),
                None => Avatar::Silhouette,
            }
        }
    }

    fn url(&self) -> String {
        match self {
            Avatar::Headshot(url) | Avatar::TeamLogo(url) => assets::versioned(url),
            Avatar::Silhouette => assets::versioned(SILHOUETTE),
        }
    }
}

pub(crate) const SILHOUETTE: &str = "/static/img/headshot-placeholder.svg";

/// The salary cap for a nine-slot FanDuel-style lineup.
pub const SALARY_CAP: i64 = 60_000;

/// The placeholder image for a row with no avatar.
pub(crate) fn silhouette_url() -> String {
    assets::versioned(SILHOUETTE)
}

pub struct PickInfo {
    salaried: SalariedPlayer,
    avatar: Avatar,
}

impl PickInfo {
    pub(crate) fn new(salaried: SalariedPlayer, media: Option<&Media>) -> Self {
        let avatar = Avatar::new(salaried.position.is_defense(), media);
        Self { salaried, avatar }
    }

    pub fn injury(&self) -> Option<InjuryChip> {
        self.salaried.injury.map(injuries::chip)
    }

    pub fn name(&self) -> &str {
        &self.salaried.name
    }

    /// The pick's price for the slate.
    pub fn salary(&self) -> i64 {
        i64::from(self.salaried.salary)
    }

    pub(crate) fn game_id(&self) -> &str {
        &self.salaried.game.game_id
    }

    /// The pick's game with scores stripped: nothing has been played from the
    /// editor's or preview's point of view.
    pub fn game(&self) -> GameLine {
        let game = &self.salaried.game;
        GameLine {
            away: game.away_team.as_str().to_owned(),
            away_score: None,
            home: game.home_team.as_str().to_owned(),
            home_score: None,
            home_is_pick: game.home_team == self.salaried.team,
        }
    }

    /// `"Sun 11/23 1:00pm"` Eastern, `None` while the game has no kickoff time.
    pub fn kickoff(&self) -> Option<String> {
        self.salaried.game.kickoff_eastern().map(short_kickoff)
    }

    /// The compact row name; DST names return unchanged.
    pub fn abbreviated_name(&self) -> String {
        if self.is_dst() {
            self.name().to_owned()
        } else {
            abbreviated_name(self.name())
        }
    }

    /// Whether the name exceeds the content heuristic for a row.
    pub fn is_long_name(&self) -> bool {
        is_long_name(self.name())
    }

    /// The row's image source.
    pub fn avatar_url(&self) -> String {
        self.avatar.url()
    }

    /// A team logo sits contained and padded; a photo fills the cell.
    pub fn avatar_is_logo(&self) -> bool {
        matches!(self.avatar, Avatar::TeamLogo(_))
    }

    /// Whether this pick represents a DST.
    pub fn is_dst(&self) -> bool {
        self.avatar_is_logo()
    }

    /// `"$5,700"` for the pick's slate price.
    pub fn salary_str(&self) -> String {
        format!("${}", format_thousands(self.salary()))
    }

    /// The picker's position caption: `"QB"`, `"DST"`, ...
    pub fn badge(&self) -> String {
        String::from(self.salaried.position)
    }

    /// What the picker submits for this pick.
    pub fn value(&self) -> PlayerOrDefenseId {
        self.salaried.pick_id()
    }

    /// The player page for this pick on `contest`, closing back to `back`;
    /// `None` for a DST, which has no page.
    pub fn detail_href(&self, contest: i64, back: &str) -> Option<String> {
        self.salaried
            .id
            .as_ref()
            .map(|id| crate::players::href(SlateId(contest), id, back))
    }

    /// The pregame projection as `"18.4"`, or `"—"` without one: never 0.
    pub fn projected_str(&self) -> String {
        self.salaried
            .projected_points
            .map_or_else(|| "—".into(), format_projection)
    }

    /// The projection at the precision `projected_str` shows, so totals add up
    /// to the rows.
    pub fn displayed_projection(&self) -> Option<f64> {
        self.salaried.projected_points.map(displayed_projection)
    }

    /// `"18.4"` for the info column.
    pub fn fppg_str(&self) -> String {
        format!("{:.1}", self.salaried.fppg)
    }

    /// `"10"` for the info column.
    pub fn played_str(&self) -> String {
        self.salaried.games_played.to_string()
    }
}

/// The transient direction of a changed displayed score.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScoreDirection {
    Increase,
    Decrease,
}

/// One lineup row: a slot label, who filled it, and how they scored.
pub struct SlotRow {
    pub slot: &'static str,
    dom_id: &'static str,
    /// `None` for a DST.
    player: Option<NflPlayerId>,
    pub name: String,
    avatar: Avatar,
    team: Option<String>,
    kickoff: Option<String>,
    opponent: Option<String>,
    game: Option<GameLine>,
    /// The collapsed row's headline box score — position-specific for a
    /// player (passing / rushing / receiving), the defensive line for a DST.
    top_stats: String,
    score: Score,
    points: Option<f64>,
    live_projection: Option<f64>,
    pregame_projection: Option<f64>,
    official: bool,
    score_direction: Option<ScoreDirection>,
    score_delta: Option<f64>,
    pub coverage: Coverage,
    pub phase: Option<LiveGamePhase>,
    pub period: Option<String>,
    pub clock: Option<String>,
    pub stale: bool,
    salary: Option<i64>,
    ownership: Option<f64>,
    injury: Option<InjuryDesignation>,
}

impl SlotRow {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn dom_id(&self) -> String {
        self.dom_id.to_owned()
    }

    /// The player page on `contest`, closing back to `back`; `None` for a DST.
    pub fn detail_href(&self, contest: SlateId, back: &str) -> Option<String> {
        self.player
            .as_ref()
            .map(|id| crate::players::href(contest, id, back))
    }

    pub fn injury(&self) -> Option<InjuryChip> {
        self.injury.map(injuries::chip)
    }

    /// The compact row name; DST names return unchanged.
    pub fn abbreviated_name(&self) -> String {
        if self.slot == RosterSlot::Def.position_label() {
            self.name.clone()
        } else {
            abbreviated_name(&self.name)
        }
    }

    /// Whether the name exceeds the content heuristic for a row.
    pub fn is_long_name(&self) -> bool {
        is_long_name(&self.name)
    }

    /// The row's image source.
    pub fn avatar_url(&self) -> String {
        self.avatar.url()
    }

    /// A team logo sits contained and padded; a photo fills the cell.
    pub fn avatar_is_logo(&self) -> bool {
        matches!(self.avatar, Avatar::TeamLogo(_))
    }

    pub fn game(&self) -> Option<&GameLine> {
        self.game.as_ref()
    }

    /// `"KC vs BUF"`, `"KC"`, or `"—"` — the fallback when no slate game
    /// features the team.
    pub fn matchup_str(&self) -> String {
        match (&self.team, &self.opponent) {
            (Some(t), Some(o)) => format!("{t} vs {o}"),
            (Some(t), None) => t.clone(),
            (None, _) => "—".into(),
        }
    }

    /// The collapsed row's headline box score.
    pub fn top_stats(&self) -> &str {
        &self.top_stats
    }

    /// The per-stat scoring lines, for the expand panel.
    pub fn breakdown(&self) -> &[ScoreLine] {
        &self.score.lines
    }

    fn points_parts(&self) -> (String, String) {
        let Some(points) = self.points else {
            return ("—".into(), String::new());
        };
        let formatted = format_points(points);
        let (whole, dec) = formatted.rsplit_once('.').expect("format_points is n.nn");
        (whole.to_string(), format!(".{dec}"))
    }

    pub fn points_whole(&self) -> String {
        self.points_parts().0
    }

    pub fn points_dec(&self) -> String {
        self.points_parts().1
    }

    pub(crate) fn salary(&self) -> Option<i64> {
        self.salary
    }

    pub(crate) fn points(&self) -> Option<f64> {
        self.points
    }

    pub fn has_points(&self) -> bool {
        self.points.is_some()
    }

    /// Official scores and final games are settled, so their projection row
    /// shows the original pregame projection.
    fn is_final(&self) -> bool {
        self.official || self.phase == Some(LiveGamePhase::Final)
    }

    /// A final game shows the original pregame projection; other games show
    /// the pick's current live projection.
    pub fn projection_str(&self) -> Option<String> {
        let projection = if self.is_final() {
            self.pregame_projection
        } else {
            self.live_projection.or(self.pregame_projection)
        };
        projection.map(format_points)
    }

    /// `"final"` for a final game's pregame projection; live projections are
    /// `"over"` or `"under"` the original pregame projection, or empty.
    pub fn projection_tone(&self) -> &'static str {
        if self.is_final() {
            "final"
        } else {
            live::projection_tone(
                self.live_projection.or(self.pregame_projection),
                self.pregame_projection,
            )
        }
    }

    pub fn projection_title(&self) -> &'static str {
        if self.is_final() {
            "Pregame projection"
        } else {
            "Live projection"
        }
    }

    pub fn score_increased(&self) -> bool {
        self.score_direction == Some(ScoreDirection::Increase)
    }

    pub fn score_decreased(&self) -> bool {
        self.score_direction == Some(ScoreDirection::Decrease)
    }

    /// The flash class a changed score carries on both score spans:
    /// `" score-flash-increase"`, `" score-flash-decrease"`, or `""`.
    pub fn score_flash_class(&self) -> &'static str {
        if self.score_increased() {
            " score-flash-increase"
        } else if self.score_decreased() {
            " score-flash-decrease"
        } else {
            ""
        }
    }

    /// The changed-frame delta under the score: `"+2.00"`, `"-1.75"`, or `""`.
    pub fn score_delta(&self) -> String {
        self.score_delta.map_or_else(String::new, |delta| {
            let formatted = format_points(delta);
            if formatted.starts_with('-') {
                formatted
            } else {
                format!("+{formatted}")
            }
        })
    }

    pub fn salary_str(&self) -> String {
        match self.salary {
            Some(v) => format!("${}", format_thousands(v)),
            None => "—".into(),
        }
    }

    pub fn ownership_str(&self) -> String {
        self.ownership.map_or_else(|| "—".into(), share_str)
    }

    pub fn status(&self) -> &str {
        if self.coverage == Coverage::Unavailable {
            "Awaiting stats"
        } else if self.stale {
            "Updates delayed"
        } else if self.coverage == Coverage::Partial {
            "Points allowed pending"
        } else if self.phase == Some(LiveGamePhase::Scheduled) {
            self.kickoff.as_deref().unwrap_or("Upcoming")
        } else {
            ""
        }
    }

    pub fn period_clock(&self) -> Option<String> {
        match (&self.period, &self.clock) {
            (Some(period), Some(clock)) => {
                let period = period
                    .parse::<u8>()
                    .map(|period| format!("Q{period}"))
                    .unwrap_or_else(|_| period.clone());
                Some(format!("{period} · {clock}"))
            }
            (Some(period), None) => Some(period.clone()),
            (None, Some(clock)) => Some(clock.clone()),
            (None, None) => None,
        }
    }

    pub fn has_status(&self) -> bool {
        !self.status().is_empty()
    }
}

/// An empty display string reads as a dash, never as a blank cell.
fn or_dash(s: String) -> String {
    if s.is_empty() { "—".into() } else { s }
}

/// Whether a pick shows the passing box score. The player's true position
/// wins, so a FLEX resolves to what the player actually is. An unknown
/// position falls back to the slot.
fn is_passing(slot: RosterSlot, position: Option<&str>) -> bool {
    match position.map(str::to_ascii_uppercase).as_deref() {
        Some("QB") => true,
        Some(_) => false,
        None => slot == RosterSlot::Qb,
    }
}

/// A player's headline box score. A QB shows `C/A, YDS, TD, INT`; every other
/// player shows a combined rushing and receiving line with one total-touchdown
/// count. A zero TD or INT count is dropped, matching the source screens.
fn top_stats_line(slot: RosterSlot, position: Option<&str>, stats: &NflPlayerWeekStats) -> String {
    if is_passing(slot, position) {
        // Weeks ingested before completions and attempts existed report zero
        // for both, so lead with the yards rather than a false "0/0".
        let mut line = if stats.attempts > 0 {
            format!(
                "{}/{}, {} YDS",
                stats.completions, stats.attempts, stats.passing_yards
            )
        } else {
            format!("{} YDS", stats.passing_yards)
        };
        if stats.passing_tds > 0 {
            line.push_str(&format!(", {} TD", stats.passing_tds));
        }
        if stats.passing_interceptions > 0 {
            line.push_str(&format!(", {} INT", stats.passing_interceptions));
        }
        return line;
    }

    let receiving = || format!("{} REC, {} YDS", stats.receptions, stats.receiving_yards);
    let tds = stats.rushing_tds
        + stats.receiving_tds
        + stats.special_teams_tds
        + stats.fumble_recovery_tds;

    let mut parts = Vec::new();
    if stats.rushing_attempts > 0 || stats.rushing_yards != 0 {
        parts.push(format!(
            "{} CAR, {} YDS",
            stats.rushing_attempts, stats.rushing_yards
        ));
    }
    if stats.receptions > 0 || stats.receiving_yards != 0 {
        parts.push(receiving());
    }
    if tds > 0 {
        parts.push(format!("{tds} TD"));
    }
    if parts.is_empty() {
        // Played, but recorded no rushing or receiving production.
        parts.push(receiving());
    }
    parts.join(", ")
}

/// The collapsed row's headline: "Awaiting stats" without points, blank
/// before kickoff, otherwise the pick's box score.
fn pick_top_stats(slot: RosterSlot, position: Option<&str>, pick: &PickScore) -> String {
    if pick.points.is_none() {
        "Awaiting stats".into()
    } else if pick.is_scheduled() {
        String::new()
    } else if slot == RosterSlot::Def {
        if pick.has_stats {
            or_dash(pick.score.stat_line())
        } else {
            String::new()
        }
    } else {
        pick.stats
            .as_ref()
            .map(|stats| top_stats_line(slot, position, stats))
            .unwrap_or_default()
    }
}

/// One row per roster slot from the slot's score, defense last.
pub fn build_picks<'a>(
    lineup: &Lineup,
    names: &HashMap<NflPlayerId, PlayerIdentity>,
    scores: &[(RosterSlot, PickScore)],
    slate: &[Game],
    salaried: impl Fn(&PlayerOrDefenseId) -> Option<&'a SalariedPlayer>,
    ownership: &Ownership,
    avatars: &Avatars,
) -> Picks {
    let mut rows: Vec<SlotRow> = lineup
        .player_slots()
        .into_iter()
        .zip(scores)
        .map(|((slot, id), (_, pick))| {
            let known = names.get(id);
            let team = pick
                .team
                .map(|team| team.as_str().to_owned())
                .or_else(|| known.and_then(|k| k.team.as_ref().map(|t| t.as_str().to_owned())));
            let value = PlayerOrDefenseId::Player(id.clone());
            let row = salaried(&value);
            SlotRow {
                // The player page needs the same identity or slate row to exist.
                player: (known.is_some() || row.is_some()).then(|| id.clone()),
                name: known.map_or_else(|| id.as_ref().to_string(), |k| k.name.clone()),
                avatar: Avatar::new(false, avatars.get(&value)),
                team: team.clone(),
                kickoff: team.as_deref().and_then(|team| team_kickoff(slate, team)),
                game: team.as_deref().and_then(|t| game_line(slate, t)),
                salary: row.map(|row| i64::from(row.salary)),
                ownership: ownership.player(id),
                injury: row.and_then(|row| row.injury),
                pregame_projection: row.and_then(|row| row.projected_points),
                ..SlotRow::scored(slot, known.and_then(|k| k.position.as_deref()), pick)
            }
        })
        .collect();

    let def_team = lineup.def.as_str().to_owned();
    let defense_id = PlayerOrDefenseId::Defense(lineup.def);
    let row = salaried(&defense_id);
    if let Some((_, pick)) = scores.last() {
        rows.push(SlotRow {
            name: format!("{def_team} DST"),
            avatar: Avatar::new(true, avatars.get(&defense_id)),
            team: Some(def_team.clone()),
            kickoff: team_kickoff(slate, &def_team),
            game: game_line(slate, &def_team),
            salary: row.map(|row| i64::from(row.salary)),
            ownership: ownership.defense(&lineup.def),
            injury: row.and_then(|row| row.injury),
            pregame_projection: row.and_then(|row| row.projected_points),
            ..SlotRow::scored(RosterSlot::Def, None, pick)
        });
    }

    let total = live::sum_picks(scores.iter().map(|(_, pick)| pick)).points;
    Picks { rows, total }
}

impl SlotRow {
    /// A slate player outside any lineup, shown under their position's slot.
    pub(crate) fn for_player(
        player: &SalariedPlayer,
        media: Option<&Media>,
        slate: &[Game],
        pick: &PickScore,
        ownership: Option<f64>,
    ) -> Self {
        let team = player.team.as_str();
        Self {
            player: player.id.clone(),
            name: player.name.clone(),
            avatar: Avatar::new(player.position.is_defense(), media),
            team: Some(team.to_owned()),
            kickoff: team_kickoff(slate, team),
            game: game_line(slate, team),
            salary: Some(i64::from(player.salary)),
            ownership,
            injury: player.injury,
            pregame_projection: player.projected_points,
            ..Self::scored(RosterSlot::for_position(player.position), None, pick)
        }
    }

    /// The row's scoring half; the caller fills in who the pick is.
    fn scored(slot: RosterSlot, position: Option<&str>, pick: &PickScore) -> Self {
        let game = pick.game.as_ref();
        Self {
            slot: slot.position_label(),
            dom_id: slot.dom_id(),
            player: None,
            name: String::new(),
            avatar: Avatar::Silhouette,
            team: None,
            kickoff: None,
            opponent: pick.opponent.map(|opponent| opponent.as_str().to_owned()),
            game: None,
            top_stats: pick_top_stats(slot, position, pick),
            score: pick.score.clone(),
            points: pick.points.filter(|_| !pick.is_scheduled()),
            live_projection: pick.projected_points,
            pregame_projection: None,
            official: pick.source == Some(ScoreSource::Official),
            score_direction: None,
            score_delta: None,
            coverage: pick.coverage,
            phase: game.map(|game| game.phase),
            period: game.and_then(|game| game.period.clone()),
            clock: game.and_then(|game| game.clock.clone()),
            stale: pick.stale,
            salary: None,
            ownership: None,
            injury: None,
        }
    }
}

pub(crate) fn update_score_directions(
    page: &mut EntryPage,
    previous: &mut HashMap<&'static str, f64>,
) {
    let Some(picks) = page.picks.as_mut() else {
        previous.clear();
        return;
    };

    for row in &mut picks.rows {
        let outcome = match row.points {
            Some(current) => previous.insert(row.dom_id, current).and_then(|old| {
                score_direction(old, current).map(|direction| (direction, current - old))
            }),
            None => {
                previous.remove(row.dom_id);
                None
            }
        };
        (row.score_direction, row.score_delta) = outcome
            .map_or((None, None), |(direction, delta)| {
                (Some(direction), Some(delta))
            });
    }
}

fn score_direction(previous: f64, current: f64) -> Option<ScoreDirection> {
    if scoring::ties(previous, current) {
        None
    } else if current > previous {
        Some(ScoreDirection::Increase)
    } else {
        Some(ScoreDirection::Decrease)
    }
}

/// A content heuristic for long names; CSS handles narrow containers.
pub(crate) const LONG_NAME_CHARS: usize = 15;

/// A player name with its first word abbreviated when it has a surname.
/// Already-initialized first tokens pass through unchanged. Two-character first
/// names are also kept intact. Everything after the first word is kept, so
/// compound last names survive; a single-word name passes through.
pub(crate) fn abbreviated_name(name: &str) -> String {
    match name.split_once(' ') {
        Some((first, _)) if first.contains('.') || first.chars().count() == 2 => name.to_string(),
        Some((first, rest)) if !rest.is_empty() => match first.chars().next() {
            Some(initial) => format!("{initial}. {rest}"),
            None => name.to_string(),
        },
        _ => name.to_string(),
    }
}

/// Whether a name exceeds the content-length heuristic for a row.
pub(crate) fn is_long_name(name: &str) -> bool {
    name.chars().count() > LONG_NAME_CHARS
}

/// The team's slate kickoff as `"Sun 11/23 1:00pm"` Eastern, `None` while
/// unscheduled.
pub(crate) fn team_kickoff(slate: &[Game], team: &str) -> Option<String> {
    slate
        .iter()
        .find(|g| g.home_team.as_str() == team || g.away_team.as_str() == team)
        .and_then(|g| g.kickoff_eastern())
        .map(short_kickoff)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::entries::ownership::compute_ownership;
    use crate::tests::factories;
    use nfl_data::ScoreSource;
    use nfl_data::scoring::{score_defense, score_player};
    use nfl_model::{
        DfsPosition, Game, PlayerWeekStats as NflPlayerWeekStats, TeamAbbr,
        TeamWeekStats as NflTeamWeekStats,
    };

    pub(in crate::entries) fn lineup() -> Lineup {
        Lineup {
            qb: NflPlayerId("00-QB".into()),
            rb1: NflPlayerId("00-RB1".into()),
            rb2: NflPlayerId("00-RB2".into()),
            wr1: NflPlayerId("00-WR1".into()),
            wr2: NflPlayerId("00-WR2".into()),
            wr3: NflPlayerId("00-WR3".into()),
            te: NflPlayerId("00-TE".into()),
            flex: NflPlayerId("00-FLEX".into()),
            def: TeamAbbr::KC,
        }
    }

    /// Every pick named, each on KC.
    fn names() -> HashMap<NflPlayerId, PlayerIdentity> {
        [
            ("00-QB", "Quinn Back"),
            ("00-RB1", "Alpha Runner"),
            ("00-RB2", "Beta Runner"),
            ("00-WR1", "Wide One"),
            ("00-WR2", "Wide Two"),
            ("00-WR3", "Wide Three"),
            ("00-TE", "Tight End"),
            ("00-FLEX", "Flex Player"),
        ]
        .into_iter()
        .map(|(gsis, name)| {
            (
                NflPlayerId(gsis.to_string()),
                factories::identity(name, Some("KC")),
            )
        })
        .collect()
    }

    struct WeekStats {
        players: HashMap<NflPlayerId, NflPlayerWeekStats>,
        defenses: HashMap<TeamAbbr, NflTeamWeekStats>,
    }

    /// RB1 with 100 rushing yards (13.00) and the KC defense allowing 3
    /// (7.00); every other slot has no stat row.
    fn week_stats() -> WeekStats {
        let rb = NflPlayerWeekStats {
            opponent: Some(TeamAbbr::BUF),
            ..factories::rb_stats("00-RB1", 1, 100)
        };
        let def = NflTeamWeekStats {
            points_allowed: 3,
            ..factories::defense_stats("KC", "LA", 1)
        };
        WeekStats {
            players: [(NflPlayerId("00-RB1".into()), rb)].into(),
            defenses: [(TeamAbbr::KC, def)].into(),
        }
    }

    /// RB1's game (KC home vs BUF) with a final score.
    fn slate() -> Vec<Game> {
        vec![Game {
            home_score: Some(20),
            away_score: Some(13),
            ..factories::game("2025_01_BUF_KC", 1)
        }]
    }

    /// Official per-pick scores, as the snapshot reports them once stats publish.
    fn official_picks(lineup: &Lineup, stats: &WeekStats) -> Vec<(RosterSlot, PickScore)> {
        let official = |points: f64| PickScore {
            points: Some(points),
            projected_points: Some(points),
            coverage: Coverage::Complete,
            score: Default::default(),
            team: None,
            opponent: None,
            stats: None,
            has_stats: false,
            game: None,
            stale: false,
            minutes_remaining: 0.0,
            source: Some(ScoreSource::Official),
        };
        let mut picks: Vec<_> = lineup
            .player_slots()
            .into_iter()
            .map(|(slot, id)| {
                let pick = match stats.players.get(id) {
                    Some(row) => {
                        let score = score_player(row);
                        let points = score.total;
                        PickScore {
                            score,
                            team: Some(row.team),
                            opponent: row.opponent,
                            stats: Some(row.clone()),
                            has_stats: true,
                            ..official(points)
                        }
                    }
                    None => official(0.0),
                };
                (slot, pick)
            })
            .collect();
        let defense = match stats.defenses.get(&lineup.def) {
            Some(row) => {
                let score = score_defense(row);
                let points = score.total;
                PickScore {
                    score,
                    team: Some(row.team),
                    opponent: Some(row.opponent),
                    has_stats: true,
                    ..official(points)
                }
            }
            None => official(0.0),
        };
        picks.push((RosterSlot::Def, defense));
        picks
    }

    /// The default page inputs, with each part overridable by a test.
    struct Fixture {
        names: HashMap<NflPlayerId, PlayerIdentity>,
        stats: WeekStats,
        ownership: Ownership,
    }

    impl Default for Fixture {
        fn default() -> Fixture {
            Fixture {
                names: names(),
                stats: week_stats(),
                ownership: compute_ownership(&[lineup()]),
            }
        }
    }

    impl Fixture {
        fn picks(&self) -> Picks {
            self.picks_with(&Avatars::default())
        }

        fn picks_with(&self, avatars: &Avatars) -> Picks {
            build_picks(
                &lineup(),
                &self.names,
                &official_picks(&lineup(), &self.stats),
                &slate(),
                |_| None,
                &self.ownership,
                avatars,
            )
        }
    }

    /// The fixture's rows, for the tests that override nothing.
    fn picks() -> Picks {
        Fixture::default().picks()
    }

    fn page_with_picks(picks: Option<Picks>) -> EntryPage {
        EntryPage {
            team_name: "Test Team".into(),
            owner_name: "Test Owner".into(),
            logo_url: None,
            contest_id: SlateId(20260011),
            contest_name: "Test Contest".into(),
            rank: None,
            score: ScoreMeta {
                coverage: Coverage::Complete,
                events_url: None,
                active: false,
                delayed: false,
                official: false,
                live: None,
                pregame_projection: None,
            },
            picks,
        }
    }

    /// The rendered score summary for `status`.
    fn score_summary(
        status: nfl_data::ScoreStatus,
        picks: Option<Picks>,
        pregame: Option<PregameProjection>,
    ) -> String {
        let scores = SlateScores {
            status,
            active: false,
            delayed: false,
            games_final: false,
        };
        let lineup = LineupScore {
            points: Some(41.0),
            coverage: Coverage::Complete,
            minutes_remaining: 0.0,
            projected: Some(150.0),
            original_projected: None,
        };
        let mut page = page_with_picks(picks);
        page.score = ScoreMeta::new(scores, lineup, pregame, None);
        crate::entries::handlers::render_score_summary(page)
    }

    #[test]
    fn final_total_shows_the_pregame_projection_in_place_of_points() {
        use nfl_data::ScoreStatus::{Live, Official, Unavailable, Upcoming};
        let full = Some(PregameProjection {
            points: 112.4,
            projected_picks: 9,
            picks: 9,
        });
        let partial = Some(PregameProjection {
            points: 98.2,
            projected_picks: 8,
            picks: 9,
        });

        let caption = score_summary(Official, Some(picks()), full);
        assert!(caption.contains(">Proj 112.40</div>"), "{caption}");
        assert!(!caption.contains(">points<"), "{caption}");

        let caption = score_summary(Official, Some(picks()), partial);
        assert!(caption.contains(">Proj 98.20*</div>"), "{caption}");
        assert!(
            caption.contains(r#"title="Pregame projection for 8 of 9 picks""#),
            "{caption}"
        );

        let caption = score_summary(Official, Some(picks()), None);
        assert!(caption.contains(">points</div>"), "{caption}");

        let caption = score_summary(Unavailable, Some(picks()), full);
        assert!(
            caption.contains(">points</div>"),
            "not final yet: {caption}"
        );

        let caption = score_summary(Live, Some(picks()), full);
        assert!(
            caption.contains(r#"text-success" title="Live projection">150.00</div>"#),
            "toned against the pregame projection: {caption}"
        );
        assert!(!caption.contains(">Proj "), "{caption}");

        let caption = score_summary(Upcoming, None, full);
        assert!(!caption.contains(">Proj "), "{caption}");
        assert!(!caption.contains(">points<"), "{caption}");
    }

    #[test]
    fn scheduled_row_shows_kickoff_and_dash_score() {
        let mut picks = picks();
        let row = &mut picks.rows[0];
        row.kickoff = Some("Sun 9/7 1:00pm".into());
        row.coverage = Coverage::Complete;
        row.phase = Some(LiveGamePhase::Scheduled);
        row.points = None;

        assert_eq!(row.status(), "Sun 9/7 1:00pm");
        assert!(row.has_status());
        assert_eq!(row.points_whole(), "—");
        assert_eq!(row.points_dec(), "");
        assert!(!row.has_points());

        row.kickoff = None;
        assert_eq!(row.status(), "Upcoming");

        row.points = Some(0.0);
        row.phase = Some(LiveGamePhase::Final);
        assert!(row.has_points());
        assert_eq!(row.points_whole(), "0");
        assert_eq!(row.points_dec(), ".00");
    }

    #[test]
    fn score_direction_uses_display_precision() {
        assert!(matches!(
            score_direction(10.00, 11.00),
            Some(ScoreDirection::Increase)
        ));
        assert!(matches!(
            score_direction(11.00, 10.00),
            Some(ScoreDirection::Decrease)
        ));
        assert!(score_direction(10.00, 10.00).is_none());
        assert!(score_direction(10.00, 10.004).is_none());
        assert!(score_direction(10.004, 10.00).is_none());
    }

    #[test]
    fn score_delta_formats_signs_rounding_and_dash() {
        let mut picks = picks();
        let row = &mut picks.rows[0];
        assert_eq!(row.score_delta(), "");
        row.score_delta = Some(2.0);
        assert_eq!(row.score_delta(), "+2.00");
        row.score_delta = Some(-1.75);
        assert_eq!(row.score_delta(), "-1.75");
        row.score_delta = Some(1.236);
        assert_eq!(row.score_delta(), "+1.24");
    }

    #[test]
    fn update_score_directions_tracks_numeric_rows_and_resets_missing_rows() {
        let mut page = page_with_picks(Some(picks()));
        let mut previous = HashMap::new();

        update_score_directions(&mut page, &mut previous);
        assert!(
            page.picks
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .all(|row| !row.score_increased() && !row.score_decreased())
        );

        let picks = page.picks.as_mut().unwrap();
        picks.rows[1].points = Some(14.0);
        picks.rows[2].points = Some(0.004);
        update_score_directions(&mut page, &mut previous);
        let picks = page.picks.as_ref().unwrap();
        assert!(picks.rows[1].score_increased());
        assert_eq!(picks.rows[1].score_delta(), "+1.00");
        assert!(!picks.rows[2].score_increased());
        assert!(!picks.rows[2].score_decreased());
        assert_eq!(picks.rows[2].score_delta(), "");

        page.picks.as_mut().unwrap().rows[1].points = Some(14.004);
        update_score_directions(&mut page, &mut previous);
        assert!(!page.picks.as_ref().unwrap().rows[1].score_increased());
        assert_eq!(page.picks.as_ref().unwrap().rows[1].score_delta(), "");

        page.picks.as_mut().unwrap().rows[1].points = None;
        update_score_directions(&mut page, &mut previous);
        assert!(!previous.contains_key("rb1"));
        assert!(!page.picks.as_ref().unwrap().rows[1].score_increased());
        assert_eq!(page.picks.as_ref().unwrap().rows[1].score_delta(), "");

        page.picks.as_mut().unwrap().rows[1].points = Some(15.0);
        update_score_directions(&mut page, &mut previous);
        assert!(!page.picks.as_ref().unwrap().rows[1].score_increased());
        assert_eq!(page.picks.as_ref().unwrap().rows[1].score_delta(), "");

        page.picks = None;
        update_score_directions(&mut page, &mut previous);
        assert!(previous.is_empty());
    }

    #[test]
    fn rows_preserve_roster_identity() {
        let picks = picks();
        let rows: Vec<(String, &str, &str)> = picks
            .rows
            .iter()
            .map(|r| (r.dom_id(), r.slot, r.name.as_str()))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("qb".to_string(), "QB", "Quinn Back"),
                ("rb1".to_string(), "RB", "Alpha Runner"),
                ("rb2".to_string(), "RB", "Beta Runner"),
                ("wr1".to_string(), "WR", "Wide One"),
                ("wr2".to_string(), "WR", "Wide Two"),
                ("wr3".to_string(), "WR", "Wide Three"),
                ("te".to_string(), "TE", "Tight End"),
                ("flex".to_string(), "FLEX", "Flex Player"),
                ("def".to_string(), "DEF", "KC DST"),
            ]
        );
    }

    #[test]
    fn missing_salary_and_ownership_render_a_dash() {
        let picks = Fixture {
            ownership: Ownership::default(),
            ..Fixture::default()
        }
        .picks();
        assert_eq!(picks.rows[0].salary_str(), "—");
        assert_eq!(picks.rows[0].ownership_str(), "—");
        assert_eq!(picks.rows[8].salary_str(), "—", "DST salary also dashes");
        assert_eq!(picks.rows[8].ownership_str(), "—");
    }

    #[test]
    fn top_stats_line_is_position_specific() {
        use RosterSlot::*;
        let qb = NflPlayerWeekStats {
            completions: 26,
            attempts: 38,
            passing_yards: 182,
            passing_tds: 1,
            passing_interceptions: 1,
            ..factories::player_stats("00-QB", 1)
        };
        assert_eq!(
            top_stats_line(Qb, Some("QB"), &qb),
            "26/38, 182 YDS, 1 TD, 1 INT"
        );

        let rb = NflPlayerWeekStats {
            rushing_attempts: 11,
            rushing_yards: 105,
            rushing_tds: 2,
            ..factories::player_stats("00-RB", 1)
        };
        assert_eq!(
            top_stats_line(Rb1, Some("RB"), &rb),
            "11 CAR, 105 YDS, 2 TD"
        );

        // A pass-catching back shows both lines with one combined TD count.
        let dual = NflPlayerWeekStats {
            rushing_attempts: 11,
            rushing_yards: 105,
            rushing_tds: 1,
            receptions: 3,
            receiving_yards: 25,
            receiving_tds: 1,
            ..factories::player_stats("00-RB", 1)
        };
        assert_eq!(
            top_stats_line(Rb1, Some("RB"), &dual),
            "11 CAR, 105 YDS, 3 REC, 25 YDS, 2 TD"
        );

        // A zero TD count is dropped.
        let rb_no_td = NflPlayerWeekStats {
            rushing_attempts: 14,
            rushing_yards: 43,
            ..factories::player_stats("00-RB", 1)
        };
        assert_eq!(top_stats_line(Rb2, Some("RB"), &rb_no_td), "14 CAR, 43 YDS");

        let wr = NflPlayerWeekStats {
            receptions: 2,
            receiving_yards: 37,
            ..factories::player_stats("00-WR", 1)
        };
        assert_eq!(top_stats_line(Wr1, Some("WR"), &wr), "2 REC, 37 YDS");

        let te = NflPlayerWeekStats {
            receptions: 5,
            receiving_yards: 41,
            receiving_tds: 1,
            ..factories::player_stats("00-TE", 1)
        };
        assert_eq!(top_stats_line(Te, Some("TE"), &te), "5 REC, 41 YDS, 1 TD");

        // Played but no production — the receiving line still shows.
        let blank = NflPlayerWeekStats {
            ..factories::player_stats("00-WR", 1)
        };
        assert_eq!(top_stats_line(Wr1, Some("WR"), &blank), "0 REC, 0 YDS");

        // FLEX resolves to the player's true position (a receiver here).
        assert_eq!(top_stats_line(Flex, Some("WR"), &wr), "2 REC, 37 YDS");
        // Unknown position at FLEX is never a QB — the skill line.
        assert_eq!(top_stats_line(Flex, None, &wr), "2 REC, 37 YDS");
        // Unknown position at the QB slot falls back to the passing line.
        assert_eq!(top_stats_line(Qb, None, &qb), "26/38, 182 YDS, 1 TD, 1 INT");

        // A week ingested before completions and attempts existed: no "0/0".
        let old_week = NflPlayerWeekStats {
            passing_yards: 284,
            passing_tds: 1,
            ..factories::player_stats("00-QB", 1)
        };
        assert_eq!(top_stats_line(Qb, Some("QB"), &old_week), "284 YDS, 1 TD");
    }

    #[test]
    fn row_top_stats_is_the_box_score_not_the_scoring_line() {
        let picks = picks();
        // RB1's collapsed line is the natural box score (the fixture sets no
        // carries), distinct from its fantasy-scoring line.
        assert_eq!(picks.rows[1].top_stats(), "0 CAR, 100 YDS");
        assert_eq!(picks.rows[1].score.stat_line(), "100 RuY, 100+ RuY Gm");
        assert_eq!(picks.rows[0].top_stats(), "");
    }

    #[test]
    fn statless_row_blanks_the_stats_cell() {
        let picks = picks();
        let qb = &picks.rows[0];
        assert_eq!(qb.top_stats(), "");
        assert!(qb.breakdown().is_empty());
        assert_eq!(qb.points_whole(), "0");
        assert_eq!(qb.points_dec(), ".00");
        assert_eq!(qb.matchup_str(), "KC");
    }

    #[test]
    fn defense_row_scores_points_allowed_tier() {
        let picks = picks();
        let def = &picks.rows[8];
        assert_eq!(def.top_stats(), "3 DE/PA");
        assert_eq!(def.matchup_str(), "KC vs LA");
        assert_eq!(def.points_whole(), "7");
        assert_eq!(def.points_dec(), ".00");
    }

    #[test]
    fn statless_defense_row_when_defense_has_no_stats() {
        let mut f = Fixture::default();
        f.stats.defenses.clear();
        let picks = f.picks();
        let def = &picks.rows[8];
        assert_eq!(def.top_stats(), "");
        assert!(def.breakdown().is_empty());
        assert_eq!(def.points_whole(), "0");
        assert_eq!(def.points_dec(), ".00");
        assert_eq!(def.matchup_str(), "KC");
    }

    #[test]
    fn scoreless_stat_row_still_renders_a_dash() {
        // A defense that allows 21-27 points and does nothing else plays, so
        // it has a stat row and a matchup, but nothing that scores. The stat
        // cell must not go blank.
        let scoreless = NflTeamWeekStats {
            points_allowed: 24,
            ..factories::defense_stats("KC", "LA", 1)
        };
        let mut f = Fixture::default();
        f.stats.defenses = [(TeamAbbr::KC, scoreless)].into();
        let picks = f.picks();
        let def = &picks.rows[8];
        assert_eq!(def.matchup_str(), "KC vs LA");
        assert_eq!(def.top_stats(), "—");
    }

    #[test]
    fn matchup_renders_dash_with_no_team_and_no_stat_row() {
        let mut f = Fixture::default();
        f.names.insert(
            NflPlayerId("00-QB".into()),
            factories::identity("Quinn Back", None),
        );
        let picks = f.picks();
        assert_eq!(picks.rows[0].matchup_str(), "—");
    }

    #[test]
    fn abbreviated_name_preserves_surnames_and_short_tokens() {
        for (full, abbreviated) in [
            ("Drake Maye", "D. Maye"),
            ("Wan'Dale Robinson", "W. Robinson"),
            ("Jaxon Smith-Njigba", "J. Smith-Njigba"),
            ("Amon-Ra St. Brown Jr.", "A. St. Brown Jr."),
            ("Mononymous-Longer-Than-Fits", "Mononymous-Longer-Than-Fits"),
            ("T.J. Hockenson", "T.J. Hockenson"),
            ("RJ Harvey", "RJ Harvey"),
        ] {
            assert_eq!(abbreviated_name(full), abbreviated, "{full}");
        }
    }

    /// A priced slate row on the KC game, kicking off at 1:00pm Eastern.
    pub(in crate::entries) fn salaried(
        id: Option<&str>,
        name: &str,
        position: DfsPosition,
        salary: u32,
        fppg: f64,
        games_played: u8,
    ) -> SalariedPlayer {
        SalariedPlayer {
            id: id.map(|id| NflPlayerId(id.into())),
            game: Arc::new(factories::game_at(
                "2025_01_BUF_KC",
                1,
                datetime!(2025-09-07 13:00 -4),
            )),
            name: name.into(),
            position,
            team: TeamAbbr::KC,
            salary,
            games_played,
            fppg,
            injury: None,
            projected_points: None,
            projected_points_allowed: None,
            scored_stats: None,
        }
    }

    #[test]
    fn abbreviated_name_preserves_defense_rows() {
        let info = PickInfo::new(
            salaried(None, "KC DST", DfsPosition::Dst, 3_000, 0.0, 0),
            None,
        );
        assert!(info.is_dst());
        assert_eq!(info.abbreviated_name(), "KC DST");

        let picks = picks();
        let defense = &picks.rows[8];
        assert_eq!(defense.abbreviated_name(), "KC DST");
    }

    #[test]
    fn is_long_name_starts_after_fifteen_characters() {
        assert!(!is_long_name("Patrick Mahomes"), "15 chars stays short");
        assert!(is_long_name("Jameson Williams"), "16 chars is long");
    }

    #[test]
    fn entry_page_total_agrees_with_the_standings_total() {
        let picks = picks();
        assert_eq!(picks.total, Some(20.0));
    }

    #[test]
    fn unknown_player_renders_raw_id_and_dash_matchup() {
        let mut f = Fixture::default();
        f.names.remove(&NflPlayerId("00-QB".into()));
        let picks = f.picks();
        let qb = &picks.rows[0];
        assert_eq!(qb.name, "00-QB");
        assert_eq!(qb.matchup_str(), "—");
    }

    #[test]
    fn game_line_bolds_the_home_team_when_the_pick_is_home() {
        let g = Game {
            home_score: Some(20),
            away_score: Some(13),
            ..factories::game("2025_01_BUF_KC", 1)
        };
        let line = game_line(&[g], "KC").expect("game found");
        assert_eq!(line.home, "KC");
        assert_eq!(line.away, "BUF");
        assert_eq!(line.home_score, Some(20));
        assert_eq!(line.away_score, Some(13));
        assert!(line.home_is_pick, "KC is the home side");
    }

    #[test]
    fn game_line_marks_away_pick_and_keeps_missing_scores() {
        let line = game_line(&[factories::game("2025_01_BUF_KC", 1)], "BUF").expect("game found");
        assert!(!line.home_is_pick, "BUF is the away side");
        assert_eq!(line.home_score, None);
        assert_eq!(line.away_score, None);
    }

    #[test]
    fn game_line_none_when_team_not_on_slate() {
        assert!(game_line(&[factories::game("2025_01_BUF_KC", 1)], "SF").is_none());
    }

    #[test]
    fn live_row_shows_projection_with_tone_against_original_projection() {
        let mut picks = picks();
        let row = &mut picks.rows[0];
        row.official = false;
        row.pregame_projection = Some(18.4);
        row.live_projection = Some(20.0);
        assert_eq!(row.projection_str().as_deref(), Some("20.00"));
        assert_eq!(row.projection_tone(), "over");

        row.live_projection = Some(16.0);
        assert_eq!(row.projection_str().as_deref(), Some("16.00"));
        assert_eq!(row.projection_tone(), "under");

        row.live_projection = Some(18.4);
        assert_eq!(row.projection_tone(), "");

        row.live_projection = Some(20.0);
        row.pregame_projection = None;
        assert_eq!(row.projection_tone(), "");
    }

    #[test]
    fn for_player_carries_both_projection_and_tone() {
        let mut player = salaried(Some("00-RB1"), "RB One", DfsPosition::Rb, 5_000, 10.0, 1);
        player.projected_points = Some(18.4);
        let pick = PickScore {
            points: Some(12.34),
            projected_points: Some(20.0),
            coverage: Coverage::Complete,
            score: Default::default(),
            team: None,
            opponent: None,
            stats: None,
            has_stats: false,
            game: None,
            stale: false,
            minutes_remaining: 0.0,
            source: Some(ScoreSource::Provisional),
        };
        let row = SlotRow::for_player(&player, None, &slate(), &pick, None);
        assert_eq!(row.projection_str().as_deref(), Some("20.00"));
        assert_eq!(row.projection_tone(), "over");
    }

    #[test]
    fn final_row_shows_the_pregame_projection_with_the_final_tone() {
        let mut picks = picks();
        let row = &mut picks.rows[0];
        assert!(row.official);
        row.pregame_projection = Some(18.4);
        row.live_projection = Some(20.0);
        assert_eq!(row.projection_str().as_deref(), Some("18.40"));
        assert_eq!(row.projection_tone(), "final");

        row.official = false;
        row.phase = Some(LiveGamePhase::Final);
        assert_eq!(row.projection_str().as_deref(), Some("18.40"));
        assert_eq!(row.projection_tone(), "final");
    }

    #[test]
    fn mixed_slate_renders_pregame_projections_for_final_games_only() {
        let mut picks = picks();
        for row in &mut picks.rows {
            row.official = false;
            row.phase = Some(LiveGamePhase::InProgress);
            row.pregame_projection = Some(18.4);
            row.live_projection = Some(21.0);
            row.points = Some(12.0);
        }
        picks.rows[0].phase = Some(LiveGamePhase::Final);
        picks.rows[0].live_projection = Some(24.7);
        picks.rows[0].points = Some(24.7);
        let dom_ids: Vec<String> = picks.rows.iter().map(SlotRow::dom_id).collect();

        let html = crate::entries::handlers::render_score_regions(page_with_picks(Some(picks)));
        let points = |dom_id: &str| {
            html.split_once(&format!("entry-7-{dom_id}-points"))
                .and_then(|(_, rest)| rest.split_once("</div>"))
                .map(|(points, _)| points.to_owned())
                .expect("points region")
        };

        let final_game = points(&dom_ids[0]);
        assert!(
            final_game.contains(r#"title="Pregame projection">18.40</span>"#)
                && final_game.contains("text-base-content/50"),
            "{final_game}"
        );
        let live_game = points(&dom_ids[1]);
        assert!(
            live_game.contains(r#"title="Live projection">21.00</span>"#)
                && live_game.contains("text-success"),
            "{live_game}"
        );
    }

    #[test]
    fn picks_carry_the_salaried_rows_original_projection() {
        let players: HashMap<NflPlayerId, SalariedPlayer> = lineup()
            .player_slots()
            .into_iter()
            .map(|(_, id)| {
                let mut row = salaried(
                    Some(id.as_ref()),
                    id.as_ref(),
                    DfsPosition::Rb,
                    5_000,
                    0.0,
                    0,
                );
                if id.as_ref() == "00-RB1" {
                    row.projected_points = Some(18.4);
                }
                (id.clone(), row)
            })
            .collect();
        let mut defense = salaried(None, "KC DST", DfsPosition::Dst, 3_000, 0.0, 0);
        defense.projected_points = Some(7.5);
        let picks = build_picks(
            &lineup(),
            &names(),
            &official_picks(&lineup(), &week_stats()),
            &slate(),
            |value| match value {
                PlayerOrDefenseId::Player(id) => players.get(id),
                PlayerOrDefenseId::Defense(team) => (*team == TeamAbbr::KC).then_some(&defense),
            },
            &Ownership::default(),
            &Avatars::default(),
        );

        assert_eq!(picks.rows[1].projection_str().as_deref(), Some("18.40"));
        assert_eq!(picks.rows[1].projection_tone(), "final");
        assert_eq!(picks.rows[8].projection_str().as_deref(), Some("7.50"));
    }
}
