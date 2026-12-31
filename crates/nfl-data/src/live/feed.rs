//! Live scores. ESPN has the clock and the game score, and the stats in the regular season. In the playoffs, and while ESPN does not answer, the stats are Sleeper's.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use nfl_model::{LiveGame, LiveGamePhase, LiveGameSnapshot, LiveSlate};
use time::OffsetDateTime;

use super::compare::differences;
use super::{LiveSources, LiveUpdate, Publisher};
use crate::espn::ESPN_POLL_INTERVAL;
use crate::slates::SlateId;

/// A game's last stats can arrive after ESPN calls it final.
const LATE_STATS: time::Duration = time::Duration::minutes(5);
const FAILURES_BEFORE_SLEEPER: u32 = 3;
/// Sleeper is behind ESPN, and its cache can send an answer that is ten minutes old.
const COMPARE_AFTER: time::Duration = time::Duration::minutes(15);

pub(super) struct LiveFeed {
    sources: LiveSources,
    slate: LiveSlate,
    /// The last answer.
    games: Vec<LiveGameSnapshot>,
    final_since: HashMap<String, OffsetDateTime>,
    /// Failed requests since ESPN last answered.
    espn_failures: u32,
    /// Whether the last request was answered with ESPN's stats.
    stats_from_espn: bool,
    compared: bool,
}

impl LiveFeed {
    pub(super) fn new(sources: LiveSources, slate: LiveSlate) -> Self {
        Self {
            sources,
            slate,
            games: Vec::new(),
            final_since: HashMap::new(),
            espn_failures: 0,
            stats_from_espn: false,
            compared: false,
        }
    }

    /// One request answers for all the games, so they are polled together, until the official
    /// stats arrive.
    pub(super) async fn run(mut self, publisher: Arc<Publisher>, slate: SlateId) {
        loop {
            let answer = self.poll().await;
            let now = OffsetDateTime::now_utc();
            let updates = match answer {
                Ok(games) => {
                    for game in &games {
                        if game.phase == LiveGamePhase::Final {
                            self.final_since
                                .entry(game.game.game_id.clone())
                                .or_insert(now);
                        }
                    }
                    self.games = games;
                    self.games
                        .iter()
                        .map(|game| LiveUpdate::Game(Box::new(game.clone())))
                        .collect()
                }
                Err(error) => {
                    tracing::warn!(error = %error, "live poll failed");
                    vec![LiveUpdate::Failed]
                }
            };
            publisher.apply_updates(slate, &self.slate, updates);
            if self.is_ready_to_compare(now) {
                self.compared = true;
                self.compare(&publisher).await;
            }
            let interval = self.sources.espn.poll_interval();
            let wait = until_next_poll(&self.slate, &self.final_since, interval, now);
            tokio::time::sleep(wait).await;
        }
    }

    /// The games from the first source that can score them.
    async fn poll(&mut self) -> Result<Vec<LiveGameSnapshot>, reqwest::Error> {
        if !self.slate.games[0].season_week.postseason() {
            let answer = self.sources.espn.live_games(&self.slate).await;
            match &answer {
                Ok(_) => self.espn_failures = 0,
                Err(_) => self.espn_failures += 1,
            }
            if self.espn_failures < FAILURES_BEFORE_SLEEPER {
                self.stats_from_espn = answer.is_ok();
                return answer;
            }
        }
        self.stats_from_espn = false;
        self.sleeper_games().await
    }

    /// Sleeper's stats, with the clock and game score from ESPN when it answers.
    async fn sleeper_games(&self) -> Result<Vec<LiveGameSnapshot>, reqwest::Error> {
        let week = self.slate.games[0].season_week;
        let (games, stats) = tokio::join!(
            self.sources.espn.games_without_stats(&self.slate),
            self.sources.sleeper.week_stats(week)
        );
        let stats = stats?;
        let games = games.unwrap_or_else(|error| {
            tracing::warn!(error = %error, "live scores have no clock");
            self.games_without_clock()
        });
        Ok(games
            .into_iter()
            .map(|game| {
                let (players, defenses) = stats.game(&game.game).unzip();
                LiveGameSnapshot {
                    players,
                    defenses,
                    ..game
                }
            })
            .collect())
    }

