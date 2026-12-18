//! Bounded, process-wide counters.
//!
//! Cardinality is bounded **by construction**: an outcome is an enum, so no
//! path, request ID, IP, or header value can create a new series. Adding a
//! counter means adding a variant, which is a compile-time change reviewed with
//! the contract.
//!
//! The counters are plain atomics. They are read by the admin listener and are
//! never used to make request decisions.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use serde::Serialize;

/// Every outcome a request can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Forwarded, first attempt.
    Forwarded,
    /// Forwarded after the single stale-connection retry.
    ForwardedAfterRetry,
    /// The client went away before the response body was fully relayed.
    ClientAbort,
    /// The upstream failed while the response body was being relayed.
    UpstreamAbort,
    /// No route matched.
    RouteNotFound,
    /// The path matched, the method did not.
    MethodNotAllowed,
    /// The request was malformed or refused.
    BadRequest,
    /// An unexpected internal failure.
    InternalError,
    /// The upstream failed.
    UpstreamError,
    /// The upstream connection could not be established.
    UpstreamConnect,
    /// The TLS handshake with the upstream failed.
    UpstreamTls,
    /// The upstream connection was not established within its deadline.
    UpstreamConnectTimeout,
    /// The upstream missed the response-header deadline.
    UpstreamTimeout,
    /// Capacity was unavailable.
    CapacityExceeded,
    /// The request body exceeded the cap.
    PayloadTooLarge,
    /// A protocol upgrade was requested.
    NotImplemented,
    /// The client stopped sending its request body past `read_idle`.
    ///
    /// Appended rather than placed beside [`Outcome::ClientAbort`], which
    /// would read better, because `Outcome::index` is the discriminant and
    /// `ALL` fixes the order the snapshot reports. Inserting would renumber
    /// every counter after it.
    ClientTimeout,
    /// The client took bytes more slowly than `min_response_rate` while a
    /// response was being written to it, so the connection was cut.
    ///
    /// Appended rather than grouped with [`Outcome::ClientAbort`]: `index` is
    /// the discriminant and [`Outcome::ALL`] fixes the order `/stats` reports
    /// (ADR-0023).
    ClientTooSlow,
}

impl Outcome {
    /// Every variant, in a fixed order. This is the whole cardinality.
    pub const ALL: [Outcome; 18] = [
        Outcome::Forwarded,
        Outcome::ForwardedAfterRetry,
        Outcome::ClientAbort,
        Outcome::UpstreamAbort,
        Outcome::RouteNotFound,
        Outcome::MethodNotAllowed,
        Outcome::BadRequest,
        Outcome::InternalError,
        Outcome::UpstreamError,
        Outcome::UpstreamConnect,
        Outcome::UpstreamTls,
        Outcome::UpstreamConnectTimeout,
        Outcome::UpstreamTimeout,
        Outcome::CapacityExceeded,
        Outcome::PayloadTooLarge,
        Outcome::NotImplemented,
        Outcome::ClientTimeout,
        Outcome::ClientTooSlow,
    ];

    /// The stable log outcome this counter tracks.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Forwarded => "forwarded",
            Outcome::ForwardedAfterRetry => "forwarded_after_retry",
            Outcome::ClientAbort => "client_abort",
            Outcome::UpstreamAbort => "upstream_abort",
            Outcome::RouteNotFound => "route_not_found",
            Outcome::MethodNotAllowed => "method_not_allowed",
            Outcome::BadRequest => "bad_request",
            Outcome::InternalError => "internal_error",
            Outcome::UpstreamError => "upstream_error",
            Outcome::UpstreamConnect => "upstream_connect",
            Outcome::UpstreamTls => "upstream_tls",
            Outcome::UpstreamConnectTimeout => "upstream_connect_timeout",
            Outcome::UpstreamTimeout => "upstream_timeout",
            Outcome::CapacityExceeded => "capacity_exceeded",
            Outcome::PayloadTooLarge => "payload_too_large",
            Outcome::NotImplemented => "not_implemented",
            Outcome::ClientTimeout => "client_timeout",
            Outcome::ClientTooSlow => "client_too_slow",
        }
    }

    /// Maps a log outcome back to its counter.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.code() == code)
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The counters themselves.
#[derive(Debug)]
pub struct Counters {
    requests: AtomicU64,
    outcomes: [AtomicU64; Outcome::ALL.len()],
    retries: AtomicU64,
    capacity_rejections: AtomicU64,
    /// Entries in the accept loop's connection task set.
    ///
    /// A gauge, not a count of events, and the only one here. It exists
    /// because a finished connection task stays in that set, holding its
    /// allocation, until it is joined (`serve`, `src/lib.rs`), and nothing
    /// else can observe that: a task that decremented on its own exit would
    /// read zero while every finished task still sat in the set, which is the
    /// exact regression this measures.
    ///
    /// Deliberately **not** in [`Snapshot`], so `/stats` is unchanged. Putting
    /// a gauge on the admin listener is an operator-visible decision this does
    /// not take.
    connection_tasks: AtomicUsize,
}

impl Counters {
    /// Creates a zeroed set.
    #[must_use]
    pub fn new() -> Self {
        Self {
            requests: AtomicU64::new(0),
            outcomes: std::array::from_fn(|_| AtomicU64::new(0)),
            retries: AtomicU64::new(0),
            capacity_rejections: AtomicU64::new(0),
            connection_tasks: AtomicUsize::new(0),
        }
    }

