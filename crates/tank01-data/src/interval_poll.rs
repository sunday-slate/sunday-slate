use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nfl_model::{InjuryReport, ProjectionReport, SeasonWeek};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tracing::Instrument;

use crate::client::Tank01Client;
use crate::response::{ProviderOutcome, ProviderResponse};

const INJURY_POLL_INTERVAL: Duration = Duration::from_secs(300);
const PROJECTION_POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);

type Fetch<T> = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Option<ProviderResponse<T>>> + Send>> + Send + Sync,
>;

/// Polls one Tank01 endpoint on a fixed interval while enabled, sending each
/// response to a channel.
pub struct IntervalPoller<T> {
    job: &'static str,
    interval: Duration,
    fetch: Fetch<T>,
    reports: mpsc::UnboundedSender<ProviderResponse<T>>,
    enabled: watch::Sender<bool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

pub type InjuryPoller = IntervalPoller<InjuryReport>;
pub type ProjectionPoller = IntervalPoller<ProjectionReport>;

impl InjuryPoller {
    /// Polls current injuries every five minutes. Does not spawn until [`Self::start`].
    pub fn new(
        client: Tank01Client,
        reports: mpsc::UnboundedSender<ProviderResponse<InjuryReport>>,
    ) -> Self {
        IntervalPoller::with_fetch(
            "tank01_injuries",
            INJURY_POLL_INTERVAL,
            reports,
            move || {
                let client = client.clone();
                async move { Some(client.current_injuries().await) }
            },
        )
    }
}

impl ProjectionPoller {
    /// Polls the week `week` names every 30 minutes, and skips a tick while it
    /// names none. Does not spawn until [`Self::start`].
    pub fn new(
        client: Tank01Client,
        week: watch::Receiver<Option<SeasonWeek>>,
        reports: mpsc::UnboundedSender<ProviderResponse<ProjectionReport>>,
    ) -> Self {
        IntervalPoller::with_fetch(
            "tank01_projections",
            PROJECTION_POLL_INTERVAL,
            reports,
            move || {
                let client = client.clone();
                let week = *week.borrow();
                async move { Some(client.weekly_projections(week?).await) }
            },
        )
    }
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
    fn with_fetch<F, Fut>(
        job: &'static str,
        interval: Duration,
        reports: mpsc::UnboundedSender<ProviderResponse<T>>,
        fetch: F,
    ) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<ProviderResponse<T>>> + Send + 'static,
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
        let span = tracing::info_span!(parent: None, "tank01_poller", job);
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
                    let response = async {
                        let response = fetch().await?;
                        match &response.outcome {
                            ProviderOutcome::Value(_) => tracing::info!(
                                outcome = "value",
                                duration_ms = response.elapsed_ms,
                                http_status = ?response.http_status,
                                "tank01 poll completed"
                            ),
                            ProviderOutcome::Pregame { message } => tracing::info!(
                                outcome = "pregame",
                                duration_ms = response.elapsed_ms,
                                http_status = ?response.http_status,
                                message = %message,
                                "tank01 poll completed"
                            ),
                            ProviderOutcome::Error(error) => tracing::warn!(
                                outcome = "error",
                                duration_ms = response.elapsed_ms,
                                http_status = ?response.http_status,
                                error = %error,
                                "tank01 poll failed"
                            ),
                        }
                        Some(response)
                    }
                    .instrument(tracing::info_span!("background_job", job))
                    .await;
                    if let Some(response) = response
                        && reports.send(response).is_err()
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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use crate::response::{ProviderOutcome, ProviderResponse};
    use tokio::sync::{mpsc, oneshot};
    use utils::Secret;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::Tank01Config;
    use nfl_model::{Season, Week};

    fn client(server: &MockServer) -> Tank01Client {
        Tank01Client::new(
            Tank01Config::new(Secret::new("secret-key"))
                .with_base_url(server.uri())
                .with_rapidapi_host("mock.rapidapi.example")
                .with_timeout(Duration::from_secs(60)),
        )
        .unwrap()
    }

    fn body() -> serde_json::Value {
        serde_json::json!({
            "statusCode": 200,
            "body": {
                "injList": [{
                    "team": "BUF",
                    "designation": "Q",
                    "pos": "QB",
                    "playerID": "3918298",
                    "longName": "Josh Allen"
                }],
                "injDate": "20260922"
            }
        })
    }

    async fn mount(server: &MockServer) -> Arc<AtomicUsize> {
        let count = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&count);
        Mock::given(method("GET"))
            .and(path("/getNFLInjuriesByDate"))
            .respond_with(move |_request: &wiremock::Request| {
                observed.fetch_add(1, Ordering::SeqCst);
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_json(body())
            })
            .mount(server)
            .await;
        count
    }

    fn request_count(count: &AtomicUsize) -> usize {
        count.load(Ordering::SeqCst)
    }

    async fn spin(ticks: usize) {
        for _ in 0..ticks {
            tokio::task::yield_now().await;
        }
    }

    // Keep paused time from auto-advancing to a client timeout while HTTP I/O runs.
    async fn response<T>(
        reports: &mut mpsc::UnboundedReceiver<ProviderResponse<T>>,
    ) -> ProviderResponse<T> {
        for _ in 0..200_000 {
            match reports.try_recv() {
                Ok(response) => return response,
                Err(mpsc::error::TryRecvError::Empty) => tokio::task::yield_now().await,
                Err(mpsc::error::TryRecvError::Disconnected) => panic!("report channel closed"),
            }
        }
        panic!("no injury response");
    }

