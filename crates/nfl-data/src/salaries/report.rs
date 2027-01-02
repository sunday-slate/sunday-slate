//! What the admin page for a week says about its salaries.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use nfl_model::{NflPlayerId, PlayerOrDefenseId, SeasonWeek};
use time::OffsetDateTime;

use super::list::{Salary, SavedMatches};
use crate::{NflData, NflDataError};

pub(crate) struct WeekReport {
    /// The ones in use.
    pub(crate) salaries: Vec<Salary>,
    /// `None` without salaries.
    pub(crate) source: Option<SalarySource>,
}

pub(crate) enum SalarySource {
    Upload {
        /// `None` for an upload from before this was stored.
        uploaded_at: Option<OffsetDateTime>,
        /// `None` without a list from Tank01 to compare with.
        comparison: Option<Comparison>,
    },
    Tank01 {
        first_loaded_at: OffsetDateTime,
        last_loaded_at: OffsetDateTime,
        changes: Vec<Change>,
        added: Vec<Salary>,
    },
}

/// Where a FanDuel upload and Tank01's latest salaries disagree.
pub(crate) struct Comparison {
    pub(crate) changes: Vec<Change>,
    pub(crate) in_one_list: Vec<InOneList>,
}

/// A salary that is not the same in Tank01's latest list.
pub(crate) struct Change {
    /// With the salary in use.
    pub(crate) listed: Salary,
    pub(crate) latest_salary: u32,
}

pub(crate) struct InOneList {
    pub(crate) listed: Salary,
    /// Whether that list is the upload.
    pub(crate) uploaded: bool,
}

impl Change {
    pub(crate) fn difference(&self) -> i32 {
        self.latest_salary.cast_signed() - self.listed.salary.cast_signed()
    }
}

impl NflData {
    pub(crate) async fn week_report(
        &self,
        season_week: SeasonWeek,
        matches: &SavedMatches,
    ) -> Result<WeekReport, NflDataError> {
        let uploaded = self.uploaded_salaries(season_week).await?;
        let tank01 = self.tank01_salaries(season_week).await?;
        if !uploaded.is_empty() {
            let tank01: Vec<Salary> = tank01
                .into_iter()
                .map(|row| Salary {
                    salary: row.latest_salary,
                    ..row.listed
                })
                .collect();
            return Ok(WeekReport {
                source: Some(SalarySource::Upload {
                    uploaded_at: self.fanduel.uploaded_at(season_week).await?,
                    comparison: (!tank01.is_empty()).then(|| compare(&uploaded, tank01, matches)),
                }),
                salaries: uploaded,
            });
        }

        let first_loaded_at = tank01.iter().map(|row| row.added_at).min();
        let last_loaded_at = self.tank01_data.last_loaded_at(season_week).await?;
        let source =
            first_loaded_at
                .zip(last_loaded_at)
                .map(|(first_loaded_at, last_loaded_at)| SalarySource::Tank01 {
                    first_loaded_at,
                    last_loaded_at,
                    changes: biggest_first(
                        tank01
                            .iter()
                            .filter(|row| row.latest_salary != row.listed.salary)
                            .map(|row| Change {
                                listed: row.listed.clone(),
                                latest_salary: row.latest_salary,
                            })
                            .collect(),
                    ),
                    added: tank01
                        .iter()
                        .filter(|row| row.added_at > first_loaded_at)
                        .map(|row| row.listed.clone())
                        .collect(),
                });
        Ok(WeekReport {
            salaries: tank01.into_iter().map(|row| row.listed).collect(),
            source,
        })
    }
}

/// Players and defenses that only Tank01 has are left out if the upload does not have their game.
fn compare(uploaded: &[Salary], tank01: Vec<Salary>, matches: &SavedMatches) -> Comparison {
    let uploaded_games: HashSet<_> = uploaded.iter().map(|salary| &salary.matchup).collect();
    let mut only_tank01 = Vec::new();
    let mut by_subject = HashMap::new();
    for salary in tank01 {
        match subject(&salary, matches) {
            Some(subject) => {
                by_subject.insert(subject, salary);
            }
            None => only_tank01.push(salary),
        }
    }
    let mut changes = Vec::new();
    let mut in_one_list = Vec::new();
    for salary in uploaded {
        let listed = salary.clone();
        match subject(salary, matches).and_then(|subject| by_subject.remove(&subject)) {
            Some(other) if other.salary != salary.salary => changes.push(Change {
                listed,
                latest_salary: other.salary,
            }),
            Some(_) => {}
            None => in_one_list.push(InOneList {
                listed,
                uploaded: true,
            }),
        }
    }
    only_tank01.extend(by_subject.into_values());
    in_one_list.extend(
        only_tank01
            .into_iter()
            .filter(|salary| uploaded_games.contains(&salary.matchup))
            .map(|listed| InOneList {
                listed,
                uploaded: false,
            }),
    );
    in_one_list.sort_by_key(|row| (Reverse(row.listed.salary), row.listed.name()));
    Comparison {
        changes: biggest_first(changes),
        in_one_list,
    }
}

fn biggest_first(mut changes: Vec<Change>) -> Vec<Change> {
    changes.sort_by_key(|change| {
        (
            Reverse(change.difference().abs()),
            Reverse(change.listed.salary),
            change.listed.name(),
        )
    });
    changes
}

/// `None` for an unmatched player.
fn subject(salary: &Salary, matches: &SavedMatches) -> Option<PlayerOrDefenseId> {
    match &salary.player {
        Some(player) => {
            let gsis_id = matches.gsis_id(&player.id)?;
            Some(PlayerOrDefenseId::Player(NflPlayerId(gsis_id.clone())))
        }
        None => Some(PlayerOrDefenseId::Defense(salary.team)),
    }
}
