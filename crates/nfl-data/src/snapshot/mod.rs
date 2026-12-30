use crate::live::identity::LiveIdentityIndex;
use crate::salaried_players::{self, SalariedPlayer, SalariedPlayersBySlot};
use crate::slates::{self, Slate, SlateId};
use crate::store::player_link;
use crate::store::projections::{self, ProjectionSubject, StoredProjection};
use crate::{NflData, NflDataError};
use nfl_model::{
    DfsPositionSlotType, Game, InjuryDesignation, NflPlayerId, PlayerOrDefenseId, SeasonWeek,
    TeamAbbr,
};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use time::OffsetDateTime;

mod scores;

pub use scores::Snapshot;

#[cfg(test)]
mod tests;

/// One slate's salaried players: the position buckets plus direct lookups by
/// gsis id and by team.
#[derive(Debug, Default)]
struct SalariedPlayers {
    by_slot: SalariedPlayersBySlot,
    players: HashMap<NflPlayerId, SalariedPlayer>,
    defenses: HashMap<TeamAbbr, SalariedPlayer>,
}

impl SalariedPlayers {
    /// Index the position buckets. Every row lands in exactly one `Position`
    /// bucket, so the flex duplicates are skipped.
    fn new(by_slot: SalariedPlayersBySlot) -> Self {
        let mut players = HashMap::new();
        let mut defenses = HashMap::new();
        for (slot_type, rows) in &by_slot {
            if matches!(slot_type, DfsPositionSlotType::Flex) {
                continue;
            }
            for row in rows {
                match &row.id {
                    Some(id) => {
                        players.insert(id.clone(), row.clone());
                    }
                    None => {
                        defenses.insert(row.team, row.clone());
                    }
                }
            }
        }
        Self {
            by_slot,
            players,
            defenses,
        }
    }
}

fn annotate_injuries(
    nfl: &NflData,
    links_by_espn: &HashMap<String, String>,
    built: &mut HashMap<SlateId, SalariedPlayersBySlot>,
    current_week_slate_ids: &[SlateId],
) -> Result<(), NflDataError> {
    let Some(report) = nfl
        .injury_report()
        .filter(|report| !report.entries.is_empty())
    else {
        return Ok(());
    };
    let eligible_rows = current_week_slate_ids.iter().any(|slate_id| {
        built
            .get(slate_id)
            .is_some_and(|by_slot| by_slot.values().flatten().any(|row| row.id.is_some()))
    });
    if !eligible_rows {
        return Ok(());
    }

    let mut designations: HashMap<NflPlayerId, Option<InjuryDesignation>> = HashMap::new();
    for entry in &report.entries {
        let Some(espn_id) = entry
            .espn_id
            .as_ref()
            .map(|espn| espn.0.trim())
            .filter(|espn| !espn.is_empty())
        else {
            continue;
        };
        let Some(gsis_id) = links_by_espn.get(espn_id) else {
            continue;
        };
        match designations.entry(NflPlayerId(gsis_id.clone())) {
            Entry::Vacant(slot) => {
                slot.insert(Some(entry.designation));
            }
            Entry::Occupied(mut slot) => {
                if *slot.get() != Some(entry.designation) {
                    slot.insert(None);
                }
            }
        }
    }
    if designations.is_empty() {
        return Ok(());
    }

    for slate_id in current_week_slate_ids {
        if let Some(by_slot) = built.get_mut(slate_id) {
            for row in by_slot.values_mut().flatten() {
                if let Some(id) = &row.id {
                    row.injury = designations.get(id).copied().flatten();
                }
            }
        }
    }
    Ok(())
}

/// Attach each week's stored pregame projection: players through their ESPN
/// id link, defenses by team.
async fn annotate_projections(
    nfl: &NflData,
    links_by_espn: &HashMap<String, String>,
    built: &mut HashMap<SlateId, SalariedPlayersBySlot>,
    slates: &BTreeMap<SlateId, Slate>,
) -> Result<(), NflDataError> {
    let mut players: HashMap<SeasonWeek, HashMap<NflPlayerId, StoredProjection>> = HashMap::new();
    let mut defenses: HashMap<SeasonWeek, HashMap<TeamAbbr, StoredProjection>> = HashMap::new();
    for ((week, subject), projection) in
        projections::for_season(nfl.store.reader(), nfl.season).await?
    {
        match subject {
            ProjectionSubject::Player { espn_id } => {
                if let Some(gsis_id) = links_by_espn.get(&espn_id) {
                    players
                        .entry(week)
                        .or_default()
                        .insert(NflPlayerId(gsis_id.clone()), projection);
                }
            }
            ProjectionSubject::Defense(team) => {
                defenses.entry(week).or_default().insert(team, projection);
            }
        }
    }
    for (slate_id, by_slot) in built.iter_mut() {
        let Some(week) = slates.get(slate_id).map(|slate| slate.season_week) else {
            continue;
        };
        for row in by_slot.values_mut().flatten() {
            let projection = match &row.id {
                Some(id) => players.get(&week).and_then(|week| week.get(id)),
                None => defenses.get(&week).and_then(|week| week.get(&row.team)),
            };
            row.projected_points = projection.map(|row| row.points);
            row.projected_points_allowed = projection.and_then(|row| row.points_allowed);
        }
    }
    Ok(())
}