    async fn assert_silent<T>(reports: &mut mpsc::UnboundedReceiver<ProviderResponse<T>>) {
        spin(5_000).await;
        assert!(
            matches!(
                reports.try_recv(),
                Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected)
            ),
            "no injury report was expected"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn start_polls_immediately_and_every_five_minutes() {
        let server = MockServer::start().await;
        let count = mount(&server).await;
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = InjuryPoller::new(client(&server), sender);

        assert_eq!(request_count(&count), 0, "construction is inert");
        assert!(poller.start(), "first start, immediate request");
        response(&mut reports).await;
        assert_eq!(request_count(&count), 1);

        assert!(!poller.start(), "a repeated start is a no-op");
        tokio::time::advance(Duration::from_secs(299)).await;
        assert_silent(&mut reports).await;
        assert_eq!(request_count(&count), 1);

        tokio::time::advance(Duration::from_secs(1)).await;
        response(&mut reports).await;
        assert_eq!(request_count(&count), 2);
        tokio::time::advance(Duration::from_secs(60)).await;
        spin(1_000).await;
        assert!(poller.stop());
        assert!(
            poller.start(),
            "back-to-back idle restart fetches immediately"
        );
        response(&mut reports).await;
        assert_eq!(request_count(&count), 3);

        assert!(poller.stop());
        tokio::time::advance(Duration::from_secs(600)).await;
        assert_silent(&mut reports).await;
        assert_eq!(request_count(&count), 3, "stopped adds no triggers");

        assert!(poller.start(), "reenabled from idle");
        response(&mut reports).await;
        assert_eq!(
            request_count(&count),
            4,
            "reenablement starts a fresh immediate-first interval"
        );
    }

    #[tokio::test]
    async fn stop_and_restart_during_a_fetch_never_overlap() {
        const WAIT: Duration = Duration::from_secs(5);
        let server = MockServer::start().await;
        let (started, first_request) = oneshot::channel();
        let (release, wait_for_release) = std::sync::mpsc::channel();
        let first_gate = Mutex::new(Some((started, wait_for_release)));
        Mock::given(method("GET"))
            .and(path("/getNFLInjuriesByDate"))
            .respond_with(move |_: &wiremock::Request| {
                if let Some((started, wait_for_release)) = first_gate.lock().unwrap().take() {
                    // Wiremock runs on a separate thread. Dropping `release` also
                    // unblocks it if the test panics before sending.
                    let _ = started.send(());
                    let _ = wait_for_release.recv();
                }
                ResponseTemplate::new(200).set_body_json(body())
            })
            .mount(&server)
            .await;
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = InjuryPoller::new(client(&server), sender);

        assert!(poller.start());
        tokio::time::timeout(WAIT, first_request)
            .await
            .expect("mock server never saw the first request")
            .expect("request notification channel closed");

        assert!(poller.stop());
        assert!(poller.start(), "a stop followed by a start while fetching");
        release
            .send(())
            .expect("mock server dropped the response gate");
        let first = tokio::time::timeout(WAIT, reports.recv())
            .await
            .expect("no injury response after releasing the first request")
            .expect("report channel closed");
        assert!(
            matches!(
                &first.outcome,
                ProviderOutcome::Value(report) if report.entries.len() == 1
            ),
            "unexpected outcome: {:?}",
            first.outcome
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), reports.recv())
                .await
                .is_err(),
            "no injury report was expected before an idle restart"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "the restart did not begin a parallel fetch"
        );

        assert!(poller.stop());
        assert!(poller.start(), "restart resumes polling");
        tokio::time::timeout(WAIT, reports.recv())
            .await
            .expect("no injury response after restarting from idle")
            .expect("report channel closed");
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_report_channel_terminates_and_blocks_restart() {
        let server = MockServer::start().await;
        let count = mount(&server).await;
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = InjuryPoller::new(client(&server), sender);
        assert!(poller.start());
        response(&mut reports).await;
        drop(reports);

        for _ in 0..5_000 {
            if poller
                .worker
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_finished()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            poller
                .worker
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_finished()
        );
        assert!(!poller.start(), "closed receiver prevents worker restart");
        assert_eq!(request_count(&count), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn drop_aborts_the_worker() {
        let server = MockServer::start().await;
        let count = mount(&server).await;
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = InjuryPoller::new(client(&server), sender);
        assert!(poller.start());
        response(&mut reports).await;

        drop(poller);
        tokio::time::advance(Duration::from_secs(300)).await;
        assert_silent(&mut reports).await;
        assert_eq!(request_count(&count), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn projections_poll_the_watched_week_at_once_and_skip_without_one() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/getNFLProjections"))
            .and(wiremock::matchers::query_param("week", "16"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "body": {"playerProjections": {}, "teamDefenseProjections": {}}
            })))
            .mount(&server)
            .await;
        let (week, weeks) = watch::channel(None);
        let (sender, mut reports) = mpsc::unbounded_channel();
        let poller = ProjectionPoller::new(client(&server), weeks, sender);

        assert!(poller.start());
        assert_silent(&mut reports).await;
        assert_eq!(server.received_requests().await.unwrap().len(), 0);

        week.send_replace(SeasonWeek::new(Season(2026), Week(16)));
        poller.poll_now();
        let report = response(&mut reports).await;
        assert!(matches!(
            report.outcome,
            ProviderOutcome::Value(ProjectionReport { season_week, .. })
                if season_week.week == Week(16)
        ));
    }
}
