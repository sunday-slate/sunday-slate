//! A poller and the task that applies its reports to the handle.

use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use tank01_data::{IntervalPoller, LiveProviderError};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::NflData;

type Answer<T> = Result<T, LiveProviderError>;

pub(crate) struct PolledFeed<T> {
    pub(crate) poller: Option<IntervalPoller<T>>,
    reports: Mutex<Option<mpsc::UnboundedReceiver<Answer<T>>>>,
    consumer: Mutex<Option<JoinHandle<()>>>,
}

impl<T> Default for PolledFeed<T> {
    fn default() -> Self {
        Self {
            poller: None,
            reports: Mutex::new(None),
            consumer: Mutex::new(None),
        }
    }
}

impl<T: Send + 'static> PolledFeed<T> {
    pub(crate) fn new(
        poller: impl FnOnce(mpsc::UnboundedSender<Answer<T>>) -> IntervalPoller<T>,
    ) -> Self {
        let (reports, receiver) = mpsc::unbounded_channel();
        Self {
            poller: Some(poller(reports)),
            reports: Mutex::new(Some(receiver)),
            consumer: Mutex::new(None),
        }
    }

    /// Spawn the task that hands each report to `apply`. The receiver is taken
    /// on the first call, so later calls are no-ops.
    pub(crate) fn start_worker<F, Fut>(&self, nfl: &Arc<NflData>, apply: F)
    where
        F: Fn(Arc<NflData>, Answer<T>) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        let Some(mut reports) = self
            .reports
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        else {
            return;
        };
        // A weak owner keeps a dropped handle droppable.
        let updates: Weak<NflData> = Arc::downgrade(nfl);
        let worker = tokio::spawn(async move {
            while let Some(answer) = reports.recv().await {
                let Some(nfl) = Weak::upgrade(&updates) else {
                    return;
                };
                apply(nfl, answer).await;
            }
        });
        *self
            .consumer
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(worker);
    }

    pub(crate) fn start_polling(&self) {
        if let Some(poller) = &self.poller {
            poller.start();
        }
    }

    pub(crate) fn stop_polling(&self) {
        if let Some(poller) = &self.poller {
            poller.stop();
        }
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(worker) = self
            .consumer
            .get_mut()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            worker.abort();
        }
    }
}
