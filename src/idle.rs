//! Per-operation idle deadlines at the I/O layer.
//!
//! `HTTP_CONTRACT.md` requires `read_idle` and `write_idle` to bound the actual
//! reads and writes, not the time around a request future. This wrapper sits
//! between the socket and Hyper. A deadline runs **only while an operation is
//! pending**: a write that completes promptly never fails, however long the
//! connection was quiet before it. Expiry surfaces as an I/O error, so the
//! connection is aborted mid-stream.
//!
//! The read side needs two refinements, because Hyper keeps a read pending for
//! the whole life of a connection in order to notice a disconnect:
//!
//! - bytes written to the client count as activity, so a response that keeps
//!   flowing is never cut by `read_idle`;
//! - while the handler is waiting for the upstream and the request body has
//!   been fully received, the client owes nothing and the read deadline is
//!   suspended ([`ReadIdleGate`]). That wait is bounded by `upstream_ttfb`.
//!
//! Between requests the pending read is the keep-alive wait, so an idle
//! connection is closed after `read_idle`.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Bytes;
use hyper::body::{Body, Frame, SizeHint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

/// Tells the stream whether the client currently owes the gateway bytes.
///
/// One gate is shared by a connection's stream and its request service. The
/// read deadline is suspended while a request is being handled **and** its body
/// has been fully received.
#[derive(Debug, Clone, Default)]
pub struct ReadIdleGate(Arc<GateState>);

#[derive(Debug, Default)]
struct GateState {
    awaiting_response: AtomicBool,
    body_done: AtomicBool,
}

impl ReadIdleGate {
    /// Creates a gate with the deadline active.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the start of request handling.
    pub fn request_started(&self, body_done: bool) {
        self.0.body_done.store(body_done, Ordering::Release);
        self.0.awaiting_response.store(true, Ordering::Release);
    }

    /// Marks that the request body ended, failed, or was dropped.
    pub fn body_finished(&self) {
        self.0.body_done.store(true, Ordering::Release);
    }

    /// Marks that the handler produced its response.
    pub fn response_ready(&self) {
        self.0.awaiting_response.store(false, Ordering::Release);
    }

    fn is_suspended(&self) -> bool {
        self.0.awaiting_response.load(Ordering::Acquire) && self.0.body_done.load(Ordering::Acquire)
    }
}

/// A request body that reports its end to a [`ReadIdleGate`].
#[derive(Debug)]
pub struct GatedBody<B> {
    inner: B,
    gate: ReadIdleGate,
}

impl<B> GatedBody<B> {
    /// Wraps `inner` so `gate` learns when the body is finished.
    #[must_use]
    pub fn new(inner: B, gate: ReadIdleGate) -> Self {
        Self { inner, gate }
    }
}

impl<B> Drop for GatedBody<B> {
    fn drop(&mut self) {
        self.gate.body_finished();
    }
}

impl<B> Body for GatedBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let frame = Pin::new(&mut this.inner).poll_frame(cx);

        if matches!(frame, Poll::Ready(None | Some(Err(_)))) {
            this.gate.body_finished();
        }

        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// One direction's deadline: armed when an operation starts waiting.
#[derive(Debug)]
struct IdleTimer {
    idle: Duration,
    sleep: Pin<Box<Sleep>>,
    /// When the current wait began, or when bytes last moved during it.
    waiting_since: Option<Instant>,
}

impl IdleTimer {
    fn new(idle: Duration) -> Self {
        Self {
            idle,
            sleep: Box::pin(tokio::time::sleep(idle)),
            waiting_since: None,
        }
    }

    fn clear(&mut self) {
        self.waiting_since = None;
    }

    /// Restarts the wait if one is in progress.
    fn touch(&mut self) {
        if self.waiting_since.is_some() {
            self.waiting_since = Some(Instant::now());
        }
    }

    /// Call when the operation is pending. Returns `true` once it has been
    /// pending, without activity, for the whole idle bound.
    fn expired(&mut self, cx: &mut Context<'_>) -> bool {
        let since = match self.waiting_since {
            Some(since) => since,
            None => {
                let now = Instant::now();
                self.waiting_since = Some(now);
                self.sleep.as_mut().reset(due(now, self.idle));
                now
            }
        };

        loop {
            if self.sleep.as_mut().poll(cx).is_pending() {
                return false;
            }

            let due = due(since, self.idle);
            if Instant::now() >= due {
                self.waiting_since = None;
                return true;
            }

            // Activity moved the bound since the sleep was armed.
            self.sleep.as_mut().reset(due);
        }
    }
}

/// `start + idle`, saturating far in the future instead of overflowing.
fn due(start: Instant, idle: Duration) -> Instant {
    const FAR: Duration = Duration::from_secs(60 * 60 * 24 * 365 * 30);
    start
        .checked_add(idle)
        .unwrap_or_else(|| start.checked_add(FAR).unwrap_or(start))
}

/// Wraps a stream and aborts a read or write that stays idle too long.
#[derive(Debug)]
pub struct IdleTimeoutStream<S> {
    inner: S,
    read: IdleTimer,
    write: IdleTimer,
    gate: ReadIdleGate,
}

impl<S> IdleTimeoutStream<S> {
    /// Wraps `inner` with the two idle bounds.
    #[must_use]
    pub fn new(inner: S, read_idle: Duration, write_idle: Duration, gate: ReadIdleGate) -> Self {
        Self {
            inner,
            read: IdleTimer::new(read_idle),
            write: IdleTimer::new(write_idle),
            gate,
        }
    }

    /// Applies the write deadline to one write-side poll result.
    fn after_write<T>(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        match result {
            Poll::Ready(result) => {
                self.write.clear();
                Poll::Ready(result)
            }
            Poll::Pending if self.write.expired(cx) => {
                Poll::Ready(Err(timed_out("write idle timeout")))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

fn timed_out(operation: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, operation)
}

impl<S: AsyncRead + Unpin> AsyncRead for IdleTimeoutStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();

        match Pin::new(&mut this.inner).poll_read(cx, buffer) {
            Poll::Ready(result) => {
                this.read.clear();
                Poll::Ready(result)
            }
            Poll::Pending if this.gate.is_suspended() => {
                this.read.clear();
                Poll::Pending
            }
            Poll::Pending if this.read.expired(cx) => {
                Poll::Ready(Err(timed_out("read idle timeout")))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for IdleTimeoutStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_write(cx, buffer);

        // Bytes reaching the client are activity for the pending read too.
        if matches!(result, Poll::Ready(Ok(written)) if written > 0) {
            this.read.touch();
        }

        this.after_write(cx, result)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_flush(cx);
        this.after_write(cx, result)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_shutdown(cx);
        this.after_write(cx, result)
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    use super::{IdleTimeoutStream, ReadIdleGate};

    const IDLE: Duration = Duration::from_secs(30);
    const LONG: Duration = Duration::from_secs(3600);

    #[tokio::test(start_paused = true)]
    async fn a_stalled_read_aborts_at_the_deadline() {
        let (input, _peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        let mut buffer = [0u8; 1];
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("a stalled read must fail");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_write_aborts_at_the_deadline() {
        // Capacity one, and the peer never reads: the second byte cannot move.
        let (output, _peer) = duplex(1);
        let mut stream = IdleTimeoutStream::new(output, LONG, IDLE, ReadIdleGate::new());

        stream
            .write_all(b"a")
            .await
            .expect("the buffered byte is accepted");
        let started = tokio::time::Instant::now();

        let error = stream
            .write_all(b"b")
            .await
            .expect_err("a stalled write must fail");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);
    }

    /// Regression for #197: the deadline ran from the last successful write, so
    /// a prompt write after a quiet period failed.
    #[tokio::test(start_paused = true)]
    async fn a_prompt_write_after_a_long_quiet_period_succeeds() {
        let (output, mut peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(output, LONG, IDLE, ReadIdleGate::new());

        stream.write_all(b"a").await.expect("the first write");
        tokio::time::advance(IDLE * 3).await;
        stream
            .write_all(b"b")
            .await
            .expect("a write that is not stalled must not time out");

        let mut buffer = [0u8; 2];
        peer.read_exact(&mut buffer)
            .await
            .expect("both bytes arrive");
        assert_eq!(&buffer, b"ab");
    }

    /// Regression for #197: a response longer than `read_idle` was cut although
    /// bytes kept flowing to the client.
    #[tokio::test(start_paused = true)]
    async fn a_pending_read_survives_while_writes_make_progress() {
        let (stream, mut peer) = duplex(64);
        let stream = IdleTimeoutStream::new(stream, IDLE, LONG, ReadIdleGate::new());
        let (mut reader, mut writer) = tokio::io::split(stream);

        let read = tokio::spawn(async move {
            let mut buffer = [0u8; 1];
            reader.read(&mut buffer).await
        });

        // Ten writes, each well inside the bound, spanning five times the bound.
        for _ in 0..10 {
            tokio::time::advance(IDLE / 2).await;
            writer.write_all(b"x").await.expect("the write moves");
            let mut buffer = [0u8; 1];
            peer.read_exact(&mut buffer)
                .await
                .expect("the byte arrives");
        }
        assert!(!read.is_finished(), "the read must still be waiting");

        // Once writes stop, the same read times out one bound later.
        let started = tokio::time::Instant::now();
        let error = read
            .await
            .expect("the read task completes")
            .expect_err("no activity in either direction must time out");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn the_read_deadline_is_suspended_while_the_upstream_is_awaited() {
        let (input, mut peer) = duplex(64);
        let gate = ReadIdleGate::new();
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, gate.clone());

        // A bodyless request is being handled: the client owes nothing.
        gate.request_started(true);
        let mut buffer = [0u8; 1];
        let waited = tokio::time::timeout(IDLE * 4, stream.read(&mut buffer)).await;
        assert!(waited.is_err(), "a suspended read must keep waiting");

        // The response is ready: the bound applies again, from now.
        gate.response_ready();
        let started = tokio::time::Instant::now();
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("the keep-alive wait is bounded");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);

        drop(peer.shutdown().await);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unfinished_request_body_keeps_the_read_deadline() {
        let (input, _peer) = duplex(64);
        let gate = ReadIdleGate::new();
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, gate.clone());

        // The upload is still in flight, so a stalled client must time out.
        gate.request_started(false);
        let mut buffer = [0u8; 1];
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("a stalled upload must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
