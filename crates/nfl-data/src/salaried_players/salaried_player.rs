use crate::scoring::Score;
use nfl_model::{
    DfsPosition, Game, InjuryDesignation, NflPlayerId, PlayerOrDefenseId, PlayerWeekStats,
    TeamAbbr, TeamWeekStats,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct SalariedPlayer {
    pub id: Option<NflPlayerId>,
    pub game: Arc<Game>,
    pub name: String,
    pub position: DfsPosition,
    pub team: TeamAbbr,
    pub salary: u32,
    pub games_played: u8,
    pub fppg: f64,
    /// Latest report status on the current slate, not historical game status.
    pub injury: Option<InjuryDesignation>,
    /// Pregame projected FanDuel points, frozen at the game's kickoff.
    pub projected_points: Option<f64>,
    /// Only for defenses.
    pub projected_points_allowed: Option<f64>,
    pub scored_stats: Option<ScoredStats>,
}

impl SalariedPlayer {
    /// Only team defenses lack a player id.
    pub fn pick_id(&self) -> PlayerOrDefenseId {
        match &self.id {
            Some(id) => PlayerOrDefenseId::Player(id.clone()),
            None => PlayerOrDefenseId::Defense(self.team),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WeeklyStats {
    Player(PlayerWeekStats),
    Defense(TeamWeekStats),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScoredStats {
    pub stats: WeeklyStats,
    pub score: Score,
}
