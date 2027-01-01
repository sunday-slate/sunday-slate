use crate::salaried_players::{SalariedPlayer, ScoredStats, WeeklyStats};
use crate::salaries::{Salary, SavedMatches};
use crate::slates::{Slate, SlateId};
use crate::{NflData, NflDataError, PlayerIdentity, scoring};
use fanduel_data::Matchup;
use nfl_model::{
    DfsPosition, DfsPositionSlotType, Game, NflPlayerId, PlayerWeekStats, SeasonWeek, TeamAbbr,
    TeamWeekStats,
};
use std::collections::{HashMap, HashSet};
use std::iter;
use std::sync::Arc;

/// Salaried players for one slate, keyed by the roster slots they can fill.
pub(crate) type SalariedPlayersBySlot = HashMap<DfsPositionSlotType, Vec<SalariedPlayer>>;

/// Returns salary buckets and slate IDs with player and team stats for each matchup.
pub(crate) async fn build_salaried_players(
    nfl: &NflData,
    slates: &[Slate],
    games: &HashMap<SlateId, Vec<Game>>,
) -> Result<(HashMap<SlateId, SalariedPlayersBySlot>, HashSet<SlateId>), NflDataError> {
    let weeks: HashSet<SeasonWeek> = slates.iter().map(|slate| slate.season_week).collect();
    let salaries_by_week = salaries_by_week(nfl, weeks).await?;
    let facts = PlayerFacts::load(nfl, &salaries_by_week).await?;
    let weekly = weekly_inputs(nfl, &salaries_by_week).await?;

    let mut by_slate = HashMap::new();
    let mut available = HashSet::new();
    for slate in slates {
        let games = games.get(&slate.id).map_or(&[][..], Vec::as_slice);
        let players = slate_salaried_players(slate, games, &salaries_by_week, &weekly, &facts);
        if !players.is_empty()
            && let Some(inputs) = weekly.get(&slate.season_week)
            && stats_available(inputs, games)
        {
            available.insert(slate.id);
        }
        by_slate.insert(slate.id, players);
    }
    Ok((by_slate, available))
}

struct WeeklyInputs {
    players: HashMap<NflPlayerId, PlayerWeekStats>,
    defenses: HashMap<TeamAbbr, TeamWeekStats>,
    player_matchups: HashSet<(TeamAbbr, TeamAbbr)>,
    team_games: HashSet<(String, TeamAbbr)>,
}

impl WeeklyInputs {
    async fn load(nfl: &NflData, week: SeasonWeek) -> Result<Self, NflDataError> {
        let players = nfl.player_week_stats(week).await?;
        let teams = nfl.team_week_stats(week).await?;
        Ok(Self::new(week, players, teams))
    }

    /// Rows from other weeks are left out.
    fn new(week: SeasonWeek, players: Vec<PlayerWeekStats>, teams: Vec<TeamWeekStats>) -> Self {
        let players: HashMap<NflPlayerId, PlayerWeekStats> = players
            .into_iter()
            .filter(|row| row.season_week == week)
            .map(|row| (NflPlayerId(row.gsis_id.clone()), row))
            .collect();
        let player_matchups = players
            .values()
            .filter_map(|row| Some((row.team, row.opponent?)))
            .collect();
        let teams: Vec<TeamWeekStats> = teams
            .into_iter()
            .filter(|row| row.season_week == week)
            .collect();
        let team_games = teams
            .iter()
            .map(|row| (row.game_id.clone(), row.team))
            .collect();
        let defenses = teams.into_iter().map(|row| (row.team, row)).collect();
        Self {
            players,
            defenses,
            player_matchups,
            team_games,
        }
    }
}

async fn weekly_inputs(
    nfl: &NflData,
    salaries_by_week: &HashMap<SeasonWeek, Vec<Salary>>,
) -> Result<HashMap<SeasonWeek, WeeklyInputs>, NflDataError> {
    let mut by_week = HashMap::new();
    for week in salaries_by_week
        .iter()
        .filter(|(_, salaries)| !salaries.is_empty())
        .map(|(week, _)| *week)
    {
        by_week.insert(week, WeeklyInputs::load(nfl, week).await?);
    }
    Ok(by_week)
}

/// Whether nflverse has both teams' stats from each of these games of `week`.
pub(crate) async fn has_official_stats(
    nfl: &NflData,
    week: SeasonWeek,
    games: &[Game],
) -> Result<bool, NflDataError> {
    let inputs = WeeklyInputs::load(nfl, week).await?;
    Ok(stats_available(&inputs, games))
}

