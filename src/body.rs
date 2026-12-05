//! Request-body limiting.
//!
//! The cap is enforced in two places: a declared `Content-Length` is refused
//! before forwarding, and a streaming body is cut off the moment it exceeds the
//! cap. The second case surfaces as a body-stream error, which aborts the
//! upstream request instead of buffering more bytes.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};

use axum::body::{Body, Bytes};
use futures_core::Stream;

/// The configured request-body cap was exceeded while streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyTooLarge;

impl fmt::Display for BodyTooLarge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("request body exceeded the configured limit")
    }
}

impl std::error::Error for BodyTooLarge {}

/// Wraps `body` so it fails once more than `max` bytes have been produced.
///
/// Every byte passed on is added to `forwarded`, for the access event.
pub fn limit_body(body: Body, max: u64, forwarded: Arc<AtomicU64>) -> Body {
    Body::from_stream(LimitedBody {
        inner: Box::pin(body.into_data_stream()),
        remaining: max,
        finished: false,
        forwarded,
    })
}

/// A stream that yields at most `max` bytes, then one error.
#[derive(Debug)]
struct LimitedBody<S> {
    inner: Pin<Box<S>>,
    remaining: u64,
    finished: bool,
    forwarded: Arc<AtomicU64>,
}

// Only the boxed stream is pinned; the counter is plain state.
impl<S> Unpin for LimitedBody<S> {}

impl<S> Stream for LimitedBody<S>
where
    S: Stream<Item = Result<Bytes, axum::Error>>,
{
    type Item = Result<Bytes, BodyTooLarge>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        if this.finished {
            return Poll::Ready(None);
        }

        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if u64::try_from(chunk.len()).unwrap_or(u64::MAX) > this.remaining {
                    this.finished = true;
                    return Poll::Ready(Some(Err(BodyTooLarge)));
                }

                let length = u64::try_from(chunk.len()).unwrap_or(0);
                this.remaining -= length;
                this.forwarded.fetch_add(length, Ordering::Relaxed);
                Poll::Ready(Some(Ok(chunk)))
            }
            // An inner failure is already a failed request; the cap adds no
            // information, so end the stream without inventing a second error.
            Poll::Ready(Some(Err(_))) | Poll::Ready(None) => {
                this.finished = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}