/// Live polling follows the current slate. The dev feed replays played games,
/// so it follows the latest slate kicked off by its (usually pinned) clock.
fn select_live_slate_id(
    slates: &BTreeMap<SlateId, Slate>,
    current: Option<SlateId>,
    dev_now: Option<OffsetDateTime>,
) -> Option<SlateId> {
    let Some(now) = dev_now else {
        return current;
    };
    slates
        .values()
        .filter(|slate| slate.kickoff.is_some_and(|kickoff| kickoff <= now))
        .max_by_key(|slate| (slate.kickoff, slate.id))
        .map(|slate| slate.id)
}

// Input is ordered by SlateId. A slate stays current until its official stats
// publish, so the hand-off to the next slate happens only on a rebuild.
fn select_current_slate_id<'a>(
    slates: impl Iterator<Item = &'a Slate>,
    stats_available: &HashSet<SlateId>,
) -> Option<SlateId> {
    let mut last_known = None;
    let mut greatest = None;
    for slate in slates {
        greatest = Some(slate.id);
        if slate.kickoff.is_none() {
            continue;
        }
        last_known = Some(slate.id);
        if !stats_available.contains(&slate.id) {
            return Some(slate.id);
        }
    }
    last_known.or(greatest)
}

/// Everything a rebuild publishes: slates, games, salaried players, official
/// stats, injuries, pregame projections, and the live identity index for the current slate.
#[derive(Debug, Default)]
pub struct BaseSnapshot {
    slates: BTreeMap<SlateId, Slate>,
    current_week_slate_ids: Vec<SlateId>,
    current_slate_id: Option<SlateId>,
    games: HashMap<SlateId, Vec<Game>>,
    salaried_players: HashMap<SlateId, SalariedPlayers>,
    stats_available: HashSet<SlateId>,
    /// The slate live polling targets; see [`select_live_slate_id`].
    live_slate_id: Option<SlateId>,
    live_identity: Option<Arc<LiveIdentityIndex>>,
}

impl BaseSnapshot {
    /// Build from the handle: the configured season's stored slates, then the
    /// salaried players that resolve for them.
    pub(crate) async fn build(nfl: &NflData) -> Result<Self, NflDataError> {
        let all_slates: Vec<Slate> = slates::all(nfl).await?.into_iter().collect();

        // Every stored slate's games, resolved at build time; independent of
        // whether the slate resolves to salaried players.
        let mut games: HashMap<SlateId, Vec<Game>> = HashMap::with_capacity(all_slates.len());
        for slate in &all_slates {
            games.insert(slate.id, slates::games(nfl, &slate.id).await?);
        }

        let (mut built, available) =
            salaried_players::build_salaried_players(nfl, all_slates.as_slice(), &games).await?;
        built.retain(|_, by_slot| !by_slot.is_empty());

        let slates: BTreeMap<SlateId, Slate> = all_slates
            .into_iter()
            .filter(|slate| built.contains_key(&slate.id))
            .map(|slate| (slate.id, slate))
            .collect();

        // SlateId groups slates by week.
        let current_week_slate_ids: Vec<SlateId> = match slates.last_key_value() {
            Some((_, latest)) => {
                let mut ids: Vec<SlateId> = slates
                    .values()
                    .rev()
                    .take_while(|slate| slate.season_week == latest.season_week)
                    .map(|slate| slate.id)
                    .collect();
                ids.reverse();
                ids
            }
            None => Vec::new(),
        };

        let links_by_espn = player_link::links_by_espn(nfl.store.reader()).await?;
        annotate_injuries(nfl, &links_by_espn, &mut built, &current_week_slate_ids)?;
        annotate_projections(nfl, &links_by_espn, &mut built, &slates).await?;

        let salaried: HashMap<SlateId, SalariedPlayers> = built
            .into_iter()
            .map(|(slate_id, by_slot)| (slate_id, SalariedPlayers::new(by_slot)))
            .collect();

        let stats_available = available
            .into_iter()
            .filter(|slate_id| slates.contains_key(slate_id))
            .collect();

        let current_slate_id = select_current_slate_id(
            current_week_slate_ids
                .iter()
                .filter_map(|slate_id| slates.get(slate_id)),
            &stats_available,
        );

        let live_slate_id = select_live_slate_id(&slates, current_slate_id, nfl.dev_live_now());
        let live_identity = match live_slate_id.and_then(|id| slates.get(&id)) {
            Some(slate) if nfl.live_enabled() => {
                let mut teams = games
                    .get(&slate.id)
                    .into_iter()
                    .flatten()
                    .flat_map(|game| [game.home_team, game.away_team])
                    .collect::<Vec<_>>();
                teams.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                teams.dedup();
                Some(Arc::new(
                    LiveIdentityIndex::build(nfl, slate.season_week, &teams).await?,
                ))
            }
            _ => None,
        };

        Ok(Self {
            slates,
            current_week_slate_ids,
            current_slate_id,
            games,
            salaried_players: salaried,
            stats_available,
            live_slate_id,
            live_identity,
        })
    }

