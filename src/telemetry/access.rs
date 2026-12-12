//! The per-request access event, emitted when the exchange actually ends.
//!
//! The design (section 6.5) records the final outcome "when the body completes
//! or the exchange is cancelled, not when response headers arrive". A gateway
//! error is final as soon as its response is built. A forwarded response is
//! final only when its body has been relayed, has failed, or has been
//! abandoned, so [`RecordedStream`] carries the record and emits it on drop.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use futures_core::Stream;
use http::{Method, StatusCode};

use super::counters::{Counters, Outcome};

/// What is known about a request from the moment it enters the handler.
///
/// Every record produces exactly one event. Normally that is [`finish`]. A
/// record that is dropped without it belongs to a request whose connection
/// ended before the gateway had an answer: the client left, or an idle
/// deadline closed the connection. That request is logged as `client_abort`
/// with status [`CLIENT_CLOSED_REQUEST`].
///
/// [`finish`]: RequestRecord::finish
#[derive(Debug)]
pub(crate) struct RequestRecord {
    request_id: String,
    method: Method,
    started: Instant,
    counters: Arc<Counters>,
    bytes_in: Arc<AtomicU64>,
    /// The route and upstream, once routing has chosen them.
    route_id: Option<String>,
    upstream_id: Option<String>,
    /// The target selection chose, once it has.
    ///
    /// This field is the whole of where the chosen target is reported. It is
    /// deliberately absent from [`Counters`]: a target is an address out of the
    /// configuration, so a per-target counter label would make metric
    /// cardinality depend on how many targets an operator wrote down.
    /// [`Outcome::ALL`] is a fixed array so that cannot happen
    /// (`docs/engineering/OBSERVABILITY.md` section 3.3, and the v0.1.0 pack's
    /// `DESIGN.md` section 13.2, which restricts labels to route ID, upstream
    /// ID, and status class). The access event is per request and already
    /// carries unbounded values, so a per-target dimension belongs here.
    target: Option<String>,
    finished: bool,
}

/// The status logged for a request that ended without a response.
///
/// 499 is the conventional "client closed request" code. It is never sent:
/// there is no connection left to send it on. It appears only in the log.
pub(crate) const CLIENT_CLOSED_REQUEST: u16 = 499;

/// How a request ended, for the one event it produces.
#[derive(Debug)]
pub(crate) struct Ending<'a> {
    pub route_id: &'a str,
    pub upstream_id: &'a str,
    pub status: StatusCode,
    pub outcome: &'static str,
    pub bytes_out: u64,
    pub upstream_ttfb: Option<Duration>,
}

impl RequestRecord {
    pub(crate) fn new(
        request_id: String,
        method: Method,
        started: Instant,
        counters: Arc<Counters>,
    ) -> Self {
        Self {
            request_id,
            method,
            started,
            counters,
            bytes_in: Arc::new(AtomicU64::new(0)),
            route_id: None,
            upstream_id: None,
            target: None,
            finished: false,
        }
    }

    /// Remembers what routing chose, for a request that ends unanswered.
    pub(crate) fn routed(&mut self, route_id: &str, upstream_id: &str) {
        self.route_id = Some(route_id.to_owned());
        self.upstream_id = Some(upstream_id.to_owned());
    }

    /// Remembers which target selection chose for this request.
    ///
    /// Called once, before the request is dispatched, so every ending names
    /// the target it was using: a connect failure, a missed deadline, and a
    /// client that leaves mid-body all report it. The target is kept on the
    /// record rather than passed through [`Ending`] because selection happens
    /// inside the forwarding path, below the point where the ending is
    /// decided, and because the same value has to reach the forwarded-body
    /// ending, which is emitted from [`RecordedStream`] much later.
    pub(crate) fn selected(&mut self, target: &str) {
        self.target = Some(target.to_owned());
    }