    /// Records how many connection tasks the accept loop is holding.
    ///
    /// Called by `serve` with the set's own length after every spawn and every
    /// join, so this is the set's size rather than a tally kept in parallel
    /// with it — a tally could drift from the set it claims to describe.
    pub fn set_connection_tasks(&self, tasks: usize) {
        self.connection_tasks.store(tasks, Ordering::Relaxed);
    }

    /// Returns the connection tasks the accept loop is holding, finished but
    /// unjoined ones included.
    #[must_use]
    pub fn connection_tasks(&self) -> usize {
        self.connection_tasks.load(Ordering::Relaxed)
    }

    /// Records that one request entered the handler.
    pub fn request_started(&self) {
        self.requests.fetch_add(1, Ordering::Relaxed);
    }

    /// Records one finished request.
    ///
    /// For a forwarded request this is called when its response body ends, not
    /// when its headers arrive.
    pub fn record(&self, outcome: Outcome) {
        self.outcomes[outcome.index()].fetch_add(1, Ordering::Relaxed);

        if outcome == Outcome::CapacityExceeded {
            self.capacity_rejections.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Records one retry attempt: a stale-connection retry on the same target
    /// (ADR-0012) or a cross-target fail-over after a connect failure
    /// (ADR-0022).
    pub fn record_retry(&self) {
        self.retries.fetch_add(1, Ordering::Relaxed);
    }

    /// Takes a consistent-enough point-in-time copy for the admin endpoint.
    ///
    /// Under concurrency the fields may come from slightly different instants;
    /// counters are for trend and alerting, not accounting.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            requests_total: self.requests.load(Ordering::Relaxed),
            retries_total: self.retries.load(Ordering::Relaxed),
            capacity_rejections_total: self.capacity_rejections.load(Ordering::Relaxed),
            log_drops_total: super::log_drops(),
            outcomes: Outcome::ALL
                .into_iter()
                .map(|outcome| OutcomeCount {
                    outcome: outcome.code(),
                    count: self.outcomes[outcome.index()].load(Ordering::Relaxed),
                })
                .collect(),
        }
    }
}

impl Default for Counters {
    fn default() -> Self {
        Self::new()
    }
}

/// The JSON shape served by `/stats`.
#[derive(Debug, Serialize)]
pub struct Snapshot {
    /// Requests that reached the handler.
    pub requests_total: u64,
    /// Retries attempted: stale connections and cross-target fail-overs.
    pub retries_total: u64,
    /// Capacity refusals.
    pub capacity_rejections_total: u64,
    /// Log lines dropped by the bounded telemetry queue.
    pub log_drops_total: u64,
    /// One entry per outcome; the list length is fixed.
    pub outcomes: Vec<OutcomeCount>,
}

/// One outcome's count.
#[derive(Debug, Serialize)]
pub struct OutcomeCount {
    /// The stable outcome code.
    pub outcome: &'static str,
    /// How many requests ended this way.
    pub count: u64,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Counters, Outcome};

    #[test]
    fn every_outcome_has_a_unique_code_and_maps_back() {
        let mut seen = Vec::new();

        for outcome in Outcome::ALL {
            let code = outcome.code();
            assert!(!seen.contains(&code), "duplicate code {code}");
            seen.push(code);
            assert_eq!(Outcome::from_code(code), Some(outcome));
        }

        assert_eq!(Outcome::from_code("not_a_real_outcome"), None);
    }

    #[test]
    fn a_snapshot_counts_each_outcome() {
        let counters = Counters::new();
        counters.request_started();
        counters.request_started();
        counters.record(Outcome::Forwarded);
        counters.record(Outcome::RouteNotFound);
        counters.record(Outcome::CapacityExceeded);
        counters.record_retry();

        let snapshot = counters.snapshot();

        assert_eq!(snapshot.requests_total, 2);
        assert_eq!(snapshot.retries_total, 1);
        assert_eq!(snapshot.capacity_rejections_total, 1);
        assert_eq!(snapshot.outcomes.len(), Outcome::ALL.len());

        let count = |code: &str| {
            snapshot
                .outcomes
                .iter()
                .find(|entry| entry.outcome == code)
                .map(|entry| entry.count)
                .expect("the outcome is present")
        };
        assert_eq!(count("forwarded"), 1);
        assert_eq!(count("route_not_found"), 1);
        assert_eq!(count("capacity_exceeded"), 1);
    }

    #[test]
    fn concurrent_increments_are_not_lost() {
        const THREADS: u64 = 8;
        const PER_THREAD: u64 = 2_000;

        let counters = Arc::new(Counters::new());
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let counters = Arc::clone(&counters);
                std::thread::spawn(move || {
                    for _ in 0..PER_THREAD {
                        counters.request_started();
                        counters.record(Outcome::Forwarded);
                    }
                })
            })
            .collect();

        for handle in handles {
            handle.join().expect("the worker does not panic");
        }

        let snapshot = counters.snapshot();
        assert_eq!(snapshot.requests_total, THREADS * PER_THREAD);

        let forwarded = snapshot
            .outcomes
            .iter()
            .find(|entry| entry.outcome == "forwarded")
            .map(|entry| entry.count)
            .expect("forwarded is present");
        assert_eq!(forwarded, THREADS * PER_THREAD);
    }
}
