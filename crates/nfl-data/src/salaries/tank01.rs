//! Loads FanDuel salaries from Tank01, once a day.

use nfl_model::{Game, SeasonWeek, nfl_week_monday, to_eastern};
use tank01_data::Tank01Client;
use time::{Date, Duration, OffsetDateTime, Weekday};

use super::list::matchups;
use super::{Salary, link_salaries};
use crate::{NflData, NflDataError, salaried_players, slates};

impl NflData {
    /// Load today's list, unless it is loaded already or the previous week has no official
    /// stats yet. Live scoring follows the latest week with salaries, so a list must not come
    /// before them. Earlier weeks without a list follow.
    pub(crate) async fn load_tank01_salaries(
        &self,
        now: OffsetDateTime,
    ) -> Result<(), NflDataError> {
        let Some(tank01) = &self.tank01 else {
            return Ok(());
        };
        let today = to_eastern(now).date();
        // These days' lists can have prices from other FanDuel contests.
        if matches!(today.weekday(), Weekday::Sunday | Weekday::Monday) {
            return Ok(());
        }
        let games = self.season_games(self.season).await?;
        let Some(season_week) = SeasonWeek::for_season(self.season)
            .find(|week| slates::opening_monday(*week, &games) == Some(nfl_week_monday(today)))
        else {
            return Ok(());
        };
        let due = match self.tank01_data.last_loaded_at(season_week).await? {
            Some(at) => to_eastern(at).date() != today,
            None => self.previous_week_has_stats(season_week, &games).await?,
        };
        if !due {
            return Ok(());
        }

        let loaded = self
            .load_list(tank01, season_week, today, &games, now)
            .await;
        *self
            .failed_salary_week
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = loaded.is_err().then_some(season_week);
        if !loaded? {
            return Ok(());
        }
        let earlier_weeks = self
            .load_earlier_weeks(tank01, season_week, &games, now)
            .await;
        // A failed rebuild is logged there, and the next sync repeats it.
        drop(self.reconcile_slates_and_rebuild().await);
        earlier_weeks
    }

    /// The week whose last load from Tank01 failed.
    pub(crate) fn failed_salary_week(&self) -> Option<SeasonWeek> {
        *self
            .failed_salary_week
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Runs only after the day's load, so a week Tank01 has no list for costs one request a day.
    async fn load_earlier_weeks(
        &self,
        tank01: &Tank01Client,
        current: SeasonWeek,
        games: &[Game],
        now: OffsetDateTime,
    ) -> Result<(), NflDataError> {
        let loaded = self.tank01_data.weeks().await?;
        for season_week in SeasonWeek::for_season(self.season)
            .filter(|week| *week < current && !loaded.contains(week))
        {
            if let Some(monday) = slates::opening_monday(season_week, games) {
                let saturday = monday + Duration::days(5);
                self.load_list(tank01, season_week, saturday, games, now)
                    .await?;
            }
        }
        Ok(())
    }

    /// Store the list Tank01 took on `date`. False if it has none.
    async fn load_list(
        &self,
        tank01: &Tank01Client,
        season_week: SeasonWeek,
        date: Date,
        games: &[Game],
        now: OffsetDateTime,
    ) -> Result<bool, NflDataError> {
        let list = tank01.fanduel_salaries(date).await?;
        if list.is_empty() {
            tracing::info!(%date, "Tank01 has no salaries for this day");
            return Ok(false);
        }
        let matchups = matchups(season_week, games);
        let salaries: Vec<Salary> = list
            .iter()
            .filter_map(|row| Salary::from_tank01(row, &matchups))
            .collect();
        link_salaries(self, season_week, &salaries).await?;
        self.tank01_data
            .save_salaries(season_week, &list, now)
            .await?;
        tracing::info!(
            season = season_week.season.0,
            week = season_week.week.0,
            salary_count = salaries.len(),
            "salaries loaded from Tank01"
        );
        Ok(true)
    }

    async fn previous_week_has_stats(
        &self,
        season_week: SeasonWeek,
        games: &[Game],
    ) -> Result<bool, NflDataError> {
        let Some(previous) = games
            .iter()
            .map(|game| game.season_week)
            .filter(|week| *week < season_week)
            .max()
        else {
            return Ok(true);
        };
        let games: Vec<Game> = games
            .iter()
            .filter(|game| game.season_week == previous)
            .cloned()
            .collect();
        salaried_players::has_official_stats(self, previous, &games).await
    }
}