    /// A shared counter for request-body bytes forwarded upstream.
    pub(crate) fn bytes_in(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.bytes_in)
    }

    /// Counts the outcome and emits the one structured event for this request.
    ///
    /// The path is deliberately absent: it can carry tokens, and the route
    /// identifier is the stable, bounded label.
    ///
    /// The chosen target is not part of [`Ending`]: it comes from whatever
    /// [`selected`] recorded, so a request that never got as far as selection
    /// reports `-` rather than making every caller supply a placeholder.
    ///
    /// [`selected`]: RequestRecord::selected
    pub(crate) fn finish(mut self, ending: &Ending<'_>) {
        self.finished = true;
        self.emit(
            ending.route_id,
            ending.upstream_id,
            ending.status.as_u16(),
            ending.outcome,
            ending.bytes_out,
            ending.upstream_ttfb,
        );
    }

    fn emit(
        &self,
        route_id: &str,
        upstream_id: &str,
        status: u16,
        outcome: &'static str,
        bytes_out: u64,
        upstream_ttfb: Option<Duration>,
    ) {
        if let Some(outcome) = Outcome::from_code(outcome) {
            self.counters.record(outcome);
        }

        tracing::info!(
            request_id = %self.request_id,
            route_id = %route_id,
            upstream_id = %upstream_id,
            // `-` where no target was chosen, the same way `route_id` reports a
            // request that never routed. The name is not `target`, which the
            // subscriber already uses for the emitting module.
            upstream_target = self.target.as_deref().unwrap_or("-"),
            method = %self.method,
            status = status,
            duration_ms = millis(self.started.elapsed()),
            upstream_ttfb_ms = upstream_ttfb.map(millis),
            bytes_in = self.bytes_in.load(Ordering::Relaxed),
            bytes_out = bytes_out,
            outcome = %outcome,
            "request completed"
        );
    }
}

impl Drop for RequestRecord {
    fn drop(&mut self) {
        if self.finished {
            return;
        }

        // The handler was dropped mid-request: the connection is gone and no
        // response was produced.
        self.emit(
            self.route_id.as_deref().unwrap_or("-"),
            self.upstream_id.as_deref().unwrap_or("-"),
            CLIENT_CLOSED_REQUEST,
            "client_abort",
            0,
            None,
        );
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// A forwarded exchange whose outcome is decided by its response body.
#[derive(Debug)]
pub(crate) struct Exchange {
    pub record: RequestRecord,
    pub route_id: String,
    pub upstream_id: String,
    pub status: StatusCode,
    pub retried: bool,
    pub upstream_ttfb: Duration,
    /// The declared response length, when one is forwarded.
    pub declared_length: Option<u64>,
    /// `false` for `HEAD` and for statuses that never carry a body; the HTTP
    /// layer drops such a body without reading it.
    pub body_expected: bool,
    /// The connection's response throughput floor, when one is configured.
    ///
    /// A connection the floor cut and one the client abandoned both end as a
    /// response that stopped mid-stream; this is what tells them apart.
    pub floor: Option<crate::throughput::ResponseFloor>,
}

/// A response stream that reports how the exchange ended when it is dropped.
#[derive(Debug)]
pub(crate) struct RecordedStream<S> {
    inner: Pin<Box<S>>,
    exchange: Option<Exchange>,
    bytes_out: u64,
    ended: bool,
    failed: bool,
}

impl<S> RecordedStream<S> {
    pub(crate) fn new(inner: S, exchange: Exchange) -> Self {
        Self {
            inner: Box::pin(inner),
            exchange: Some(exchange),
            bytes_out: 0,
            ended: false,
            failed: false,
        }
    }
}

// The boxed stream is already pinned; the rest is plain state.
impl<S> Unpin for RecordedStream<S> {}

impl<S, E> Stream for RecordedStream<S>
where
    S: Stream<Item = Result<Bytes, E>>,
{
    type Item = Result<Bytes, E>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let item = this.inner.as_mut().poll_next(cx);

        match &item {
            Poll::Ready(Some(Ok(chunk))) => {
                this.bytes_out = this
                    .bytes_out
                    .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
            }
            Poll::Ready(Some(Err(_))) => this.failed = true,
            Poll::Ready(None) => this.ended = true,
            Poll::Pending => {}
        }

        item
    }
}

impl<S> Drop for RecordedStream<S> {
    fn drop(&mut self) {
        let Some(exchange) = self.exchange.take() else {
            return;
        };

        // With a declared length the HTTP layer stops reading once every byte
        // is written, so the stream is dropped without ever yielding its end.
        let complete = self.ended
            || !exchange.body_expected
            || exchange.declared_length == Some(self.bytes_out);

        // The floor comes first: the gateway cut this connection itself, so
        // whatever else the exchange looked like, that is how it ended. The
        // response head was sent long before, so no status accompanies it.
        let too_slow = exchange
            .floor
            .as_ref()
            .is_some_and(crate::throughput::ResponseFloor::was_cut);

        let outcome = if too_slow {
            "client_too_slow"
        } else if self.failed {
            "upstream_abort"
        } else if !complete {
            "client_abort"
        } else if exchange.retried {
            "forwarded_after_retry"
        } else {
            "forwarded"
        };

        exchange.record.finish(&Ending {
            route_id: &exchange.route_id,
            upstream_id: &exchange.upstream_id,
            status: exchange.status,
            outcome,
            bytes_out: self.bytes_out,
            upstream_ttfb: Some(exchange.upstream_ttfb),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Poll};
    use std::time::{Duration, Instant};

    use axum::body::Bytes;
    use futures_core::Stream;
    use http::{Method, StatusCode};

    use super::{Exchange, RecordedStream, RequestRecord};
    use crate::telemetry::counters::{Counters, Outcome};

    /// A stream over fixed items, so each ending can be staged exactly.
    struct Items(VecDeque<Result<Bytes, &'static str>>);

    impl Stream for Items {
        type Item = Result<Bytes, &'static str>;

        fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.0.pop_front())
        }
    }

    fn stream(
        items: &[Result<&'static str, &'static str>],
        counters: &Arc<Counters>,
        declared_length: Option<u64>,
        body_expected: bool,
    ) -> RecordedStream<Items> {
        stream_floored(items, counters, declared_length, body_expected, None)
    }

    fn stream_floored(
        items: &[Result<&'static str, &'static str>],
        counters: &Arc<Counters>,
        declared_length: Option<u64>,
        body_expected: bool,
        floor: Option<crate::throughput::ResponseFloor>,
    ) -> RecordedStream<Items> {
        let items = items
            .iter()
            .map(|item| item.map(|chunk| Bytes::from_static(chunk.as_bytes())))
            .collect();

        RecordedStream::new(
            Items(items),
            Exchange {
                record: RequestRecord::new(
                    "req-1".to_owned(),
                    Method::GET,
                    Instant::now(),
                    Arc::clone(counters),
                ),
                route_id: "route".to_owned(),
                upstream_id: "upstream".to_owned(),
                status: StatusCode::OK,
                retried: false,
                upstream_ttfb: Duration::ZERO,
                declared_length,
                body_expected,
                floor,
            },
        )
    }

    async fn next<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
        std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
    }

