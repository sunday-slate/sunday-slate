pub(crate) mod candidates;
mod import;
mod link;
mod matcher;

pub(crate) use import::ImportOutcome;
pub(crate) use link::LinkOutcome;

use std::collections::{BTreeSet, HashMap};

use crate::salaries::matcher::{PlayerIndex, RosterIndex};
use crate::store::{PlayerLink, player_link};
use crate::{NflData, NflDataError};
use fanduel_data::{FanduelData, SalariedPlayer};
use nfl_model::{SeasonWeek, TeamAbbr};

/// One stored contest week and the source player IDs still needing a crosswalk.
pub(crate) struct SalaryWeekOverview {
    pub season_week: SeasonWeek,
    pub salary_count: usize,
    pub unmatched: Vec<SalariedPlayer>,
}

/// One stored contest week's source and unmatched-row counts.
pub(crate) struct WeeklySummary {
    pub(crate) season_week: SeasonWeek,
    pub(crate) salary_count: usize,
    pub(crate) unmatched_count: usize,
}

pub(crate) fn parse_fanduel_csv(
    fanduel: &FanduelData,
    season_week: SeasonWeek,
    csv_data: &[u8],
) -> Result<Vec<SalariedPlayer>, NflDataError> {
    fanduel
        .parse_fanduel_csv(season_week, csv_data)
        .map_err(NflDataError::Fanduel)
}

/// Persist typed FanDuel source rows. Callers republish the snapshot at
/// their workflow boundary, once the whole import is persisted.
pub(crate) async fn save_fanduel_salaries(
    fanduel: &FanduelData,
    salaries: &[SalariedPlayer],
) -> Result<(), NflDataError> {
    fanduel
        .save_salaried_players(salaries)
        .await
        .map_err(NflDataError::Fanduel)
}

pub(crate) async fn fanduel_weekly_summaries(
    fanduel: &FanduelData,
    matched_ids: &[u32],
) -> Result<Vec<WeeklySummary>, NflDataError> {
    let salary_counts = fanduel.weekly_salary_counts().await?;
    let unmatched_counts = fanduel.weekly_unmatched_counts(matched_ids).await?;

    let summaries = salary_counts
        .into_iter()
        .map(|(season_week, salary_count)| {
            let unmatched_count = unmatched_counts.get(&season_week).copied().unwrap_or(0);
            WeeklySummary {
                season_week,
                salary_count,
                unmatched_count,
            }
        })
        .collect();

    Ok(summaries)
}

/// Match the week's stored source rows and persist successful links in one
/// transaction, then fill the links' Sleeper and RotoWire ids. Precedence: persisted link > `PlayerIndex` > `RosterIndex`; no
/// match leaves the record unresolved.
async fn link_salary_week(
    nfl: &NflData,
    season_week: SeasonWeek,
    scheduled: &BTreeSet<(TeamAbbr, TeamAbbr)>,
) -> Result<(), NflDataError> {
    let mut source = nfl.fanduel.salaried_players_for(season_week).await?;
    // A stored game can move to another week later; its rows must not take a
    // link from a row that is still played.
    source.retain(|salary| {
        let matchup = &salary.game.matchup;
        scheduled.contains(&(matchup.away, matchup.home))
    });
    let players = nfl.nflverse.players().await?;
    let espn_by_gsis: HashMap<&str, &str> = players
        .iter()
        .filter_map(|player| Some((player.gsis_id.as_str(), player.espn_id.as_deref()?)))
        .collect();
    let player_index = PlayerIndex::build(&players);
    let teams: BTreeSet<_> = source
        .iter()
        .flat_map(|salary| [salary.game.matchup.away, salary.game.matchup.home])
        .collect();
    let mut roster_entries = Vec::new();
    for team in teams {
        roster_entries.extend(nfl.nflverse.weekly_roster(season_week, &team).await?);
    }
    let roster_index = RosterIndex::build(&roster_entries);
    let links = player_link::links(nfl.store.reader()).await?;

    let mut mapped = Vec::new();
    for salary in &source {
        let Some(player) = &salary.player else {
            continue;
        };
        let gsis_player_id = links.get(&player.id).cloned().or_else(|| {
            let name = format!("{} {}", player.first_name, player.last_name);
            player_index
                .match_one(&name, salary.team.as_str())
                .or_else(|| {
                    roster_index.match_one(&name, salary.team.as_str(), salary.position.into())
                })
        });
        if let Some(gsis_player_id) = gsis_player_id {
            mapped.push(PlayerLink {
                fd_player_id: player.id,
                espn_player_id: espn_by_gsis
                    .get(gsis_player_id.as_str())
                    .map(|espn| (*espn).to_owned()),
                gsis_player_id,
            });
        }
    }
    player_link::save_links(&nfl.store, &mapped).await?;
    nfl.store_missing_roster_ids().await?;
    Ok(())
}
