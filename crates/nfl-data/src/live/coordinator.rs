//! Polls the live slate's games while that slate is locked and has no
//! official stats, and stops otherwise.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use super::feed::LiveFeed;
use super::{LiveSources, Publisher, feed_slates, same_feed};
use crate::slates::{Slate, SlateId};
use nfl_model::{Game, LiveSlate};

const RECONCILE_INTERVAL: Duration = Duration::from_secs(20);
/// A restart this long after a slate's last kickoff leaves the slate alone.
const STARTUP_RECOVERY: ::time::Duration = ::time::Duration::hours(12);

struct Feed {
    slate: LiveSlate,
    handle: JoinHandle<()>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[derive(Default)]
struct Coordinator {
    slate: Option<SlateId>,
    feeds: Vec<Feed>,
}

pub(super) async fn run(publisher: Arc<Publisher>, sources: LiveSources) {
    let mut bases = publisher.subscribe_bases();
    let mut reconcile = tokio::time::interval(RECONCILE_INTERVAL);
    reconcile.set_missed_tick_behavior(MissedTickBehavior::Skip);
    reconcile.tick().await;
    let mut coordinator = Coordinator::default();
    loop {
        coordinator.reconcile(&publisher, &sources);
        tokio::select! {
            _ = reconcile.tick() => publisher.refresh_live(),
            changed = bases.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

impl Coordinator {
    fn reconcile(&mut self, publisher: &Arc<Publisher>, sources: &LiveSources) {
        let now = ::time::OffsetDateTime::now_utc();
        let snapshot = publisher.snapshot();
        let target = snapshot.current_slate().filter(|slate| {
            let games = snapshot.games_for_slate(&slate.id);
            slate.locked(now)
                && !snapshot.stats_available(&slate.id)
                && (self.slate == Some(slate.id) || recently_played(games, now))
        });
        if target.map(|slate| slate.id) != self.slate {
            self.feeds.clear();
            self.slate = target.map(|slate| slate.id);
        }
        let Some(slate) = target else {
            return;
        };
        if !publisher.start(slate.id) {
            return;
        }
        self.reconcile_feeds(
            publisher,
            sources,
            slate,
            snapshot.games_for_slate(&slate.id),
            now,
        );
    }

    fn reconcile_feeds(
        &mut self,
        publisher: &Arc<Publisher>,
        sources: &LiveSources,
        slate: &Slate,
        games: &[Game],
        now: ::time::OffsetDateTime,
    ) {
        let due = feed_slates(games)
            .into_iter()
            .filter(|feed| {
                feed.games
                    .iter()
                    .filter_map(|game| game.kickoff)
                    .min()
                    .is_some_and(|kickoff| kickoff <= now)
            })
            .collect::<Vec<_>>();
        self.feeds
            .retain(|feed| due.iter().any(|due| same_feed(due, &feed.slate)));
        for feed in due {
            if self
                .feeds
                .iter()
                .any(|running| same_feed(&running.slate, &feed))
            {
                continue;
            }
            let publisher = Arc::clone(publisher);
            let live_feed = LiveFeed::new(sources.clone(), feed.clone());
            let handle = tokio::spawn(live_feed.run(publisher, slate.id));
            self.feeds.push(Feed {
                slate: feed,
                handle,
            });
        }
    }
}

fn recently_played(games: &[Game], now: ::time::OffsetDateTime) -> bool {
    games
        .iter()
        .filter_map(Game::kickoff_eastern)
        .max()
        .is_some_and(|last| last >= now - STARTUP_RECOVERY)
}