    /// Whether every game has ESPN's final stats, and they have not been compared yet.
    fn is_ready_to_compare(&self, now: OffsetDateTime) -> bool {
        !self.compared
            && self.stats_from_espn
            && self.slate.games.iter().all(|game| {
                self.final_since
                    .get(&game.game_id)
                    .is_some_and(|since| now - *since >= COMPARE_AFTER)
            })
    }

    async fn compare(&self, publisher: &Publisher) {
        let week = self.slate.games[0].season_week;
        let stats = match self.sources.sleeper.week_stats(week).await {
            Ok(stats) => stats,
            Err(error) => {
                tracing::warn!(error = %error, "final scores not compared with Sleeper");
                return;
            }
        };
        let Some(identity) = publisher.snapshot().live_identity() else {
            return;
        };
        for espn in &self.games {
            let Some((players, defenses)) = stats.game(&espn.game) else {
                continue;
            };
            let sleeper = LiveGameSnapshot {
                players: Some(players),
                defenses: Some(defenses),
                ..espn.clone()
            };
            for difference in differences(&identity, espn, &sleeper) {
                tracing::warn!(
                    game = espn.game.game_id,
                    name = difference.name,
                    espn = difference.espn,
                    sleeper = difference.sleeper,
                    "ESPN and Sleeper give different points"
                );
            }
        }
    }

    fn games_without_clock(&self) -> Vec<LiveGameSnapshot> {
        let now = OffsetDateTime::now_utc();
        self.slate
            .games
            .iter()
            .map(|game| {
                let finished = self
                    .games
                    .iter()
                    .find(|known| known.game == *game && known.phase == LiveGamePhase::Final);
                if let Some(finished) = finished {
                    return LiveGameSnapshot {
                        observed_at: now,
                        ..finished.clone()
                    };
                }
                LiveGameSnapshot {
                    game: game.clone(),
                    observed_at: now,
                    phase: if game.kickoff.is_some_and(|kickoff| kickoff <= now) {
                        LiveGamePhase::InProgress
                    } else {
                        LiveGamePhase::Scheduled
                    },
                    period: None,
                    clock: None,
                    home_score: None,
                    away_score: None,
                    players: None,
                    ruled_out: None,
                    defenses: None,
                }
            })
            .collect()
    }
}

/// `interval` while a game that has kicked off can still get stats, and otherwise until the
/// next kickoff, but no longer than ESPN's usual interval.
fn until_next_poll(
    feed: &LiveSlate,
    final_since: &HashMap<String, OffsetDateTime>,
    interval: Duration,
    now: OffsetDateTime,
) -> Duration {
    let is_over = |game: &LiveGame| {
        final_since
            .get(&game.game_id)
            .is_some_and(|since| now - *since >= LATE_STATS)
    };
    feed.games
        .iter()
        .filter(|game| !is_over(game))
        .filter_map(|game| game.kickoff)
        .min()
        .map_or(ESPN_POLL_INTERVAL, |kickoff| {
            // A past kickoff has no unsigned duration.
            (kickoff - now).try_into().unwrap_or_default()
        })
        .clamp(interval, ESPN_POLL_INTERVAL)
}

#[cfg(test)]
mod tests {
    use nfl_fakes::{FakeEspn, FakeSleeper, LiveWeek};
    use nfl_model::Season;
    use time::macros::datetime;

    use super::*;
    use crate::espn::{EspnClient, EspnConfig};
    use crate::live::{feed_slates, live_game};
    use crate::sleeper::{SleeperClient, SleeperConfig};
    use crate::test::factories::game_at;
    use crate::test::test_support::{espn_config, sleeper_config};

