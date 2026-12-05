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
#[derive(Debug)]
pub(crate) struct RequestRecord {
    request_id: String,
    method: Method,
    started: Instant,
    counters: Arc<Counters>,
    bytes_in: Arc<AtomicU64>,
}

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
        }
    }

    /// A shared counter for request-body bytes forwarded upstream.
    pub(crate) fn bytes_in(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.bytes_in)
    }

    /// Counts the outcome and emits the one structured event for this request.
    ///
    /// The path is deliberately absent: it can carry tokens, and the route
    /// identifier is the stable, bounded label.
    pub(crate) fn finish(self, ending: &Ending<'_>) {
        if let Some(outcome) = Outcome::from_code(ending.outcome) {
            self.counters.record(outcome);
        }

        tracing::info!(
            request_id = %self.request_id,
            route_id = %ending.route_id,
            upstream_id = %ending.upstream_id,
            method = %self.method,
            status = ending.status.as_u16(),
            duration_ms = millis(self.started.elapsed()),
            upstream_ttfb_ms = ending.upstream_ttfb.map(millis),
            bytes_in = self.bytes_in.load(Ordering::Relaxed),
            bytes_out = ending.bytes_out,
            outcome = %ending.outcome,
            "request completed"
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

        let outcome = if self.failed {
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
    use crate::telemetry::counters::Counters;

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