    pub(crate) fn live_slate(&self) -> Option<&Slate> {
        self.live_slate_id
            .as_ref()
            .and_then(|slate_id| self.slates.get(slate_id))
    }

    pub(crate) fn live_identity(&self) -> Option<Arc<LiveIdentityIndex>> {
        self.live_identity.clone()
    }

    /// Player and team stats cover both sides of every slate game in this publication.
    /// This does not guarantee that the games are final.
    pub fn stats_available(&self, slate_id: &SlateId) -> bool {
        self.stats_available.contains(slate_id)
    }

    /// All slates with salaried players in ascending order
    pub fn slates(&self) -> impl Iterator<Item = &Slate> + '_ {
        self.slates.values()
    }

    /// Latest populated week's slates in ID order. Only these carry injuries.
    pub fn current_week_slates(&self) -> impl Iterator<Item = &Slate> + '_ {
        self.current_week_slate_ids
            .iter()
            .filter_map(|slate_id| self.slates.get(slate_id))
    }

    /// The first slate in the latest salaried week without official stats, or
    /// that week's last slate once all have them. Fixed at build time.
    pub fn current_slate(&self) -> Option<&Slate> {
        self.current_slate_id
            .as_ref()
            .and_then(|slate_id| self.slates.get(slate_id))
    }

    /// The slate with this id, or `None` when it has no salaried players.
    pub fn slate(&self, id: &SlateId) -> Option<&Slate> {
        self.slates.get(id)
    }

    /// The stored slate's games as captured at build time, independent of
    /// whether the slate resolves to salaried players: known kickoffs
    /// ascending, unknown kickoffs last, game id breaking ties. `None` for the
    /// slate itself does not make this empty. Unknown ids and slates with no
    /// membership yield an empty slice.
    pub fn games_for_slate(&self, slate_id: &SlateId) -> &[Game] {
        self.games.get(slate_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Player-only index for `slate_id`; `None` when unpopulated.
    /// All positions, no flex duplicates, no defenses.
    pub fn players_for_slate(
        &self,
        slate_id: &SlateId,
    ) -> Option<&HashMap<NflPlayerId, SalariedPlayer>> {
        self.salaried_players
            .get(slate_id)
            .map(|slate| &slate.players)
    }

    /// The player with this gsis id on `slate_id`, or `None` when the slate
    /// has no such player.
    pub fn player(&self, slate_id: &SlateId, id: &NflPlayerId) -> Option<&SalariedPlayer> {
        self.salaried_players.get(slate_id)?.players.get(id)
    }

    /// The defense with this team on `slate_id`, or `None` when the slate has
    /// no such defense.
    pub fn defense(&self, slate_id: &SlateId, team: &TeamAbbr) -> Option<&SalariedPlayer> {
        self.salaried_players.get(slate_id)?.defenses.get(team)
    }

    /// The salaried row for a player or a defense, whichever the id names.
    pub fn salaried_player(
        &self,
        slate_id: &SlateId,
        value: &PlayerOrDefenseId,
    ) -> Option<&SalariedPlayer> {
        match value {
            PlayerOrDefenseId::Player(id) => self.player(slate_id, id),
            PlayerOrDefenseId::Defense(team) => self.defense(slate_id, team),
        }
    }

    pub fn salaried_players_for_position(
        &self,
        slate_id: &SlateId,
        pos: &DfsPositionSlotType,
    ) -> &[SalariedPlayer] {
        self.salaried_players
            .get(slate_id)
            .and_then(|slate| slate.by_slot.get(pos))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
