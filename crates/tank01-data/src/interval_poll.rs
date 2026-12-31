use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tracing::Instrument;

use crate::error::LiveProviderError;

type Answer<T> = Result<T, LiveProviderError>;

type Fetch<T> =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Answer<T>>> + Send>> + Send + Sync>;

/// Requests something on a fixed interval while enabled, sending each answer to
/// a channel.
pub struct IntervalPoller<T> {
    job: &'static str,
    interval: Duration,
    fetch: Fetch<T>,
    reports: mpsc::UnboundedSender<Answer<T>>,
    enabled: watch::Sender<bool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl<T> Drop for IntervalPoller<T> {
    fn drop(&mut self) {
        if let Some(worker) = self
            .worker
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            worker.abort();
        }
    }
}

impl<T: Send + 'static> IntervalPoller<T> {
    /// Does not spawn until [`Self::start`]. Skips a tick when `fetch` returns `None`.
    pub fn with_fetch<F, Fut>(
        job: &'static str,
        interval: Duration,
        reports: mpsc::UnboundedSender<Answer<T>>,
        fetch: F,
    ) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Answer<T>>> + Send + 'static,
    {
        let (enabled, _) = watch::channel(false);
        Self {
            job,
            interval,
            fetch: Arc::new(move || Box::pin(fetch())),
            reports,
            enabled,
            worker: Mutex::new(None),
        }
    }

    /// Returns true only on a disabled-to-enabled transition.
    /// Idle restarts fetch immediately; restarts during a fetch retain its cadence.
    pub fn start(&self) -> bool {
        let mut worker = self
            .worker
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let was_enabled = *self.enabled.borrow();
        if !was_enabled {
            self.enabled.send_replace(true);
        }
        if let Some(task) = worker.as_ref() {
            if !task.is_finished() {
                return !was_enabled;
            }
            if self.reports.is_closed() {
                self.enabled.send_replace(false);
                return false;
            }
        }
        *worker = Some(self.spawn_worker());
        !was_enabled
    }

    /// Fetch now and restart the interval, if polling is enabled.
    pub fn poll_now(&self) {
        self.enabled.send_if_modified(|enabled| *enabled);
    }

    /// Disable future triggers. An active request and its send finish, and the
    /// worker stays alive for a later start.
    pub fn stop(&self) -> bool {
        let _worker = self
            .worker
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.enabled.send_replace(false)
    }

    fn spawn_worker(&self) -> JoinHandle<()> {
        let job = self.job;
        let period = self.interval;
        let fetch = Arc::clone(&self.fetch);
        let reports = self.reports.clone();
        let mut enabled = self.enabled.subscribe();
        let span = tracing::info_span!(parent: None, "poller", job);
        tokio::spawn(
            async move {
                let mut interval: Option<tokio::time::Interval> = None;
                loop {
                    if !*enabled.borrow_and_update() {
                        interval = None;
                        tokio::select! {
                            changed = enabled.changed() => {
                                if changed.is_err() {
                                    return;
                                }
                            }
                            _ = reports.closed() => return,
                        }
                        continue;
                    }

                    let tick = interval.get_or_insert_with(|| {
                        let mut interval = tokio::time::interval(period);
                        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
                        interval
                    });
                    tokio::select! {
                        biased;
                        _ = reports.closed() => return,
                        changed = enabled.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            interval = None;
                            continue;
                        }
                        _ = tick.tick() => {}
                    }
                    if !*enabled.borrow() {
                        continue;
                    }

                    // Stop must not cancel an in-flight fetch.
                    let answer = async {
                        let started = Instant::now();
                        let answer = fetch().await?;
                        let duration_ms = started.elapsed().as_millis() as u64;
                        match &answer {
                            Ok(_) => {
                                tracing::info!(outcome = "value", duration_ms, "poll completed")
                            }
                            Err(error) => tracing::warn!(
                                outcome = "error",
                                duration_ms,
                                error = %error,
                                "poll failed"
                            ),
                        }
                        Some(answer)
                    }
                    .instrument(tracing::info_span!("background_job", job))
                    .await;
                    if let Some(answer) = answer
                        && reports.send(answer).is_err()
                    {
                        return;
                    }
                }
            }
            .instrument(span),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::Notify;

    use super::*;

    const PERIOD: Duration = Duration::from_secs(300);
    const WAIT: Duration = Duration::from_secs(5);

    struct Polled {
        poller: IntervalPoller<usize>,
        reports: mpsc::UnboundedReceiver<Answer<usize>>,
        requests: Arc<AtomicUsize>,
    }

    /// Each answer is the number of the request.
    fn polled() -> Polled {
        let requests = Arc::new(AtomicUsize::new(0));
        let (sender, reports) = mpsc::unbounded_channel();
        let count = Arc::clone(&requests);
        let poller = IntervalPoller::with_fetch("test", PERIOD, sender, move || {
            let request = count.fetch_add(1, Ordering::SeqCst) + 1;
            async move { Some(Ok(request)) }
        });
        Polled {
            poller,
            reports,
            requests,
        }
    }

    impl Polled {
        fn requests(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }

        async fn assert_idle_for(&self, wait: Duration) {
            let before = self.requests();
            tokio::time::sleep(wait).await;
            assert_eq!(self.requests(), before, "no request was expected");
        }

        async fn next_request(&mut self) -> usize {
            let report = tokio::time::timeout(Duration::from_millis(1), self.reports.recv())
                .await
                .expect("a request is made at once")
                .expect("report channel closed");
            report.expect("a request number")
        }
    }

    #[tokio::test(start_paused = true)]
    async fn start_polls_at_once_and_then_every_period() {
        let mut polled = polled();
        polled.assert_idle_for(PERIOD).await;

        assert!(polled.poller.start());
        assert_eq!(polled.next_request().await, 1);
        assert!(!polled.poller.start(), "a repeated start is a no-op");
        polled.assert_idle_for(PERIOD - WAIT).await;
        tokio::time::sleep(WAIT).await;
        assert_eq!(polled.next_request().await, 2);

        polled.assert_idle_for(PERIOD / 2).await;
        polled.poller.poll_now();
        assert_eq!(polled.next_request().await, 3);
        polled.assert_idle_for(PERIOD - WAIT).await;

        assert!(polled.poller.stop());
        polled.poller.poll_now();
        polled.assert_idle_for(PERIOD * 2).await;
        assert!(polled.poller.start());
        assert_eq!(polled.next_request().await, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_skipped_tick_sends_nothing() {
        let (sender, mut reports) = mpsc::unbounded_channel::<Answer<usize>>();
        let poller = IntervalPoller::with_fetch("test", PERIOD, sender, || async { None });
        poller.start();
        assert!(
            tokio::time::timeout(PERIOD * 2, reports.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stop_and_restart_during_a_fetch_never_overlap() {
        let requests = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(Notify::new());
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = IntervalPoller::with_fetch("test", PERIOD, sender, {
            let (requests, release) = (Arc::clone(&requests), Arc::clone(&release));
            move || {
                let request = requests.fetch_add(1, Ordering::SeqCst) + 1;
                let release = Arc::clone(&release);
                async move {
                    release.notified().await;
                    Some(Ok(request))
                }
            }
        });

        poller.start();
        tokio::time::sleep(WAIT).await;
        assert!(poller.stop());
        assert!(poller.start(), "a stop followed by a start while fetching");
        tokio::time::sleep(WAIT).await;
        assert_eq!(requests.load(Ordering::SeqCst), 1);

        release.notify_one();
        let first = reports.recv().await.expect("the first request finishes");
        assert_eq!(first, Ok(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_report_channel_ends_polling() {
        let mut polled = polled();
        polled.poller.start();
        polled.next_request().await;
        polled.reports.close();

        tokio::time::sleep(WAIT).await;
        assert!(!polled.poller.start(), "nothing listens to a new worker");
        polled.assert_idle_for(PERIOD * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn drop_ends_polling() {
        let mut polled = polled();
        polled.poller.start();
        polled.next_request().await;

        drop(polled.poller);
        assert!(polled.reports.recv().await.is_none());
        assert_eq!(polled.requests.load(Ordering::SeqCst), 1);
    }
}