    fn counted(counters: &Counters, code: &str) -> u64 {
        counters
            .snapshot()
            .outcomes
            .iter()
            .find(|entry| entry.outcome == code)
            .map_or(0, |entry| entry.count)
    }

    /// Regression for #311: a request whose handler was dropped before it had
    /// a response was counted as started and never logged or given an outcome.
    #[test]
    fn a_record_dropped_without_an_ending_is_a_client_abort() {
        let counters = Arc::new(Counters::new());
        let mut record = RequestRecord::new(
            "req-1".to_owned(),
            Method::POST,
            Instant::now(),
            Arc::clone(&counters),
        );
        record.routed("route", "upstream");

        drop(record);

        assert_eq!(counted(&counters, "client_abort"), 1);
    }

    /// The chosen target is a log field and not a counter dimension, so
    /// recording one must leave the counters exactly as they were: the same
    /// fixed list of outcome series, one of them incremented.
    #[test]
    fn a_recorded_target_adds_no_counter_series() {
        let counters = Arc::new(Counters::new());
        let mut record = RequestRecord::new(
            "req-1".to_owned(),
            Method::GET,
            Instant::now(),
            Arc::clone(&counters),
        );
        record.routed("route", "upstream");
        record.selected("http://a.test/");

        record.finish(&super::Ending {
            route_id: "route",
            upstream_id: "upstream",
            status: StatusCode::OK,
            outcome: "forwarded",
            bytes_out: 0,
            upstream_ttfb: None,
        });

        let snapshot = counters.snapshot();
        assert_eq!(
            snapshot.outcomes.len(),
            Outcome::ALL.len(),
            "the outcome list is the whole cardinality"
        );
        assert_eq!(counted(&counters, "forwarded"), 1);
    }

