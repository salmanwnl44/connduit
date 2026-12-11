//! Global and per-upstream in-flight capacity.
//!
//! A request takes a global permit before an upstream permit. The global permit
//! is non-blocking: the contract's default queue wait is zero, and a global
//! backlog would otherwise stall every route. The per-upstream permit waits at
//! most `queue_wait`, then the caller answers `503` with `Retry-After`.
//!
//! Permits are RAII guards. The response body owns them (see
//! [`GuardedStream`]), so they are released when the body finishes, when the
//! client disconnects, and when an upstream fails.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::config::{Limits, ValidatedUpstream};

/// The capacity budgets for this process.
#[derive(Debug, Clone)]
pub struct Capacity {
    global: Arc<Semaphore>,
    /// Shared, not owned: the gateway's state is cloned twice per request, so
    /// an owned map here is copied twice for every request served.
    upstreams: Arc<HashMap<String, UpstreamCapacity>>,
}

#[derive(Debug, Clone)]
struct UpstreamCapacity {
    permits: Arc<Semaphore>,
    queue_wait: Duration,
}

/// The permits one in-flight request holds.
#[derive(Debug)]
pub struct CapacityGuard {
    _global: OwnedSemaphorePermit,
    _upstream: Option<OwnedSemaphorePermit>,
}

impl Capacity {
    /// Builds the budgets from the validated configuration.
    #[must_use]
    pub fn new(limits: &Limits, upstreams: &[ValidatedUpstream]) -> Self {
        let global = Arc::new(Semaphore::new(limits.max_in_flight));

        let upstreams = upstreams
            .iter()
            .filter_map(|upstream| {
                let limit = upstream.max_in_flight?;
                Some((
                    upstream.id.clone(),
                    UpstreamCapacity {
                        permits: Arc::new(Semaphore::new(limit)),
                        queue_wait: upstream.queue_wait,
                    },
                ))
            })
            .collect();

        Self {
            global,
            upstreams: Arc::new(upstreams),
        }
    }

    /// Available global permits. Used to prove cancellation returns them.
    #[must_use]
    pub fn global_available(&self) -> usize {
        self.global.available_permits()
    }

    /// Available permits for one upstream, when it has a limit.
    #[must_use]
    pub fn upstream_available(&self, upstream_id: &str) -> Option<usize> {
        self.upstreams
            .get(upstream_id)
            .map(|limit| limit.permits.available_permits())
    }

    /// Admits one request, or returns `None` when capacity is unavailable.
    ///
    /// The global permit is tried immediately; only the upstream permit waits,
    /// and only for its configured `queue_wait`.
    pub async fn acquire(&self, upstream_id: &str) -> Option<CapacityGuard> {
        let global = self.global.clone().try_acquire_owned().ok()?;

        let upstream = match self.upstreams.get(upstream_id) {
            None => None,
            Some(limit) => Some(limit.acquire().await?),
        };

        Some(CapacityGuard {
            _global: global,
            _upstream: upstream,
        })
    }
}

impl UpstreamCapacity {
    async fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        if self.queue_wait.is_zero() {
            return self.permits.clone().try_acquire_owned().ok();
        }

        match tokio::time::timeout(self.queue_wait, self.permits.clone().acquire_owned()).await {
            Ok(Ok(permit)) => Some(permit),
            _ => None,
        }
    }
}

/// A stream that owns the permits of the request it carries.
#[derive(Debug)]
pub struct GuardedStream<S, G> {
    inner: Pin<Box<S>>,
    _guard: G,
}

impl<S, G> GuardedStream<S, G> {
    /// Wraps `inner` so `guard` is dropped with the stream.
    #[must_use]
    pub fn new(inner: S, guard: G) -> Self {
        Self {
            inner: Box::pin(inner),
            _guard: guard,
        }
    }
}

// The boxed stream is already pinned; nothing else needs pinning.
impl<S, G> Unpin for GuardedStream<S, G> {}

impl<S, G> Stream for GuardedStream<S, G>
where
    S: Stream,
{
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().inner.as_mut().poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Capacity;
    use crate::config::{Limits, ValidatedTarget, ValidatedUpstream};

    fn upstream(id: &str, limit: Option<usize>, wait: Duration) -> ValidatedUpstream {
        ValidatedUpstream {
            id: id.to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse("http://127.0.0.1:3001").expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: limit,
            queue_wait: wait,
        }
    }

    #[tokio::test]
    async fn a_global_permit_is_released_when_the_guard_drops() {
        let limits = Limits {
            max_in_flight: 1,
            ..Limits::default()
        };
        let capacity = Capacity::new(&limits, &[]);

        let first = capacity.acquire("missing").await.expect("one permit");
        assert!(
            capacity.acquire("missing").await.is_none(),
            "global limit is 1"
        );

        drop(first);
        assert!(
            capacity.acquire("missing").await.is_some(),
            "dropping the guard returns the permit"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_upstream_queue_wait_gives_up_at_its_bound() {
        let wait = Duration::from_millis(60);
        let limits = Limits::default();
        let capacity = Capacity::new(&limits, &[upstream("users", Some(1), wait)]);

        let held = capacity.acquire("users").await.expect("the only permit");
        let started = tokio::time::Instant::now();
        assert!(
            capacity.acquire("users").await.is_none(),
            "the queue wait must end in refusal"
        );

        assert_eq!(started.elapsed(), wait, "the wait is exactly the bound");

        drop(held);
    }

    #[tokio::test(start_paused = true)]
    async fn a_zero_queue_wait_fails_fast() {
        let limits = Limits::default();
        let capacity = Capacity::new(&limits, &[upstream("users", Some(1), Duration::ZERO)]);

        let _held = capacity.acquire("users").await.expect("the only permit");
        let started = tokio::time::Instant::now();
        assert!(capacity.acquire("users").await.is_none());
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "zero wait must not block"
        );
    }

    /// The gateway's state is cloned twice for every request, so an owned map
    /// here would be copied twice per request. Only a shared one is acceptable.
    #[test]
    fn cloning_shares_the_per_upstream_budgets() {
        let capacity = Capacity::new(
            &Limits::default(),
            &[upstream("users", Some(2), Duration::ZERO)],
        );
        let clone = capacity.clone();

        assert!(
            std::sync::Arc::ptr_eq(&capacity.upstreams, &clone.upstreams),
            "cloning must share the per-upstream budgets, not duplicate them"
        );
        assert!(
            std::sync::Arc::ptr_eq(&capacity.global, &clone.global),
            "cloning must share the global budget"
        );
    }
}
