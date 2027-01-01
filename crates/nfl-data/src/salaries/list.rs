//! One week's salaries, whichever list they are from.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use fanduel_data::Matchup;
use nfl_model::{DfsPosition, SeasonWeek, TeamAbbr};

use crate::store::{Store, player_link};
use crate::{NflData, NflDataError};

#[derive(Debug, Clone)]
pub(crate) struct Salary {
    /// `None` for a defense.
    pub(crate) player: Option<ListedPlayer>,
    pub(crate) matchup: Matchup,
    pub(crate) team: TeamAbbr,
    pub(crate) position: DfsPosition,
    pub(crate) salary: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct ListedPlayer {
    pub(crate) id: ListedId,
    pub(crate) name: String,
}

/// A player's ID in the list their salary is from. Admin URLs have it as text: `123` for a
/// FanDuel ID and `espn-123` for an ESPN ID.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) enum ListedId {
    Fanduel(u32),
    Espn(String),
}

impl fmt::Display for ListedId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fanduel(id) => write!(f, "{id}"),
            Self::Espn(id) => write!(f, "espn-{id}"),
        }
    }
}

impl TryFrom<String> for ListedId {
    type Error = std::num::ParseIntError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        match text.strip_prefix("espn-") {
            Some(id) => Ok(Self::Espn(id.to_owned())),
            None => text.parse().map(Self::Fanduel),
        }
    }
}

impl From<fanduel_data::SalariedPlayer> for Salary {
    fn from(row: fanduel_data::SalariedPlayer) -> Self {
        Self {
            player: row.player.map(|player| ListedPlayer {
                id: ListedId::Fanduel(player.id),
                name: format!("{} {}", player.first_name, player.last_name),
            }),
            matchup: row.game.matchup,
            team: row.team,
            position: row.position,
            salary: row.salary,
        }
    }
}

/// The GSIS id of every player with a saved match, by the ID each list has for them.
pub(crate) struct SavedMatches {
    fanduel: HashMap<u32, String>,
    espn: HashMap<String, String>,
}

impl SavedMatches {
    pub(crate) async fn load(store: &Store) -> Result<Self, NflDataError> {
        Ok(Self {
            fanduel: player_link::links(store.reader()).await?,
            espn: player_link::links_by_espn(store.reader()).await?,
        })
    }

    pub(crate) fn gsis_id(&self, id: &ListedId) -> Option<&String> {
        match id {
            ListedId::Fanduel(id) => self.fanduel.get(id),
            ListedId::Espn(id) => self.espn.get(id),
        }
    }

    /// The GSIS ids that already have an ID of the same kind as `id`.
    pub(crate) fn taken(&self, id: &ListedId) -> Vec<String> {
        match id {
            ListedId::Fanduel(_) => self.fanduel.values().cloned().collect(),
            ListedId::Espn(_) => self.espn.values().cloned().collect(),
        }
    }

    pub(crate) fn unmatched<'a>(
        &self,
        salaries: &'a [Salary],
    ) -> impl Iterator<Item = (&'a ListedPlayer, &'a Salary)> {
        salaries
            .iter()
            .filter_map(|salary| Some((salary.player.as_ref()?, salary)))
            .filter(|(player, _)| self.gsis_id(&player.id).is_none())
    }
}

impl NflData {
    /// The configured season's weeks with salaries.
    pub(crate) async fn salaried_weeks(&self) -> Result<BTreeSet<SeasonWeek>, NflDataError> {
        Ok(self
            .fanduel
            .weeks()
            .await?
            .into_iter()
            .filter(|week| week.season == self.season)
            .collect())
    }

    pub(crate) async fn week_salaries(
        &self,
        season_week: SeasonWeek,
    ) -> Result<Vec<Salary>, NflDataError> {
        let uploaded = self.fanduel.salaried_players_for(season_week).await?;
        Ok(uploaded.into_iter().map(Salary::from).collect())
    }
}