    #[tokio::test]
    async fn sleeper_answers_from_the_third_failure_until_espn_is_back() {
        const ESPN: &str = "ESPN";
        const DELAYED: &str = "delayed";
        const SLEEPER: &str = "Sleeper";
        let live = LiveWeek::regular_season(Season(2026));
        let game = &live.current[0];
        let (espn, sleeper) = tokio::join!(FakeEspn::start(), FakeSleeper::start());
        espn.report(game, &[]);
        sleeper.report(game, &[]);
        let slate = feed_slates(std::slice::from_ref(game)).remove(0);
        let mut feed = LiveFeed::new(
            LiveSources {
                espn: EspnClient::new(espn_config(&espn)).unwrap(),
                sleeper: SleeperClient::new(sleeper_config(&sleeper)).unwrap(),
            },
            slate,
        );
        let mut poll = async || match feed.poll().await {
            Ok(_) if feed.stats_from_espn => ESPN,
            Ok(_) => SLEEPER,
            Err(_) => DELAYED,
        };

        assert_eq!(poll().await, ESPN);
        espn.stop_answering();
        for expected in [DELAYED, DELAYED, SLEEPER, SLEEPER] {
            assert_eq!(poll().await, expected);
        }
        espn.report(game, &[]);
        assert_eq!(poll().await, ESPN);
        espn.stop_answering();
        assert_eq!(poll().await, DELAYED);
    }

    #[test]
    fn stats_are_compared_once_after_every_game_has_settled() {
        const MINUTE: Duration = Duration::from_secs(60);
        let early = datetime!(2026-12-27 21:00 UTC);
        let late = early + 200 * MINUTE;
        let games = ["early", "late"].map(|id| game_at(id, 16, early));
        let mut feed = LiveFeed::new(
            LiveSources {
                espn: EspnClient::new(EspnConfig::default()).unwrap(),
                sleeper: SleeperClient::new(SleeperConfig::default()).unwrap(),
            },
            feed_slates(&games).remove(0),
        );
        feed.stats_from_espn = true;

        feed.final_since.insert("early".into(), early);
        assert!(!feed.is_ready_to_compare(late), "a game is not over");
        feed.final_since.insert("late".into(), late);
        assert!(!feed.is_ready_to_compare(late + 14 * MINUTE));
        assert!(feed.is_ready_to_compare(late + 15 * MINUTE));
        feed.compared = true;
        assert!(!feed.is_ready_to_compare(late + 45 * MINUTE));
    }

    #[test]
    fn espn_is_polled_quickly_only_while_stats_can_arrive() {
        const INTERVAL: Duration = Duration::from_secs(20);
        const MINUTE: Duration = Duration::from_secs(60);
        let one = datetime!(2026-12-27 18:00 UTC);
        let four = datetime!(2026-12-27 21:25 UTC);
        let games = [("early", one), ("late", four)]
            .map(|(id, kickoff)| live_game(&game_at(id, 16, kickoff)));
        let feed = LiveSlate {
            date: one.date(),
            games: games.to_vec(),
        };
        let early_final = one + 160 * MINUTE;
        let late_final = four + 190 * MINUTE;
        for (now, expected) in [
            (one + 90 * MINUTE, INTERVAL),
            (early_final + 4 * MINUTE, INTERVAL),
            (early_final + 5 * MINUTE, 30 * MINUTE),
            (four - 10 * MINUTE, 10 * MINUTE),
            (four + MINUTE, INTERVAL),
            (late_final + 4 * MINUTE, INTERVAL),
            (late_final + 5 * MINUTE, 30 * MINUTE),
        ] {
            let final_since = [("early", early_final), ("late", late_final)]
                .into_iter()
                .filter(|(_, at)| *at <= now)
                .map(|(id, at)| (id.to_owned(), at))
                .collect();
            assert_eq!(
                until_next_poll(&feed, &final_since, INTERVAL, now),
                expected,
                "at {now}"
            );
        }
    }
}
