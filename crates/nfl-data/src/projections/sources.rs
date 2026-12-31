//! Where projected points come from: ESPN and Sleeper in the regular season, and Tank01 in the
//! playoffs.

use std::sync::Mutex;
use std::time::Duration;

use nfl_model::{ProjectionReport, SeasonWeek};
use tank01_data::{IntervalPoller, LiveProviderError, Tank01Client};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::espn::{ESPN_POLL_INTERVAL, EspnClient};
use crate::sleeper::{SleeperClient, WeekStats};

/// Six hours, so that a free key's 1,000 requests a month are enough. A poll can come a little
/// early, so this is a minute less.
const TANK01_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60 - 60);

/// A failed week waits this long before an automatic retry, so the timer and
/// the poll that both fire at startup do not request it back to back.
const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub(crate) struct ProjectionSources {
    pub(crate) espn: EspnClient,
    pub(crate) sleeper: SleeperClient,
    pub(crate) tank01: Option<Tank01Client>,
}

/// What the sources of a week answered; `None` for one that did not.
pub(crate) struct WeekReports {
    pub(crate) season_week: SeasonWeek,
    /// ESPN's, or Tank01's in the playoffs.
    pub(crate) by_espn_id: Option<ProjectionReport>,
    pub(crate) sleeper: Option<WeekStats>,
}

impl ProjectionSources {
    pub(super) fn has_week(&self, week: SeasonWeek) -> bool {
        !week.postseason() || self.tank01.is_some()
    }

    pub(super) fn retry_after(week: SeasonWeek) -> Duration {
        if week.postseason() {
            TANK01_INTERVAL
        } else {
            RETRY_AFTER
        }
    }

    /// Fails when no source answers.
    pub(super) async fn weekly_projections(
        &self,
        week: SeasonWeek,
    ) -> Result<WeekReports, LiveProviderError> {
        if let Some(tank01) = self.tank01.as_ref().filter(|_| week.postseason()) {
            return Ok(WeekReports {
                season_week: week,
                by_espn_id: Some(tank01.weekly_projections(week).await?),
                sleeper: None,
            });
        }
        let (espn, sleeper) = tokio::join!(
            self.espn.weekly_projections(week),
            self.sleeper.week_projections(week)
        );
        if let Err(error) = &sleeper {
            tracing::warn!(error = %error, "no projections from Sleeper");
        }
        let by_espn_id = match espn {
            Err(error) if sleeper.is_ok() => {
                tracing::warn!(error = %error, "no projections from ESPN");
                None
            }
            espn => Some(espn?),
        };
        Ok(WeekReports {
            season_week: week,
            by_espn_id,
            sleeper: sleeper.ok(),
        })
    }

    /// Polls the week `week` names, and skips a tick while it names none.
    pub(super) fn poller(
        self,
        week: watch::Receiver<Option<SeasonWeek>>,
        reports: mpsc::UnboundedSender<Result<WeekReports, LiveProviderError>>,
    ) -> IntervalPoller<WeekReports> {
        let tank01_poll = Mutex::new(None);
        IntervalPoller::with_fetch("projections", ESPN_POLL_INTERVAL, reports, move || {
            let sources = self.clone();
            let week = week.borrow().filter(|week| {
                sources.has_week(*week)
                    && (!week.postseason()
                        || is_due(&mut tank01_poll.lock().unwrap(), *week, Instant::now()))
            });
            async move { Some(sources.weekly_projections(week?).await) }
        })
    }
}

/// Whether to ask Tank01 for `week` now, given the last poll of it, which this updates.
fn is_due(last: &mut Option<(SeasonWeek, Instant)>, week: SeasonWeek, now: Instant) -> bool {
    let due = last.is_none_or(|(asked, at)| asked != week || now - at >= TANK01_INTERVAL);
    if due {
        *last = Some((week, now));
    }
    due
}

#[cfg(test)]
mod tests {
    use nfl_model::{Season, Week};

    use super::*;

    #[test]
    fn tank01_is_asked_every_six_hours_and_at_once_for_another_week() {
        const HALF_HOUR: Duration = Duration::from_secs(30 * 60);
        let week = |number| SeasonWeek::new(Season(2026), Week(number)).unwrap();
        let start = Instant::now();
        let mut last = None;
        let polls: Vec<_> = (0..=24)
            .filter(|poll| is_due(&mut last, week(19), start + *poll * HALF_HOUR))
            .collect();
        assert_eq!(polls, [0, 12, 24]);
        assert!(is_due(&mut last, week(20), start + 25 * HALF_HOUR));
    }
}
