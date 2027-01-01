use std::collections::BTreeSet;

use fanduel_data::SalariedPlayer;

use super::{link_salaries, save_fanduel_salaries};
use crate::{NflData, NflDataError};
use nfl_model::{SeasonWeek, TeamAbbr};

#[derive(Debug)]
pub(crate) enum ImportOutcome {
    Complete,
    LinkingFailed,
    PublicationFailed,
    UnscheduledGame,
}

impl NflData {
    pub(crate) async fn import_salaries(
        &self,
        season_week: SeasonWeek,
        salaries: &[SalariedPlayer],
    ) -> Result<ImportOutcome, NflDataError> {
        let scheduled: BTreeSet<_> = crate::nflverse::games(&self.nflverse, season_week.season)
            .await?
            .into_iter()
            .filter(|game| game.season_week == season_week)
            .map(|game| (game.away_team, game.home_team))
            .collect();
        if !salaries
            .iter()
            .all(|salary| scheduled.contains(&(salary.game.matchup.away, salary.game.matchup.home)))
        {
            return Ok(ImportOutcome::UnscheduledGame);
        }
        save_fanduel_salaries(&self.fanduel, salaries).await?;

        let linked = self.link_uploaded_week(season_week, &scheduled).await;
        // Saved salaries are published even when their linking failed.
        let published = self.reconcile_slates_and_rebuild().await;

        let outcome = if let Err(error) = linked {
            tracing::error!(error = %error, "linking imported salaries failed");
            ImportOutcome::LinkingFailed
        } else if published.is_err() {
            ImportOutcome::PublicationFailed
        } else {
            ImportOutcome::Complete
        };
        tracing::info!(
            season = season_week.season.0,
            week = season_week.week.0,
            salary_count = salaries.len(),
            outcome = ?outcome,
            "salary import processed"
        );
        Ok(outcome)
    }

    async fn link_uploaded_week(
        &self,
        season_week: SeasonWeek,
        scheduled: &BTreeSet<(TeamAbbr, TeamAbbr)>,
    ) -> Result<(), NflDataError> {
        let mut salaries = self.week_salaries(season_week).await?;
        // A stored game can move to another week later; its rows must not take a
        // link from a row that is still played.
        salaries.retain(|salary| scheduled.contains(&(salary.matchup.away, salary.matchup.home)));
        link_salaries(self, season_week, &salaries).await
    }
}
