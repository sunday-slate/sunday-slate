//! The published snapshot: the base plus the live slate, read through one
//! score API whatever the source.

use std::ops::Deref;
use std::sync::Arc;

use nfl_model::{NflPlayerId, PlayerOrDefenseId};
use time::OffsetDateTime;

use super::BaseSnapshot;
use crate::live::{Coverage, LiveSlateSnapshot, PickScore, ScoreSource, ScoreStatus, SlateScores};
use crate::salaried_players::WeeklyStats;
use crate::slates::SlateId;
use crate::{Game, TeamAbbr};

/// One consistent view of NFL data: `base` and the live state for its current
/// slate always come from the same publication.
#[derive(Debug, Default)]
pub struct Snapshot {
    base: Arc<BaseSnapshot>,
    pub(crate) live: Option<Arc<LiveSlateSnapshot>>,
    live_overrides_official: bool,
}

impl Deref for Snapshot {
    type Target = BaseSnapshot;

    fn deref(&self) -> &BaseSnapshot {
        &self.base
    }
}

impl Snapshot {
    pub(crate) fn new(
        base: Arc<BaseSnapshot>,
        live: Option<Arc<LiveSlateSnapshot>>,
        live_overrides_official: bool,
    ) -> Self {
        Self {
            base,
            live,
            live_overrides_official,
        }
    }

    pub fn base(&self) -> &Arc<BaseSnapshot> {
        &self.base
    }

    /// Whether `slate`'s data is unchanged between the two publications, so a
    /// stream can skip a revision that only touched another slate.
    pub fn same_scores(&self, other: &Snapshot, slate: &SlateId) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
            && match (self.live_for(slate), other.live_for(slate)) {
                (None, None) => true,
                (Some(a), Some(b)) => std::ptr::eq(a, b),
                _ => false,
            }
    }

    fn live_for(&self, slate: &SlateId) -> Option<&LiveSlateSnapshot> {
        self.live.as_deref().filter(|live| live.slate == *slate)
    }

    /// Where `slate`'s scores come from at `now`.
    pub fn score_status(&self, slate: &SlateId, now: OffsetDateTime) -> ScoreStatus {
        let Some(info) = self.slate(slate) else {
            return ScoreStatus::Unavailable;
        };
        if !info.locked(now) {
            return if self
                .games_for_slate(slate)
                .iter()
                .any(|game| game.kickoff.is_none())
            {
                ScoreStatus::Unavailable
            } else {
                ScoreStatus::Upcoming
            };
        }
        let live = self.live_for(slate).is_some();
        if live && self.live_overrides_official {
            ScoreStatus::Live
        } else if self.stats_available(slate) {
            ScoreStatus::Official
        } else if live {
            ScoreStatus::Live
        } else {
            ScoreStatus::Unavailable
        }
    }

    pub fn slate_scores(&self, slate: &SlateId, now: OffsetDateTime) -> SlateScores {
        let status = self.score_status(slate, now);
        let live = self.live_for(slate).filter(|_| status == ScoreStatus::Live);
        SlateScores {
            status,
            active: live.is_some_and(LiveSlateSnapshot::has_active_game),
            delayed: match live {
                Some(live) => live.is_delayed(now),
                None => status == ScoreStatus::Unavailable,
            },
            games_final: live.is_some_and(LiveSlateSnapshot::all_games_final),
        }
    }

    /// The slate's games with the scores its status reports.
    pub fn scored_games(&self, slate: &SlateId, now: OffsetDateTime) -> Vec<Game> {
        match self.live_for(slate) {
            Some(live) if self.score_status(slate, now) == ScoreStatus::Live => live.scored_games(),
            _ => self.games_for_slate(slate).to_vec(),
        }
    }

    pub fn player_score(
        &self,
        slate: &SlateId,
        id: &NflPlayerId,
        now: OffsetDateTime,
    ) -> PickScore {
        self.pick_score(slate, &PlayerOrDefenseId::Player(id.clone()), now)
    }

    pub fn defense_score(
        &self,
        slate: &SlateId,
        team: &TeamAbbr,
        now: OffsetDateTime,
    ) -> PickScore {
        self.pick_score(slate, &PlayerOrDefenseId::Defense(*team), now)
    }

    pub fn pick_score(
        &self,
        slate: &SlateId,
        pick: &PlayerOrDefenseId,
        now: OffsetDateTime,
    ) -> PickScore {
        let salaried = self.salaried_player(slate, pick);
        let pregame = salaried.and_then(|player| player.projected_points);
        match self.score_status(slate, now) {
            ScoreStatus::Official => self.official_score(slate, pick),
            ScoreStatus::Live => self
                .live_for(slate)
                .map(|live| match pick {
                    PlayerOrDefenseId::Player(id) => live.player_score(
                        id,
                        pregame,
                        salaried.and_then(|player| player.injury),
                        now,
                    ),
                    PlayerOrDefenseId::Defense(team) => live.defense_score(
                        team,
                        pregame,
                        salaried.and_then(|player| player.projected_points_allowed),
                        now,
                    ),
                })
                .unwrap_or_else(|| PickScore::unavailable(pregame)),
            ScoreStatus::Upcoming | ScoreStatus::Unavailable => PickScore::unavailable(pregame),
        }
    }

    /// A pick without official stats played no snaps: it scores zero.
    fn official_score(&self, slate: &SlateId, pick: &PlayerOrDefenseId) -> PickScore {
        let scored = self
            .salaried_player(slate, pick)
            .and_then(|player| player.scored_stats.as_ref());
        let (team, opponent, stats) = match scored.map(|scored| &scored.stats) {
            Some(WeeklyStats::Player(row)) => (Some(row.team), row.opponent, Some(row.clone())),
            Some(WeeklyStats::Defense(row)) => (Some(row.team), Some(row.opponent), None),
            None => (None, None, None),
        };
        let score = scored
            .map(|scored| scored.score.clone())
            .unwrap_or_default();
        PickScore {
            points: Some(score.total),
            projected_points: Some(score.total),
            coverage: Coverage::Complete,
            score,
            team,
            opponent,
            stats,
            has_stats: scored.is_some(),
            game: None,
            stale: false,
            minutes_remaining: 0.0,
            source: Some(ScoreSource::Official),
        }
    }
}