fn stats_available(inputs: &WeeklyInputs, games: &[Game]) -> bool {
    !games.is_empty()
        && games.iter().all(|game| {
            let home = game.home_team;
            let away = game.away_team;
            inputs.player_matchups.contains(&(home, away))
                && inputs.player_matchups.contains(&(away, home))
                && [home, away]
                    .into_iter()
                    .all(|team| inputs.team_games.contains(&(game.game_id.clone(), team)))
        })
}

/// One salary read per week, shared by every slate in that week.
async fn salaries_by_week(
    nfl: &NflData,
    weeks: HashSet<SeasonWeek>,
) -> Result<HashMap<SeasonWeek, Vec<Salary>>, NflDataError> {
    let mut by_week = HashMap::new();
    for week in weeks {
        by_week.insert(week, nfl.week_salaries(week).await?);
    }
    Ok(by_week)
}

/// Every salaried player inside `slate`'s games, bucketed by the slots they
/// fill. A slate whose week has no salaries, or that matches no games, gets an
/// empty entry.
fn slate_salaried_players(
    slate: &Slate,
    games: &[Game],
    salaries_by_week: &HashMap<SeasonWeek, Vec<Salary>>,
    weekly: &HashMap<SeasonWeek, WeeklyInputs>,
    facts: &PlayerFacts,
) -> SalariedPlayersBySlot {
    let Some(salaries) = salaries_by_week
        .get(&slate.season_week)
        .filter(|salaries| !salaries.is_empty())
    else {
        return SalariedPlayersBySlot::new();
    };
    let Some(inputs) = weekly.get(&slate.season_week) else {
        return SalariedPlayersBySlot::new();
    };

    // remove any players not in the slate
    let games = by_matchup(games);

    // every week with salaries got an averages pass in `PlayerFacts::load`
    let averages = &facts.averages_by_week[&slate.season_week];
    let players: Vec<SalariedPlayer> = salaries
        .iter()
        .filter_map(|salary| {
            let game = games.get(&salary.matchup)?;
            let mut player = facts.salaried_player(salary, averages, game)?;
            player.scored_stats = match &player.id {
                Some(id) => inputs.players.get(id).map(|row| ScoredStats {
                    stats: WeeklyStats::Player(row.clone()),
                    score: scoring::score_player(row),
                }),
                None => inputs.defenses.get(&player.team).map(|row| ScoredStats {
                    stats: WeeklyStats::Defense(row.clone()),
                    score: scoring::score_defense(row),
                }),
            };
            Some(player)
        })
        .collect();

    by_slot(&players)
}

/// Bucket players by the slots they can fill, leaving out the empty buckets.
/// Each bucket is ordered salary-descending for display.
fn by_slot(players: &[SalariedPlayer]) -> SalariedPlayersBySlot {
    let slots: HashSet<DfsPositionSlotType> = players
        .iter()
        .flat_map(|player| slots_for(player.position))
        .collect();

    slots
        .into_iter()
        .filter_map(|slot| {
            let mut fillable: Vec<SalariedPlayer> = players
                .iter()
                .filter(|player| slot.allows(player.position))
                .cloned()
                .collect();
            fillable.sort_by(|a, b| b.salary.cmp(&a.salary).then_with(|| a.name.cmp(&b.name)));
            (!fillable.is_empty()).then_some((slot, fillable))
        })
        .collect()
}

/// The slots a player at `position` can fill: its own position, plus flex when
/// the position is eligible.
fn slots_for(position: DfsPosition) -> impl Iterator<Item = DfsPositionSlotType> {
    let flex = DfsPositionSlotType::Flex
        .allows(position)
        .then_some(DfsPositionSlotType::Flex);
    iter::once(DfsPositionSlotType::Position(position)).chain(flex)
}

/// The lookups every slate needs: listed ids to NFL ids, NFL ids to display
/// facts, and the week's season-to-date averages.
struct PlayerFacts {
    matches: SavedMatches,
    identities: HashMap<NflPlayerId, PlayerIdentity>,
    averages_by_week: HashMap<SeasonWeek, scoring::SeasonAverages>,
}

