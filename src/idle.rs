//! Per-operation idle deadlines at the I/O layer.
//!
//! `HTTP_CONTRACT.md` requires `read_idle` and `write_idle` to bound the actual
//! reads and writes, not the time around a request future. This wrapper sits
//! between the socket and Hyper. A deadline runs **only while an operation is
//! pending**: a write that completes promptly never fails, however long the
//! connection was quiet before it. Expiry surfaces as an I/O error, so the
//! connection is aborted mid-stream.
//!
//! The read side needs a refinement, because Hyper keeps a read pending for
//! the whole life of a connection in order to notice a disconnect. Once the
//! request body has been fully received the client owes nothing until the
//! exchange ends, so the client read deadline is suspended ([`ReadIdleGate`]).
//! What bounds that period instead:
//!
//! - waiting for upstream response headers: `upstream_ttfb`;
//! - a response body that stops arriving from the upstream: `read_idle`, on
//!   the upstream stream itself ([`IdleStream`]);
//! - a client that stops reading the response: `write_idle`, on the pending
//!   write.
//!
//! While a request body is still being uploaded the read deadline applies, and
//! bytes written to the client count as activity for it. Between requests the
//! pending read is the keep-alive wait, so an idle connection is closed after
//! `read_idle`.
//!
//! "Being uploaded" means the gateway has asked for body bytes and is waiting
//! for them. Before the forwarder first reads the body (the wait for a
//! capacity slot, the upstream connection), and between frames while it is
//! busy with the upstream, the client owes nothing it has been asked for, so
//! the deadline is suspended then too. Those waits have their own bounds:
//! `queue_wait`, `upstream_connect`, and `upstream_ttfb`.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::BoxError;
use axum::body::Bytes;
use futures_core::Stream;
use hyper::body::{Body, Frame, SizeHint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

use crate::throughput::{RateMeter, ResponseFloor};

/// Tells the stream whether the client currently owes the gateway bytes.
///
/// One gate is shared by a connection's stream and its request service. While
/// a request is in flight the read deadline runs only when the gateway is
/// waiting for request-body bytes it has asked for; it is suspended before the
/// body is first read, between frames, and from the end of the body until the
/// response body has been written or abandoned.
#[derive(Debug, Clone, Default)]
pub struct ReadIdleGate(Arc<GateState>);

#[derive(Debug, Default)]
struct GateState {
    in_flight: AtomicBool,
    body_done: AtomicBool,
    /// The last poll of the request body is still waiting for bytes.
    body_awaited: AtomicBool,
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
        self.0.body_awaited.store(false, Ordering::Release);
        self.0.in_flight.store(true, Ordering::Release);
    }

    /// Marks whether the gateway is waiting for request-body bytes.
    pub fn body_awaited(&self, awaited: bool) {
        self.0.body_awaited.store(awaited, Ordering::Release);
    }

    /// Marks that the request body ended, failed, or was dropped.
    pub fn body_finished(&self) {
        self.0.body_done.store(true, Ordering::Release);
    }

    /// Marks that the response body was fully written or abandoned.
    pub fn exchange_finished(&self) {
        self.0.in_flight.store(false, Ordering::Release);
    }

    fn is_suspended(&self) -> bool {
        self.0.in_flight.load(Ordering::Acquire)
            && (self.0.body_done.load(Ordering::Acquire)
                || !self.0.body_awaited.load(Ordering::Acquire))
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

        // Set before the poll, not after: the poll wakes the connection task,
        // which may look at the gate on another thread straight away. If it
        // saw "not awaited" it would park the read without a deadline.
        this.gate.body_awaited(true);
        let frame = Pin::new(&mut this.inner).poll_frame(cx);

        match frame {
            Poll::Pending => {}
            Poll::Ready(Some(Ok(_))) => this.gate.body_awaited(false),
            Poll::Ready(None | Some(Err(_))) => this.gate.body_finished(),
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

/// A response body that tells a [`ReadIdleGate`] when the exchange is over.
#[derive(Debug)]
pub struct GatedResponse<B> {
    inner: B,
    gate: ReadIdleGate,
}

impl<B> GatedResponse<B> {
    /// Wraps `inner` so `gate` learns when the body is dropped.
    #[must_use]
    pub fn new(inner: B, gate: ReadIdleGate) -> Self {
        Self { inner, gate }
    }
}

impl<B> Drop for GatedResponse<B> {
    fn drop(&mut self) {
        self.gate.exchange_finished();
    }
}

impl<B> Body for GatedResponse<B>
where
    B: Body + Unpin,
{
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.get_mut().inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// A body stream that fails when no item arrives for the idle bound.
///
/// This is `read_idle` for the upstream side: the gap between received
/// response chunks. The error aborts the client connection mid-stream, as any
/// other upstream body failure does.
#[derive(Debug)]
pub struct IdleStream<S> {
    inner: Pin<Box<S>>,
    timer: IdleTimer,
    finished: bool,
}

impl<S> IdleStream<S> {
    /// Wraps `inner` with the bound on the gap between items.
    #[must_use]
    pub fn new(inner: S, idle: Duration) -> Self {
        Self {
            inner: Box::pin(inner),
            timer: IdleTimer::new(idle),
            finished: false,
        }
    }
}

// The boxed stream is already pinned; the rest is plain state.
impl<S> Unpin for IdleStream<S> {}

impl<S, E> Stream for IdleStream<S>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: Into<BoxError>,
{
    type Item = Result<Bytes, BoxError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        if this.finished {
            return Poll::Ready(None);
        }

        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(item) => {
                this.timer.clear();
                this.finished = !matches!(item, Some(Ok(_)));
                Poll::Ready(item.map(|item| item.map_err(Into::into)))
            }
            Poll::Pending if this.timer.expired(cx) => {
                this.finished = true;
                Poll::Ready(Some(Err(timed_out("upstream read idle timeout").into())))
            }
            Poll::Pending => Poll::Pending,
        }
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
pub(crate) fn due(start: Instant, idle: Duration) -> Instant {
    const FAR: Duration = Duration::from_secs(60 * 60 * 24 * 365 * 30);
    start
        .checked_add(idle)
        .unwrap_or_else(|| start.checked_add(FAR).unwrap_or(start))
}

/// How long a closing connection keeps reading what the client still sends.
///
/// Closing a socket with unread inbound data makes the operating system reset
/// the connection, and a reset can destroy a response the client has not read
/// yet. That is the situation after an early answer such as a `413` sent while
/// the body is still arriving. So after the write side is shut down, inbound
/// bytes are read and discarded until the client closes or this much time has
/// passed. The bound is short and fixed: it gives the client time to read the
/// response, not a way to hold the connection open.
pub const LINGER: Duration = Duration::from_secs(1);

/// Where a connection is in its shutdown.
#[derive(Debug)]
enum Closing {
    /// Still open, or the write side is not shut down yet.
    Open,
    /// The write side is shut; inbound bytes are discarded until the deadline.
    Lingering(Pin<Box<tokio::time::Sleep>>),
    /// Nothing more to do.
    Done,
}

/// Wraps a stream and aborts a read or write that stays idle too long.
///
/// Shutting the stream down also lingers for up to [`LINGER`]; see there.
///
/// It is also where the minimum response throughput is measured, when one is
/// configured: this is the only layer that sees bytes reach the socket. See
/// [`crate::throughput`].
#[derive(Debug)]
pub struct IdleTimeoutStream<S> {
    inner: S,
    read: IdleTimer,
    write: IdleTimer,
    gate: ReadIdleGate,
    closing: Closing,
    /// The response throughput floor. `None` unless `min_response_rate` is
    /// set, which is what keeps the default off the write path entirely.
    floor: Option<Box<RateMeter>>,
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
            closing: Closing::Open,
            floor: None,
        }
    }

    /// Requires `rate` bytes per second of this client while a response is
    /// being written. A rate of `0` is off and installs nothing.
    #[must_use]
    pub fn with_rate_floor(mut self, rate: u64, floor: ResponseFloor) -> Self {
        self.floor = (rate > 0).then(|| Box::new(RateMeter::new(rate, floor)));
        self
    }

    /// Whether a throughput meter is installed, for the test that `0` is off.
    #[cfg(test)]
    pub(crate) fn meters_throughput(&self) -> bool {
        self.floor.is_some()
    }

    /// Applies the write deadline to a poll that proves the socket moved.
    ///
    /// Use this for a flush or a shutdown, never for a write: see
    /// [`Self::after_buffered_write`] for why.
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

    /// Applies the write deadline to a `poll_write`, which is not progress.
    ///
    /// This wrapper sits above the TLS layer, where `Ready(Ok(n))` from a
    /// write means the TLS layer took `n` bytes of plaintext into its own
    /// buffer -- not that the socket accepted anything. `tokio-rustls` says so
    /// itself: "it does not guarantee the final data to be sent. To be
    /// cautious, you must manually call `flush`."
    ///
    /// Clearing the deadline here is what let a client that stops reading hold
    /// the connection for a further period per frame the buffer still had room
    /// for, which #333 measured at 6005 ms against a 3 s bound. So a write
    /// never clears it; only a flush that completes does, because
    /// `Stream::poll_flush` drives `write_io` and that returns `Pending` on
    /// `WouldBlock` from the socket.
    ///
    /// A write that is itself `Pending` still arms the deadline: the TLS layer
    /// would not even buffer, so nothing is moving.
    fn after_buffered_write<T>(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        match result {
            Poll::Ready(result) => Poll::Ready(result),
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

/// The throughput floor's verdict on a write-path poll.
///
/// Returns the error to fail with when this client has missed the floor. The
/// connection is cut, as it is for a client that leaves: the response head has
/// long since been sent, so there is no status to answer with.
///
/// A poll that already failed is left alone. The connection is ending either
/// way, and the floor must not relabel another failure as a slow client.
fn too_slow<T>(
    floor: Option<&mut Box<RateMeter>>,
    cx: &mut Context<'_>,
    result: &Poll<io::Result<T>>,
) -> Option<Poll<io::Result<T>>> {
    if matches!(result, Poll::Ready(Err(_))) {
        return None;
    }

    floor
        .is_some_and(|meter| meter.observe(cx, result.is_pending()))
        .then(|| Poll::Ready(Err(timed_out("minimum response throughput"))))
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

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for IdleTimeoutStream<S> {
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

        if let (Some(meter), Poll::Ready(Ok(written))) = (this.floor.as_mut(), &result) {
            meter.wrote(*written);
        }
        if let Some(cut) = too_slow(this.floor.as_mut(), cx, &result) {
            return cut;
        }

        this.after_buffered_write(cx, result)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_flush(cx);

        // A flush that completes is the one poll that proves the socket took
        // what was written, so it is where those bytes count (#333).
        if let (Some(meter), Poll::Ready(Ok(()))) = (this.floor.as_mut(), &result) {
            meter.flushed();
        }
        if let Some(cut) = too_slow(this.floor.as_mut(), cx, &result) {
            return cut;
        }

        this.after_write(cx, result)
    }

    /// Shuts the write side down, then lingers: see [`LINGER`].
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();

        if matches!(this.closing, Closing::Open) {
            let result = Pin::new(&mut this.inner).poll_shutdown(cx);
            match this.after_write(cx, result) {
                Poll::Ready(Ok(())) => {
                    this.closing = Closing::Lingering(Box::pin(tokio::time::sleep(LINGER)));
                }
                Poll::Ready(Err(error)) => {
                    this.closing = Closing::Done;
                    return Poll::Ready(Err(error));
                }
                Poll::Pending => return Poll::Pending,
            }
        }

        if let Closing::Lingering(deadline) = &mut this.closing {
            let mut scratch = [0u8; 4096];

            loop {
                let mut buffer = ReadBuf::new(&mut scratch);
                match Pin::new(&mut this.inner).poll_read(cx, &mut buffer) {
                    // More of a request nobody will read: discard it.
                    Poll::Ready(Ok(())) if !buffer.filled().is_empty() => {
                        // A client that never stops sending must not keep
                        // this loop from seeing the deadline.
                        if deadline.as_mut().poll(cx).is_ready() {
                            break;
                        }
                    }
                    // The client closed, or the connection failed: either
                    // way there is nothing left to protect.
                    Poll::Ready(_) => break,
                    Poll::Pending => {
                        if deadline.as_mut().poll(cx).is_ready() {
                            break;
                        }
                        return Poll::Pending;
                    }
                }
            }

            this.closing = Closing::Done;
        }

        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    use super::{IdleStream, IdleTimeoutStream, LINGER, ReadIdleGate};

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

        // The exchange is over: the bound applies again, from now.
        gate.exchange_finished();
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

        // The upload is still in flight and the gateway is waiting for it, so
        // a stalled client must time out.
        gate.request_started(false);
        gate.body_awaited(true);
        let started = tokio::time::Instant::now();
        let mut buffer = [0u8; 1];
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("a stalled upload must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);
    }

    /// Regression for #308: the deadline ran while nothing had asked for the
    /// request body, so a wait for a slot or a connection reset the client.
    #[tokio::test(start_paused = true)]
    async fn a_body_nobody_has_asked_for_does_not_run_the_read_deadline() {
        let (input, _peer) = duplex(64);
        let gate = ReadIdleGate::new();
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, gate.clone());

        // A request with a body arrived; the forwarder has not read it yet.
        gate.request_started(false);
        let mut buffer = [0u8; 1];
        let waited = tokio::time::timeout(IDLE * 4, stream.read(&mut buffer)).await;
        assert!(waited.is_err(), "the read must keep waiting");

        // The forwarder asks for the body: the bound applies, from now.
        gate.body_awaited(true);
        let started = tokio::time::Instant::now();
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("a body that is asked for and does not come must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), IDLE);
    }

    /// A body that never produces a frame.
    struct NeverBody;

    impl hyper::body::Body for NeverBody {
        type Data = axum::body::Bytes;
        type Error = io::Error;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test(start_paused = true)]
    async fn polling_a_request_body_starts_the_read_deadline() {
        let (input, _peer) = duplex(64);
        let gate = ReadIdleGate::new();
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, gate.clone());
        gate.request_started(false);

        let mut body = super::GatedBody::new(NeverBody, gate.clone());
        let polled = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(
                hyper::body::Body::poll_frame(std::pin::Pin::new(&mut body), cx).is_pending(),
            )
        })
        .await;
        assert!(polled, "the body is waiting for bytes");

        let mut buffer = [0u8; 1];
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("an awaited body that does not come must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);

        // Dropping the body ends the wait for it.
        drop(body);
        let waited = tokio::time::timeout(IDLE * 4, stream.read(&mut buffer)).await;
        assert!(waited.is_err(), "nothing is owed after the body is gone");
    }

    /// A stream that yields its items, then stays pending for ever.
    struct ThenStall(std::collections::VecDeque<&'static str>);

    impl futures_core::Stream for ThenStall {
        type Item = Result<axum::body::Bytes, io::Error>;

        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            match self.0.pop_front() {
                Some(chunk) => std::task::Poll::Ready(Some(Ok(axum::body::Bytes::from(chunk)))),
                None => std::task::Poll::Pending,
            }
        }
    }

    async fn next<S: futures_core::Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut *stream).poll_next(cx)).await
    }

    /// Regression for #206: nothing bounded an upstream that sent headers, or
    /// part of a body, and then stalled.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_upstream_stream_fails_at_the_idle_bound_then_ends() {
        let mut stream = IdleStream::new(ThenStall(["a", "b"].into()), IDLE);

        assert!(matches!(next(&mut stream).await, Some(Ok(_))));
        assert!(matches!(next(&mut stream).await, Some(Ok(_))));

        let started = tokio::time::Instant::now();
        let error = next(&mut stream)
            .await
            .expect("the stall surfaces as an item")
            .expect_err("a stalled stream must fail");
        assert_eq!(started.elapsed(), IDLE);

        let error = error
            .downcast_ref::<io::Error>()
            .expect("the idle error is an I/O error");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(next(&mut stream).await.is_none(), "the stream is fused");
    }

    #[tokio::test(start_paused = true)]
    async fn the_gate_stays_suspended_until_the_response_body_is_dropped() {
        let (input, _peer) = duplex(64);
        let gate = ReadIdleGate::new();
        let mut stream = IdleTimeoutStream::new(input, IDLE, LONG, gate.clone());

        gate.request_started(true);
        let response = super::GatedResponse::new(axum::body::Body::empty(), gate.clone());

        let mut buffer = [0u8; 1];
        let waited = tokio::time::timeout(IDLE * 4, stream.read(&mut buffer)).await;
        assert!(waited.is_err(), "a streaming response suspends the bound");

        drop(response);
        let error = stream
            .read(&mut buffer)
            .await
            .expect_err("after the response the keep-alive wait is bounded");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    /// After shutdown the stream keeps reading until the client closes.
    #[tokio::test(start_paused = true)]
    async fn shutdown_discards_inbound_bytes_until_the_peer_closes() {
        let (input, mut peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(input, LONG, LONG, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        let client = tokio::spawn(async move {
            // More than the pipe holds: it only completes if it is drained.
            peer.write_all(&[b'x'; 1024])
                .await
                .expect("the gateway keeps reading");
            drop(peer);
        });

        stream.shutdown().await.expect("shutdown completes");

        client.await.expect("the client finished writing");
        assert!(
            started.elapsed() < LINGER,
            "a client that closes ends the linger early"
        );
    }

    /// A client that neither sends nor closes is released at the bound.
    #[tokio::test(start_paused = true)]
    async fn shutdown_stops_lingering_at_the_bound() {
        let (input, _peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(input, LONG, LONG, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        stream.shutdown().await.expect("shutdown completes");

        assert_eq!(started.elapsed(), LINGER);
    }

    /// A client that never stops sending cannot hold the connection open.
    #[tokio::test(start_paused = true)]
    async fn shutdown_is_bounded_against_a_client_that_keeps_sending() {
        let (input, mut peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(input, LONG, LONG, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        let client = tokio::spawn(async move {
            // One small write every 10 ms, for far longer than the bound.
            for _ in 0..1000 {
                if peer.write_all(b"more").await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });

        stream.shutdown().await.expect("shutdown completes");

        let elapsed = started.elapsed();
        assert!(
            elapsed >= LINGER && elapsed < LINGER + Duration::from_millis(100),
            "the linger must end at its bound, took {elapsed:?}"
        );
        client.abort();
    }

    /// A second call after the linger is finished returns at once.
    #[tokio::test(start_paused = true)]
    async fn shutdown_lingers_only_once() {
        let (input, _peer) = duplex(64);
        let mut stream = IdleTimeoutStream::new(input, LONG, LONG, ReadIdleGate::new());

        stream
            .shutdown()
            .await
            .expect("the first shutdown completes");
        let started = tokio::time::Instant::now();
        stream
            .shutdown()
            .await
            .expect("the second shutdown completes");

        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    /// Stands in for a TLS layer over a socket that is draining, just not
    /// instantly: every flush refuses once and then completes.
    ///
    /// This is what backpressure from a client that *is* reading looks like,
    /// and it is the case the #333 fix must not turn into a cut. Clearing the
    /// deadline on a completed flush rather than on a write is only safe if a
    /// client like this one keeps its connection however long the transfer
    /// takes in total.
    struct DrainingWriter {
        refusing: bool,
    }

    impl tokio::io::AsyncRead for DrainingWriter {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    impl tokio::io::AsyncWrite for DrainingWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buffer: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            std::task::Poll::Ready(Ok(buffer.len()))
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            if self.refusing {
                self.refusing = false;
                return std::task::Poll::Pending;
            }
            self.refusing = true;
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// #333, the other direction: a client that keeps draining is never cut,
    /// however long the whole transfer takes.
    ///
    /// Each round costs a full `write_idle` period, because the refused flush
    /// is woken by the deadline itself, so five rounds run well past the bound
    /// in total. Nothing is cut, because a flush that completes clears the
    /// deadline and the next round starts from zero. This is the assumption
    /// the fix rests on: clearing on flush catches a stalled client without
    /// turning a slow one into a false positive.
    #[tokio::test(start_paused = true)]
    async fn a_client_that_keeps_draining_is_never_cut() {
        let mut stream = IdleTimeoutStream::new(
            DrainingWriter { refusing: true },
            LONG,
            WRITE,
            ReadIdleGate::new(),
        );
        let started = tokio::time::Instant::now();

        for round in 0..5 {
            stream
                .write_all(b"frame")
                .await
                .unwrap_or_else(|error| panic!("round {round} writes: {error}"));
            stream.flush().await.unwrap_or_else(|error| {
                panic!("a draining socket is not idle, round {round}: {error}")
            });
        }

        assert!(
            started.elapsed() > WRITE * 2,
            "the transfer must outlast the bound for this to prove anything, took {:?}",
            started.elapsed()
        );
    }

    /// Stands in for a TLS layer over a socket that takes nothing: `poll_write`
    /// keeps accepting plaintext into a bounded buffer and reports progress,
    /// while `poll_flush` can never complete. `tokio-rustls` behaves this way,
    /// returning `Ready(Ok(n))` once it has copied plaintext into its own
    /// buffer whether or not the socket accepted any of it.
    struct BufferedWriter {
        room: usize,
    }

    impl tokio::io::AsyncRead for BufferedWriter {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    impl tokio::io::AsyncWrite for BufferedWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buffer: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            if self.room == 0 {
                return std::task::Poll::Pending;
            }
            let taken = buffer.len().min(self.room);
            self.room -= taken;
            std::task::Poll::Ready(Ok(taken))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// One frame written and then flushed, in a single task poll, the way a
    /// server fills a connection it is streaming a body to.
    async fn write_until_cut(
        stream: &mut IdleTimeoutStream<BufferedWriter>,
        frame: &[u8],
    ) -> io::Error {
        use std::task::Poll;
        use tokio::io::AsyncWrite;

        std::future::poll_fn(|cx| {
            let mut pinned = std::pin::Pin::new(&mut *stream);
            match pinned.as_mut().poll_write(cx, frame) {
                Poll::Ready(Err(error)) => return Poll::Ready(error),
                Poll::Ready(Ok(_)) | Poll::Pending => {}
            }
            match pinned.poll_flush(cx) {
                Poll::Ready(Err(error)) => Poll::Ready(error),
                Poll::Ready(Ok(())) => panic!("this writer never flushes"),
                Poll::Pending => Poll::Pending,
            }
        })
        .await
    }

    const WRITE: Duration = Duration::from_secs(3);

    /// The deadline does fire, so a client that stops reading is always cut.
    /// How long that takes is the subject of the next test.
    #[tokio::test(start_paused = true)]
    async fn a_write_the_socket_never_takes_is_cut() {
        let inner = BufferedWriter { room: 8 };
        let mut stream = IdleTimeoutStream::new(inner, LONG, WRITE, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        let error = write_until_cut(&mut stream, b"frame").await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= WRITE, "{:?}", started.elapsed());
    }

    /// #333: `write_idle` bounds the time a client can go without taking
    /// bytes, and buffered plaintext is not taking bytes.
    ///
    /// This writer's socket takes none from the first poll, though its buffer
    /// has room for two frames. Before the fix each of those writes reported
    /// progress and cleared the deadline, so the cut came a period late for
    /// every frame the buffer still had room for. Now only a completed flush
    /// clears it, and this writer never flushes, so one period is the bound.
    #[tokio::test(start_paused = true)]
    async fn a_write_the_socket_never_takes_is_cut_after_one_period() {
        // Room for two frames: two polls report progress before the buffer is
        // full, and today each one costs a further period.
        let inner = BufferedWriter {
            room: b"frame".len() * 2,
        };
        let mut stream = IdleTimeoutStream::new(inner, LONG, WRITE, ReadIdleGate::new());
        let started = tokio::time::Instant::now();

        let error = write_until_cut(&mut stream, b"frame").await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WRITE,
            "the socket took nothing from the start, so one period is the bound"
        );
    }
}