    #[test]
    fn a_finished_record_is_counted_once() {
        let counters = Arc::new(Counters::new());
        let record = RequestRecord::new(
            "req-1".to_owned(),
            Method::GET,
            Instant::now(),
            Arc::clone(&counters),
        );

        record.finish(&super::Ending {
            route_id: "-",
            upstream_id: "-",
            status: StatusCode::NOT_FOUND,
            outcome: "route_not_found",
            bytes_out: 0,
            upstream_ttfb: None,
        });

        assert_eq!(counted(&counters, "route_not_found"), 1);
        assert_eq!(counted(&counters, "client_abort"), 0);
    }

    #[tokio::test]
    async fn nothing_is_counted_until_the_stream_is_dropped() {
        let counters = Arc::new(Counters::new());
        let mut body = stream(&[Ok("ab"), Ok("cd")], &counters, None, true);

        while next(&mut body).await.is_some() {}
        assert_eq!(counted(&counters, "forwarded"), 0, "the body still exists");

        drop(body);
        assert_eq!(counted(&counters, "forwarded"), 1);
    }

    /// Regression for #207: a response abandoned mid-stream was counted as
    /// `forwarded`, because the outcome was recorded when headers arrived.
    #[tokio::test]
    async fn a_stream_dropped_before_its_end_is_a_client_abort() {
        let counters = Arc::new(Counters::new());
        let mut body = stream(&[Ok("ab"), Ok("cd")], &counters, None, true);

        let _ = next(&mut body).await;
        drop(body);

        assert_eq!(counted(&counters, "client_abort"), 1);
        assert_eq!(counted(&counters, "forwarded"), 0);
    }

    /// A connection the throughput floor cut is not the same event as a client
    /// that left, and ADR-0023 gives it its own outcome.
    #[tokio::test]
    async fn a_stream_cut_by_the_throughput_floor_is_client_too_slow() {
        let counters = Arc::new(Counters::new());
        let floor = crate::throughput::ResponseFloor::new();
        let mut body = stream_floored(
            &[Ok("ab"), Ok("cd")],
            &counters,
            None,
            true,
            Some(floor.clone()),
        );

        let _ = next(&mut body).await;
        // What the stream does when the client misses the floor.
        floor.record_cut();
        drop(body);

        assert_eq!(counted(&counters, "client_too_slow"), 1);
        assert_eq!(
            counted(&counters, "client_abort"),
            0,
            "the floor's cut must not be reported as the client leaving"
        );
    }

    /// With a floor configured but never missed, nothing changes.
    #[tokio::test]
    async fn a_floor_that_was_never_missed_leaves_the_outcome_alone() {
        let counters = Arc::new(Counters::new());
        let floor = crate::throughput::ResponseFloor::new();
        let mut body = stream_floored(
            &[Ok("ab"), Ok("cd")],
            &counters,
            None,
            true,
            Some(floor.clone()),
        );

        while next(&mut body).await.is_some() {}
        drop(body);

        assert_eq!(counted(&counters, "forwarded"), 1);
        assert_eq!(counted(&counters, "client_too_slow"), 0);
    }

    #[tokio::test]
    async fn a_stream_error_is_an_upstream_abort() {
        let counters = Arc::new(Counters::new());
        let mut body = stream(&[Ok("ab"), Err("reset")], &counters, None, true);

        while next(&mut body).await.is_some() {}
        drop(body);

        assert_eq!(counted(&counters, "upstream_abort"), 1);
        assert_eq!(counted(&counters, "forwarded"), 0);
    }

    #[tokio::test]
    async fn a_declared_length_fully_written_is_complete_without_an_end() {
        let counters = Arc::new(Counters::new());
        let mut body = stream(&[Ok("ab"), Ok("cd")], &counters, Some(4), true);

        // The HTTP layer reads exactly the declared bytes, then drops the body.
        let _ = next(&mut body).await;
        let _ = next(&mut body).await;
        drop(body);

        assert_eq!(counted(&counters, "forwarded"), 1);
    }

    #[tokio::test]
    async fn a_declared_length_cut_short_is_a_client_abort() {
        let counters = Arc::new(Counters::new());
        let mut body = stream(&[Ok("ab"), Ok("cd")], &counters, Some(4), true);

        let _ = next(&mut body).await;
        drop(body);

        assert_eq!(counted(&counters, "client_abort"), 1);
    }

    #[tokio::test]
    async fn a_body_that_is_never_read_for_head_is_complete() {
        let counters = Arc::new(Counters::new());
        let body = stream(&[], &counters, Some(5), false);

        drop(body);

        assert_eq!(counted(&counters, "forwarded"), 1);
    }
}
