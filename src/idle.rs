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
//! The write deadline needs a refinement of its own, because above a TLS layer
//! neither a ready write nor a completed flush is a reliable sign that bytes
//! are moving: a ready write only means `tokio-rustls` buffered the plaintext
//! (#333), and mid-response a flush never completes at all (#415). So the
//! socket is wrapped in a [`CountingStream`] before the handshake and the
//! deadline credits any advance in that count ([`SocketProgress`],
//! [`IdleTimeoutStream::watching_socket`], ADR-0024). The wrapper itself stays
//! above TLS; only the observation crosses the layer.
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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::BoxError;
use axum::body::Bytes;
use futures_core::Stream;
use hyper::body::{Body, Frame, SizeHint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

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
fn due(start: Instant, idle: Duration) -> Instant {
    const FAR: Duration = Duration::from_secs(60 * 60 * 24 * 365 * 30);
    start
        .checked_add(idle)
        .unwrap_or_else(|| start.checked_add(FAR).unwrap_or(start))
}

/// How many bytes the socket under a connection has accepted.
///
/// One counter is shared by the [`CountingStream`] wrapped around the socket,
/// below the TLS layer, and the [`IdleTimeoutStream`] above it. It is the one
/// progress signal the write deadline can trust over TLS, because no flush
/// completes there while a response is streaming: see
/// [`IdleTimeoutStream::watching_socket`] and ADR-0024.
#[derive(Debug, Clone, Default)]
pub struct SocketProgress(Arc<AtomicU64>);

impl SocketProgress {
    /// A counter at zero.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that the socket accepted `bytes` more.
    fn accepted(&self, bytes: usize) {
        // Relaxed is enough: the only question ever asked of this counter is
        // whether it has changed since the reader last looked, and it is read
        // from the same task that writes it.
        self.0
            .fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// The running total, which wraps rather than overflowing.
    fn count(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Counts the bytes the socket accepts, below any TLS layer.
///
/// Wrapped around the accepted socket **before** the TLS handshake, so that
/// the [`IdleTimeoutStream`] above the TLS layer can see that bytes are
/// moving. Everything else passes straight through.
///
/// What a count means is narrow, and stated here rather than left to be
/// inferred: `Ready(Ok(n))` from the socket's `poll_write` means the operating
/// system took `n` bytes into the send buffer, not that the client read them.
/// [`IdleTimeoutStream::watching_socket`] says what follows from that.
#[derive(Debug)]
pub struct CountingStream<S> {
    inner: S,
    progress: SocketProgress,
}

impl<S> CountingStream<S> {
    /// Wraps `inner`, counting everything it accepts into `progress`.
    #[must_use]
    pub fn new(inner: S, progress: SocketProgress) -> Self {
        Self { inner, progress }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for CountingStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CountingStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_write(cx, buffer);
        if let Poll::Ready(Ok(written)) = &result {
            this.progress.accepted(*written);
        }
        result
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_write_vectored(cx, buffers);
        if let Poll::Ready(Ok(written)) = &result {
            this.progress.accepted(*written);
        }
        result
    }

    /// Reported honestly: rustls writes a record as several slices when the
    /// socket takes them, and hiding that would cost a copy per record.
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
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
#[derive(Debug)]
pub struct IdleTimeoutStream<S> {
    inner: S,
    read: IdleTimer,
    write: IdleTimer,
    gate: ReadIdleGate,
    closing: Closing,
    socket: Option<SocketWatch>,
}

/// A socket byte counter and the last total the stream above it saw.
#[derive(Debug)]
struct SocketWatch {
    progress: SocketProgress,
    observed: u64,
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
            socket: None,
        }
    }

    /// Credits the write deadline with bytes the socket under `inner` accepts.
    ///
    /// Over TLS nothing else can credit it. #415 measured a client reading at
    /// a healthy 483 KiB/s being cut at 30.03 s by the shipping 30 s default,
    /// having received 15,063,727 bytes while **zero** flushes completed:
    /// `tokio-rustls` completes a flush only when `sendable_tls` is empty, and
    /// hyper refills rustls' buffer before it can empty. `Buffered::poll_flush`
    /// also drains hyper's own `write_buf` through `poll_write` first and
    /// returns `Pending` the moment a write does, so after the response head
    /// there is no poll on this stream that a completed flush could arrive on
    /// at all. The expiry fired on a pending *write*.
    ///
    /// So an advance in the counter since this stream last looked is treated
    /// as progress, wherever the write deadline is being applied. The
    /// [`CountingStream`] that feeds the counter goes around the socket,
    /// before the handshake; this wrapper does not move (#308, #311). Only an
    /// observation crosses the TLS layer, not the wrapper.
    ///
    /// **Socket acceptance is not delivery.** The counter says the operating
    /// system took the bytes, not that the client read them, so a client that
    /// stops reading entirely still absorbs one kernel send buffer plus one
    /// 64 KiB rustls buffer before the counter stops advancing, and is cut one
    /// period after that. That is a bounded, one-off start-up overrun — not
    /// the per-frame credit #333 measured at 6005 ms against a 3 s bound,
    /// which grew with every frame the buffer had room for. #333 stays fixed.
    #[must_use]
    pub fn watching_socket(mut self, progress: SocketProgress) -> Self {
        self.socket = Some(SocketWatch {
            // Whatever the handshake moved is not credit for the response.
            observed: progress.count(),
            progress,
        });
        self
    }

    /// Whether the write deadline has run out, after crediting any bytes the
    /// socket accepted since this stream last looked.
    fn write_is_idle(&mut self, cx: &mut Context<'_>) -> bool {
        if let Some(watch) = &mut self.socket {
            let accepted = watch.progress.count();
            if accepted != watch.observed {
                watch.observed = accepted;
                self.write.touch();
            }
        }

        self.write.expired(cx)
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
            Poll::Pending if self.write_is_idle(cx) => {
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
    /// never clears it; a completed flush does, because `Stream::poll_flush`
    /// drives `write_io` and that returns `Pending` on `WouldBlock` from the
    /// socket -- and so does an advance of the socket's own byte counter,
    /// which over TLS is the only signal that ever arrives mid-response. See
    /// [`Self::watching_socket`] for what #415 measured and why.
    ///
    /// A write that is itself `Pending` still arms the deadline: the TLS layer
    /// would not even buffer, so nothing is moving above the socket either.
    fn after_buffered_write<T>(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        match result {
            Poll::Ready(result) => Poll::Ready(result),
            Poll::Pending if self.write_is_idle(cx) => {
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

        this.after_buffered_write(cx, result)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = Pin::new(&mut this.inner).poll_flush(cx);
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

    use super::{
        CountingStream, IdleStream, IdleTimeoutStream, LINGER, ReadIdleGate, SocketProgress,
    };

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
    ///
    /// **Not redundant, and not to be deleted as such.** #415 measured that
    /// over real TLS a flush does *not* complete mid-response, so this test's
    /// writer is a case that only occurs over a plain socket. It is still the
    /// only test that pins "a completed flush clears the deadline", which the
    /// plaintext path and the end of every response rely on.
    /// `a_tls_client_the_socket_is_draining_is_never_cut` is its mirror for
    /// the TLS-shaped case, and the two cover different signals.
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

    /// One frame written and then flushed per task poll, `rounds` times, the
    /// way a server fills a connection it is streaming a body to. Returns the
    /// error if the deadline cut the connection before the rounds ran out.
    ///
    /// A round costs a whole `write_idle` period: the writer never completes a
    /// flush, so nothing but the deadline's own timer wakes the task.
    async fn write_rounds<S>(
        stream: &mut IdleTimeoutStream<S>,
        frame: &[u8],
        rounds: usize,
    ) -> Option<io::Error>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        use std::task::Poll;
        use tokio::io::AsyncWrite;

        let mut done = 0usize;
        std::future::poll_fn(|cx| {
            let mut pinned = std::pin::Pin::new(&mut *stream);
            match pinned.as_mut().poll_write(cx, frame) {
                Poll::Ready(Err(error)) => return Poll::Ready(Some(error)),
                Poll::Ready(Ok(_)) | Poll::Pending => {}
            }
            match pinned.poll_flush(cx) {
                Poll::Ready(Err(error)) => return Poll::Ready(Some(error)),
                Poll::Ready(Ok(())) => panic!("this writer never flushes"),
                Poll::Pending => {}
            }

            done += 1;
            if done >= rounds {
                Poll::Ready(None)
            } else {
                Poll::Pending
            }
        })
        .await
    }

    /// As [`write_rounds`], but for a writer the deadline is expected to cut.
    async fn write_until_cut<S>(stream: &mut IdleTimeoutStream<S>, frame: &[u8]) -> io::Error
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        write_rounds(stream, frame, usize::MAX)
            .await
            .expect("the deadline must cut a writer that never moves bytes")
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

    /// Stands in for the whole client-facing TLS pipeline during a streaming
    /// response, as #415 measured it: `poll_write` always returns `Ready`,
    /// because `tokio-rustls` copies the plaintext into its own buffer, and
    /// `poll_flush` never completes, because hyper refills that buffer before
    /// `sendable_tls` can empty. Underneath, the socket is accepting bytes the
    /// whole time -- 15,063,727 of them in the measured run, during which not
    /// one flush completed.
    struct TlsShapedWriter {
        socket: SocketProgress,
        /// How many more polls the socket accepts anything in. `usize::MAX`
        /// is a client that keeps reading.
        accepting: usize,
    }

    impl tokio::io::AsyncRead for TlsShapedWriter {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    impl tokio::io::AsyncWrite for TlsShapedWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buffer: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            if self.accepting > 0 {
                self.accepting -= 1;
                self.socket.accepted(buffer.len());
            }
            // Ready whether or not the socket took anything: that is what the
            // TLS layer reports once it has buffered the plaintext.
            std::task::Poll::Ready(Ok(buffer.len()))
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

    /// #415, the case that was broken: a TLS client the socket is draining is
    /// never cut, however long the transfer takes, even though no flush ever
    /// completes.
    ///
    /// This is the mirror of `a_client_that_keeps_draining_is_never_cut` --
    /// that one models a flush that completes, which over real TLS does not
    /// happen mid-response, so it covers a different signal rather than the
    /// same one twice. Here nothing but the socket counter can clear the
    /// deadline. With `watching_socket` removed, or with the credit in
    /// `write_is_idle` removed, this fails on the second round with `write
    /// idle timeout`: that is the 30.03 s cut #415 measured against the
    /// shipping 30 s default, at a client rate of 483 KiB/s.
    ///
    /// Paused time cannot reproduce the real-socket case -- auto-advance jumps
    /// the clock exactly when a backpressured write idles every task -- so
    /// this test pins the layer's behaviour given TLS-shaped input, and the
    /// real-socket evidence lives in the pull request.
    #[tokio::test(start_paused = true)]
    async fn a_tls_client_the_socket_is_draining_is_never_cut() {
        let socket = SocketProgress::new();
        let inner = TlsShapedWriter {
            socket: socket.clone(),
            accepting: usize::MAX,
        };
        let mut stream =
            IdleTimeoutStream::new(inner, LONG, WRITE, ReadIdleGate::new()).watching_socket(socket);
        let started = tokio::time::Instant::now();

        let cut = write_rounds(&mut stream, b"frame", 5).await;

        assert!(
            cut.is_none(),
            "a socket that keeps accepting bytes is not idle: {cut:?}"
        );
        assert!(
            started.elapsed() > WRITE * 2,
            "the transfer must outlast the bound for this to prove anything, took {:?}",
            started.elapsed()
        );
    }

    /// #333 stays fixed, and the overrun the socket counter buys is bounded.
    ///
    /// The socket here accepts bytes in two polls and then stops, as a real
    /// one does when the client stops reading and the send buffer fills. The
    /// credit stops with it and the cut lands one period after the last poll
    /// that moved bytes -- not one period per frame the TLS buffer still had
    /// room for, which is what #333 measured at 6005 ms against a 3 s bound.
    #[tokio::test(start_paused = true)]
    async fn a_socket_that_stops_accepting_is_cut_one_period_later() {
        let socket = SocketProgress::new();
        let inner = TlsShapedWriter {
            socket: socket.clone(),
            accepting: 2,
        };
        let mut stream =
            IdleTimeoutStream::new(inner, LONG, WRITE, ReadIdleGate::new()).watching_socket(socket);
        let started = tokio::time::Instant::now();

        let error = write_until_cut(&mut stream, b"frame").await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WRITE * 2,
            "two polls accepted bytes, then one period"
        );
    }

    /// #333 with the counter in place: a socket that takes nothing from the
    /// start never advances it, so one period is still the whole bound.
    ///
    /// `a_write_the_socket_never_takes_is_cut_after_one_period` asserts the
    /// same thing without a counter; this one is the configuration the gateway
    /// actually runs.
    #[tokio::test(start_paused = true)]
    async fn a_watched_write_the_socket_never_takes_is_cut_after_one_period() {
        let inner = BufferedWriter {
            room: b"frame".len() * 2,
        };
        let mut stream = IdleTimeoutStream::new(inner, LONG, WRITE, ReadIdleGate::new())
            .watching_socket(SocketProgress::new());
        let started = tokio::time::Instant::now();

        let error = write_until_cut(&mut stream, b"frame").await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WRITE,
            "a counter that never moves credits nothing"
        );
    }

    /// The counter counts what the socket accepted, and nothing else.
    #[tokio::test(start_paused = true)]
    async fn the_counting_stream_counts_only_accepted_bytes() {
        let progress = SocketProgress::new();
        // Capacity two, and the peer does not read: two bytes can be accepted.
        let (socket, mut peer) = duplex(2);
        let mut stream = CountingStream::new(socket, progress.clone());

        assert_eq!(progress.count(), 0);
        stream
            .write_all(b"ab")
            .await
            .expect("the pipe takes two bytes");
        assert_eq!(progress.count(), 2);

        let refused = tokio::time::timeout(IDLE, stream.write_all(b"c")).await;
        assert!(refused.is_err(), "a full pipe accepts nothing more");
        assert_eq!(progress.count(), 2, "and nothing more is counted");

        let mut buffer = [0u8; 2];
        peer.read_exact(&mut buffer)
            .await
            .expect("the bytes reached the peer");
        assert_eq!(&buffer, b"ab");
    }
}
