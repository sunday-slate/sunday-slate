pub(crate) mod candidates;
mod import;
mod link;
mod list;
mod matcher;
mod report;
mod tank01;

pub(crate) use import::ImportOutcome;
pub(crate) use link::LinkOutcome;
pub(crate) use list::{ListedId, ListedPlayer, Salary, SavedMatches};
pub(crate) use report::SalarySource;

use std::collections::{BTreeSet, HashMap};

use crate::salaries::matcher::{PlayerIndex, RosterIndex};
use crate::store::{PlayerLink, player_link};
use crate::{NflData, NflDataError};
use fanduel_data::{FanduelData, SalariedPlayer};
use nfl_model::SeasonWeek;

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

/// Match a week's players and persist successful links in one transaction, then fill the links'
/// Sleeper and RotoWire ids. Precedence: persisted link > ESPN id > `PlayerIndex` >
/// `RosterIndex`; no match leaves the player unresolved.
async fn link_salaries(
    nfl: &NflData,
    season_week: SeasonWeek,
    salaries: &[Salary],
) -> Result<(), NflDataError> {
    let players = nfl.nflverse.players().await?;
    let espn_by_gsis: HashMap<&str, &str> = players
        .iter()
        .filter_map(|player| Some((player.gsis_id.as_str(), player.espn_id.as_deref()?)))
        .collect();
    let gsis_by_espn: HashMap<&str, &str> = espn_by_gsis
        .iter()
        .map(|(gsis_id, espn_id)| (*espn_id, *gsis_id))
        .collect();
    let player_index = PlayerIndex::build(&players);
    let teams: BTreeSet<_> = salaries
        .iter()
        .flat_map(|salary| [salary.matchup.away, salary.matchup.home])
        .collect();
    let mut roster_entries = Vec::new();
    for team in teams {
        roster_entries.extend(nfl.nflverse.weekly_roster(season_week, &team).await?);
    }
    let roster_index = RosterIndex::build(&roster_entries);
    let saved = SavedMatches::load(&nfl.store).await?;

    let mut mapped = Vec::new();
    for salary in salaries {
        let Some(player) = &salary.player else {
            continue;
        };
        let gsis_player_id = saved
            .gsis_id(&player.id)
            .cloned()
            .or_else(|| match &player.id {
                ListedId::Espn(id) => gsis_by_espn.get(id.as_str()).map(|id| (*id).to_owned()),
                ListedId::Fanduel(_) => None,
            })
            .or_else(|| player_index.match_one(&player.name, salary.team.as_str()))
            .or_else(|| {
                roster_index.match_one(&player.name, salary.team.as_str(), salary.position.into())
            });
        if let Some(gsis_player_id) = gsis_player_id {
            let espn_id = espn_by_gsis.get(gsis_player_id.as_str()).copied();
            mapped.push(player_link(&player.id, gsis_player_id, espn_id));
        }
    }
    player_link::save_links(&nfl.store, &mapped).await?;
    nfl.store_missing_roster_ids().await?;
    Ok(())
}

/// `espn_player_id` is nflverse's, for a player whose list has none.
fn player_link(id: &ListedId, gsis_player_id: String, espn_player_id: Option<&str>) -> PlayerLink {
    let (fd_player_id, espn_player_id) = match id {
        ListedId::Fanduel(id) => (Some(*id), espn_player_id),
        ListedId::Espn(id) => (None, Some(id.as_str())),
    };
    PlayerLink {
        fd_player_id,
        gsis_player_id,
        espn_player_id: espn_player_id.map(str::to_owned),
    }
}
