//! Request-body limiting.
//!
//! The cap is enforced in two places: a declared `Content-Length` is refused
//! before forwarding, and a streaming body is cut off the moment it exceeds the
//! cap. The second case surfaces as a body-stream error, which aborts the
//! upstream request instead of buffering more bytes.
//!
//! A body that fails on the client side is also an error here, never an end of
//! stream. Ending the stream would make the outbound request well formed, and
//! the upstream would process a partial upload as if it were complete.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};

use axum::BoxError;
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

/// The client's request body failed before it was complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyAborted;

impl fmt::Display for BodyAborted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the request body ended before it was complete")
    }
}

impl std::error::Error for BodyAborted {}

/// The client stopped sending its request body for longer than `read_idle`.
///
/// Kept apart from [`BodyAborted`] because the two have opposite remedies. A
/// stall usually means `read_idle` is tighter than the clients in front of the
/// gateway, which is a tuning problem; an abort is the client or the network.
/// Both were logged `client_abort` until #322, so an operator could not tell
/// which they had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyStalled;

impl fmt::Display for BodyStalled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "client stopped sending the request body")
    }
}

impl std::error::Error for BodyStalled {}

/// True when an idle bound produced this error.
///
/// The idle wrappers report an `io::Error` of kind `TimedOut`, which arrives
/// here wrapped by hyper and axum, so the whole chain is walked.
fn caused_by_idle_timeout(error: &axum::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);

    while let Some(current) = source {
        if current
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::TimedOut)
        {
            return true;
        }
        source = current.source();
    }

    false
}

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

/// A stream that yields at most `max` bytes, and one error if the body is too
/// large or was cut short.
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
    type Item = Result<Bytes, BoxError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        if this.finished {
            return Poll::Ready(None);
        }

        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if u64::try_from(chunk.len()).unwrap_or(u64::MAX) > this.remaining {
                    this.finished = true;
                    return Poll::Ready(Some(Err(BodyTooLarge.into())));
                }

                let length = u64::try_from(chunk.len()).unwrap_or(0);
                this.remaining -= length;
                this.forwarded.fetch_add(length, Ordering::Relaxed);
                Poll::Ready(Some(Ok(chunk)))
            }
            // The client went away, stalled, or sent a malformed body. This
            // must stay an error: a clean end would complete the upstream
            // request. Which of the three it was is kept, because the cause is
            // what an operator acts on.
            Poll::Ready(Some(Err(error))) => {
                this.finished = true;
                if caused_by_idle_timeout(&error) {
                    Poll::Ready(Some(Err(BodyStalled.into())))
                } else {
                    Poll::Ready(Some(Err(BodyAborted.into())))
                }
            }
            Poll::Ready(None) => {
                this.finished = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A stream whose first item was already taken, put back in front of it.
///
/// The gateway polls an upstream response body once before it commits to a
/// status, so that a body already known to be broken is answered rather than
/// relayed (#330). Whatever that poll produced has to go back to the stream,
/// which is what this does.
///
/// `inner` is `None` when that poll ended the stream, so a finished stream is
/// never polled again.
#[derive(Debug)]
pub struct Prepended<S, I> {
    first: Option<I>,
    inner: Option<Pin<Box<S>>>,
}

impl<S, I> Prepended<S, I> {
    /// Puts `first`, if any, in front of `inner`.
    #[must_use]
    pub fn new(first: Option<I>, inner: Option<Pin<Box<S>>>) -> Self {
        Self { first, inner }
    }
}

// The boxed stream is already pinned; the buffered item is plain state.
impl<S, I> Unpin for Prepended<S, I> {}

impl<S, I> Stream for Prepended<S, I>
where
    S: Stream<Item = I>,
{
    type Item = I;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<I>> {
        let this = self.get_mut();

        if let Some(first) = this.first.take() {
            return Poll::Ready(Some(first));
        }

        match this.inner.as_mut() {
            Some(inner) => inner.as_mut().poll_next(context),
            None => Poll::Ready(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    use std::task::{Context, Poll};

    use axum::body::Bytes;
    use futures_core::Stream;

    use super::{BodyAborted, BodyTooLarge, LimitedBody};

    struct Items(VecDeque<Result<&'static str, ()>>);

    impl Stream for Items {
        type Item = Result<Bytes, axum::Error>;

        fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.0.pop_front().map(|item| {
                item.map(Bytes::from_static_str)
                    .map_err(|()| axum::Error::new(std::io::Error::other("client reset")))
            }))
        }
    }

    trait FromStaticStr {
        fn from_static_str(text: &'static str) -> Self;
    }

    impl FromStaticStr for Bytes {
        fn from_static_str(text: &'static str) -> Self {
            Bytes::from_static(text.as_bytes())
        }
    }

    fn limited(items: &[Result<&'static str, ()>], max: u64) -> LimitedBody<Items> {
        LimitedBody {
            inner: Box::pin(Items(items.iter().copied().collect())),
            remaining: max,
            finished: false,
            forwarded: Arc::new(AtomicU64::new(0)),
        }
    }

    async fn next<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
        std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
    }

    #[tokio::test]
    async fn a_complete_body_ends_cleanly() {
        let mut body = limited(&[Ok("ab"), Ok("cd")], 10);

        assert!(matches!(next(&mut body).await, Some(Ok(_))));
        assert!(matches!(next(&mut body).await, Some(Ok(_))));
        assert!(next(&mut body).await.is_none());
    }

    /// A body cut short on the client side must not look complete.
    #[tokio::test]
    async fn a_client_failure_is_an_error_not_an_end_of_stream() {
        let mut body = limited(&[Ok("ab"), Err(())], 10);

        assert!(matches!(next(&mut body).await, Some(Ok(_))));
        let error = next(&mut body)
            .await
            .expect("the failure is an item, not the end")
            .expect_err("the failure is an error");
        assert!(error.downcast_ref::<BodyAborted>().is_some());
        assert!(next(&mut body).await.is_none(), "the stream is fused");
    }

    #[tokio::test]
    async fn a_body_over_the_cap_is_too_large() {
        let mut body = limited(&[Ok("ab"), Ok("cd")], 3);

        assert!(matches!(next(&mut body).await, Some(Ok(_))));
        let error = next(&mut body)
            .await
            .expect("the overflow is an item")
            .expect_err("the overflow is an error");
        assert!(error.downcast_ref::<BodyTooLarge>().is_some());
    }
}