impl PlayerFacts {
    /// Resolve every salary in `salaries_by_week` through persisted links and
    /// nflverse identities, then take one averages pass per week.
    async fn load(
        nfl: &NflData,
        salaries_by_week: &HashMap<SeasonWeek, Vec<Salary>>,
    ) -> Result<Self, NflDataError> {
        let matches = SavedMatches::load(&nfl.store).await?;
        let gsis_ids = |salaries: &[Salary]| {
            salaries
                .iter()
                .filter_map(|salary| matches.gsis_id(&salary.player.as_ref()?.id).cloned())
                .collect::<Vec<String>>()
        };

        let listed: HashSet<NflPlayerId> = salaries_by_week
            .values()
            .flat_map(|salaries| gsis_ids(salaries))
            .map(NflPlayerId)
            .collect();
        let identities = nfl
            .identify(&listed.into_iter().collect::<Vec<_>>())
            .await?;

        // averages are week-scoped, so one pass per week covers all of its slates
        let mut averages_by_week = HashMap::new();
        for (week, salaries) in salaries_by_week
            .iter()
            .filter(|(_, salaries)| !salaries.is_empty())
        {
            let averages = scoring::season_averages(nfl, *week, &gsis_ids(salaries)).await?;
            averages_by_week.insert(*week, averages);
        }

        Ok(Self {
            matches,
            identities,
            averages_by_week,
        })
    }

    /// One FanDuel entry with its identity and averages, or `None` when it
    /// cannot be resolved the way `for_position` resolves it.
    fn salaried_player(
        &self,
        salary: &Salary,
        averages: &scoring::SeasonAverages,
        game: &Arc<Game>,
    ) -> Option<SalariedPlayer> {
        // a DST entry has no player: its points come from the team's
        // defensive line, keyed by team rather than gsis id
        if salary.position.is_defense() {
            let (games_played, fppg) = averages
                .dsts
                .get(&salary.team)
                .map(|ppg| (ppg.games_played, ppg.avg_points))
                .unwrap_or_default();

            return Some(SalariedPlayer {
                id: None,
                game: Arc::clone(game),
                name: format!("{} DST", salary.team),
                position: salary.position,
                team: salary.team,
                salary: salary.salary,
                games_played,
                fppg,
                injury: None,
                projected_points: None,
                projected_points_allowed: None,
                scored_stats: None,
            });
        }

        let player = salary.player.as_ref()?;
        let nfl_player_id = NflPlayerId(self.matches.gsis_id(&player.id)?.clone());
        let identity = self.identities.get(&nfl_player_id)?;
        let (games_played, fppg) = averages
            .players
            .get(&nfl_player_id)
            .map(|ppg| (ppg.games_played, ppg.avg_points))
            .unwrap_or_default();

        Some(SalariedPlayer {
            id: Some(nfl_player_id),
            game: Arc::clone(game),
            name: identity.name.clone(),
            position: salary.position,
            team: salary.team,
            salary: salary.salary,
            games_played,
            fppg,
            injury: None,
            projected_points: None,
            projected_points_allowed: None,
            scored_stats: None,
        })
    }
}

fn by_matchup(games: &[Game]) -> HashMap<Matchup, Arc<Game>> {
    games
        .iter()
        .map(|game| {
            let matchup = Matchup {
                away: game.away_team,
                home: game.home_team,
            };
            (matchup, Arc::new(game.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::test::factories::{buf_player_stats, game_at, player_stats, team_stats};
    use nfl_model::{Season, Week};

    #[test]
    fn stats_are_available_once_both_teams_have_rows_from_the_slates_game() {
        let week = SeasonWeek {
            season: Season(2026),
            week: Week(5),
        };
        let game = Game {
            season_week: week,
            ..game_at("2026_05_BUF_KC", 5, datetime!(2026-10-04 17:00 UTC))
        };
        let available = |players: &[PlayerWeekStats], teams: &[TeamWeekStats]| {
            let inputs = WeeklyInputs::new(week, players.to_vec(), teams.to_vec());
            stats_available(&inputs, std::slice::from_ref(&game))
        };
        let players = [player_stats("00-KC", 5), buf_player_stats(5)];
        let teams = [
            team_stats(TeamAbbr::KC, TeamAbbr::BUF, 5),
            team_stats(TeamAbbr::BUF, TeamAbbr::KC, 5),
        ];
        assert!(available(&players, &teams));

        assert!(!available(&players[..1], &teams), "one team's players");
        assert!(!available(&players, &teams[..1]), "one team's defense");
        let another_game = teams.clone().map(|row| TeamWeekStats {
            game_id: "another-game".into(),
            ..row
        });
        assert!(!available(&players, &another_game));
        let last_season = teams.map(|row| TeamWeekStats {
            season_week: SeasonWeek {
                season: Season(2025),
                ..week
            },
            ..row
        });
        assert!(!available(&players, &last_season), "with the same game ids");
    }
}
