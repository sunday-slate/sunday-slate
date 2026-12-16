//! Polls the live slate's games while that slate is locked and has no
//! official stats, and stops otherwise. The live slate is the current slate,
//! or with the dev feed the latest slate its clock has seen kick off.

use std::sync::Arc;
use std::time::Duration;

use tank01_data::{PollEvent, PollerError, SlatePoller};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use super::{Publisher, feed_slates, same_feed};
use crate::slates::{Slate, SlateId};
use crate::{Game, LiveScoreProvider, LiveSlate};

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
    /// Feeds that ran to completion or failed; neither restarts.
    finished: Vec<LiveSlate>,
}

pub(super) async fn run<P>(publisher: Arc<Publisher>, provider: P, poll_interval: Option<Duration>)
where
    P: LiveScoreProvider + Clone + 'static,
{
    let mut bases = publisher.subscribe_bases();
    let mut reconcile = tokio::time::interval(RECONCILE_INTERVAL);
    reconcile.set_missed_tick_behavior(MissedTickBehavior::Skip);
    reconcile.tick().await;
    let mut coordinator = Coordinator::default();
    loop {
        coordinator.reconcile(&publisher, &provider, poll_interval);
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
    fn reconcile<P>(
        &mut self,
        publisher: &Arc<Publisher>,
        provider: &P,
        poll_interval: Option<Duration>,
    ) where
        P: LiveScoreProvider + Clone + 'static,
    {
        let now = publisher.now();
        let snapshot = publisher.snapshot();
        let target = snapshot.live_slate().filter(|slate| {
            let games = snapshot.games_for_slate(&slate.id);
            slate.locked(now)
                && (publisher.live_overrides_official || !snapshot.stats_available(&slate.id))
                && (self.slate == Some(slate.id) || recently_played(games, now))
        });
        if target.map(|slate| slate.id) != self.slate {
            self.feeds.clear();
            self.finished.clear();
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
            provider,
            poll_interval,
            slate,
            snapshot.games_for_slate(&slate.id),
            now,
        );
    }

    fn reconcile_feeds<P>(
        &mut self,
        publisher: &Arc<Publisher>,
        provider: &P,
        poll_interval: Option<Duration>,
        slate: &Slate,
        games: &[Game],
        now: ::time::OffsetDateTime,
    ) where
        P: LiveScoreProvider + Clone + 'static,
    {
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
        self.finished
            .retain(|feed| due.iter().any(|due| same_feed(due, feed)));
        let (done, running): (Vec<_>, Vec<_>) = std::mem::take(&mut self.feeds)
            .into_iter()
            .partition(|feed| feed.handle.is_finished());
        self.finished
            .extend(done.into_iter().map(|feed| feed.slate.clone()));
        self.feeds = running;
        for feed in due {
            if self
                .feeds
                .iter()
                .map(|running| &running.slate)
                .chain(&self.finished)
                .any(|known| same_feed(known, &feed))
            {
                continue;
            }
            let handle = tokio::spawn(run_feed(
                Arc::clone(publisher),
                provider.clone(),
                poll_interval,
                slate.id,
                feed.clone(),
            ));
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

enum FeedStep {
    Poller(Result<(), PollerError>),
    Event(Box<PollEvent>),
    EventsClosed,
}

async fn run_feed<P>(
    publisher: Arc<Publisher>,
    provider: P,
    poll_interval: Option<Duration>,
    slate: SlateId,
    feed: LiveSlate,
) where
    P: LiveScoreProvider + Clone + 'static,
{
    let (sender, mut receiver) = mpsc::channel(256);
    let poller = match SlatePoller::new(provider, feed.clone(), sender) {
        Ok(poller) => match poll_interval {
            Some(interval) => poller.with_poll_interval(interval),
            None => poller,
        },
        Err(error) => {
            tracing::warn!(error = ?error, "live feed rejected");
            publisher.fail_feed(slate, &feed);
            return;
        }
    };
    let mut poller = Some(Box::pin(poller.run()));
    let mut poller_result = None;

    loop {
        let step = if let Some(poller_future) = poller.as_mut() {
            tokio::select! {
                result = poller_future => FeedStep::Poller(result),
                event = receiver.recv() => match event {
                    Some(event) => FeedStep::Event(Box::new(event)),
                    None => FeedStep::EventsClosed,
                },
            }
        } else {
            match receiver.recv().await {
                Some(event) => FeedStep::Event(Box::new(event)),
                None => FeedStep::EventsClosed,
            }
        };
        match step {
            FeedStep::Poller(result) => {
                poller = None;
                poller_result = Some(result);
            }
            FeedStep::Event(event) => publisher.apply_event(slate, &feed, *event),
            FeedStep::EventsClosed => {
                if poller.is_some() {
                    poller = None;
                    poller_result = Some(Err(PollerError::SinkClosed));
                } else {
                    break;
                }
            }
        }
    }

    if let Some(Err(error)) = poller_result {
        tracing::warn!(error = ?error, "live feed stopped");
        publisher.fail_feed(slate, &feed);
    }
}
