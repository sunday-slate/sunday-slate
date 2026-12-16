//! A short-lived cache for provider reads a page makes on demand.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;

const TTL: Duration = Duration::from_secs(10 * 60);
/// How long a page waits for a fetch; a slower one still lands in the cache.
const PAGE_WAIT: Duration = Duration::from_secs(3);

/// Concurrent readers of one key share a single request, and failures are
/// cached too, so a struggling provider is not asked again on every page view.
pub(crate) struct OnDemand<K, V> {
    cache: Mutex<HashMap<K, Cached<V>>>,
}

struct Cached<V> {
    requested_at: Instant,
    /// Outer `None` until the fetch finishes; inner `None` when it failed.
    value: watch::Receiver<Option<Option<V>>>,
}

impl<K, V> Default for OnDemand<K, V> {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
        }
    }
}

impl<K: Clone + Eq + Hash, V: Clone + Send + Sync + 'static> OnDemand<K, V> {
    /// `None` when the fetch failed or is slower than the page's wait.
    pub(crate) async fn get<E, F>(&self, key: K, fetch: impl FnOnce(K) -> F) -> Option<V>
    where
        E: std::fmt::Display + Send,
        F: Future<Output = Result<V, E>> + Send + 'static,
    {
        let mut value = {
            let mut cache = self.lock();
            cache.retain(|_, cached| cached.requested_at.elapsed() < TTL);
            cache
                .entry(key.clone())
                .or_insert_with(|| Cached {
                    requested_at: Instant::now(),
                    value: spawn(fetch(key)),
                })
                .value
                .clone()
        };
        match tokio::time::timeout(PAGE_WAIT, value.wait_for(Option::is_some)).await {
            Ok(Ok(value)) => value.clone().flatten(),
            _ => None,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<K, Cached<V>>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Fetch on a task of its own, so the result is cached even when no page
/// waits for it.
fn spawn<V: Send + Sync + 'static, E: std::fmt::Display + Send>(
    fetch: impl Future<Output = Result<V, E>> + Send + 'static,
) -> watch::Receiver<Option<Option<V>>> {
    let (sender, receiver) = watch::channel(None);
    tokio::spawn(async move {
        let value = fetch
            .await
            .inspect_err(|error| tracing::debug!(error = %error, "player page fetch failed"))
            .ok();
        sender.send_replace(Some(value));
    });
    receiver
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// Resolves to how many fetches have run, after `delay`.
    fn counted(
        calls: &Arc<AtomicU32>,
        delay: Duration,
    ) -> impl Future<Output = Result<u32, String>> + Send + 'static {
        let calls = Arc::clone(calls);
        async move {
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::time::sleep(delay).await;
            Ok(call)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn readers_share_one_fetch_until_it_expires() {
        let cache = OnDemand::default();
        let calls = Arc::default();
        let delay = Duration::from_millis(50);

        let (first, second) = tokio::join!(
            cache.get("a", |_| counted(&calls, delay)),
            cache.get("a", |_| counted(&calls, delay))
        );
        assert_eq!((first, second), (Some(1), Some(1)));
        assert_eq!(cache.get("b", |_| counted(&calls, delay)).await, Some(2));

        cache.lock().get_mut("a").unwrap().requested_at -= TTL;
        assert_eq!(cache.get("a", |_| counted(&calls, delay)).await, Some(3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_fetch_releases_the_page_but_still_fills_the_cache() {
        let cache = OnDemand::default();
        let calls = Arc::default();
        let slow = PAGE_WAIT + Duration::from_secs(1);

        assert_eq!(cache.get("a", |_| counted(&calls, slow)).await, None);
        tokio::time::sleep(slow).await;
        assert_eq!(cache.get("a", |_| counted(&calls, slow)).await, Some(1));
    }

    #[tokio::test]
    async fn a_failure_is_not_retried_at_once() {
        let cache = OnDemand::<_, u32>::default();
        assert_eq!(cache.get("a", |_| async { Err("down") }).await, None);
        assert_eq!(cache.get("a", |_| async { Ok::<_, String>(1) }).await, None);
    }
}
