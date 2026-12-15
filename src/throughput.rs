//! Minimum response throughput: the slow-client floor (ADR-0023).
//!
//! `write_idle` bounds how long a client may take *nothing*. It cannot bound a
//! client that takes a byte every few seconds, which resets an inactivity timer
//! for ever while holding a connection, a buffer and an upstream slot. This
//! module adds the other bound: while a response is being written, the client
//! must take at least `min_response_rate` bytes per second.
//!
//! Three properties, all from ADR-0023:
//!
//! - **A tumbling window, not deadline credit.** Each window of [`WINDOW`]
//!   requires `min_response_rate * WINDOW` bytes of its own. Nothing carries
//!   forward, so a client cannot buy silence with an earlier burst -- which on
//!   a response is exactly the attacker's move. Apache's `MinRate` grants
//!   credit per byte with no window and no decay, and its uncapped body stage
//!   therefore banks on the order of 2,100 seconds of silence per megabyte.
//! - **Bytes count where the socket accepted them.** Above TLS an accepted
//!   write means the plaintext was buffered, not sent (#333). ADR-0023 took
//!   the next step and credited a *completed flush*; #415 then measured that
//!   over TLS no flush completes at all while a response is streaming, so
//!   that source would have credited zero bytes for every window of a
//!   transfer that delivered 15 MB to a healthy client. The floor therefore
//!   reads the socket byte counter the write deadline reads
//!   ([`crate::idle::SocketProgress`], counted below the TLS layer): see
//!   ADR-0025, which supersedes ADR-0023 on this point, and ADR-0024.
//! - **The floor runs only while the gateway owes the client bytes.** Not
//!   between requests, and not while the gateway is itself waiting for the
//!   upstream: see [`RateMeter::observe`].
//!
//! The first window of each response is exempt. That is the grace period, so a
//! response whose first bytes are small or slow is not cut for it. It also
//! absorbs the counter's one bounded inaccuracy: a client that stops reading
//! still has one kernel send buffer plus one 64 KiB rustls buffer accepted on
//! its behalf -- 256,397 bytes, measured on Windows loopback -- before the
//! counter stops advancing.
//!
//! The count is **wire bytes, not body bytes**: TLS record headers and MACs
//! are counted with the payload, measured at about 0.1% above it, so a floor
//! measured here is marginally generous. That is far inside any rate an
//! operator would set, and it is chosen rather than discovered.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::body::{Body, Frame, SizeHint};
use tokio::time::{Instant, Sleep};

use crate::idle::{SocketProgress, due};

/// The tumbling window the floor is measured over.
///
/// Fixed, and documented rather than configured (ADR-0023): one knob is easy
/// to add later and hard to remove. The value assumes ten seconds is long
/// enough to ride out a congestion-window dip or a retransmit on a healthy
/// connection. That is an assumption, not a measurement; if healthy clients
/// are cut in the field, this constant is the first thing to re-examine, by
/// superseding the ADR rather than quietly changing it.
pub const WINDOW: Duration = Duration::from_secs(10);

/// Shared state between a connection's stream and the responses it writes.
///
/// One floor is created per connection when `min_response_rate` is set, and
/// none at all when it is `0`. The stream owns the window itself
/// ([`RateMeter`]); this handle carries only what the two sides must agree on:
/// whether a response is being written, which response it is, and whether the
/// connection was cut for failing the floor.
#[derive(Debug, Clone, Default)]
pub struct ResponseFloor(Arc<FloorState>);

#[derive(Debug, Default)]
struct FloorState {
    /// A response is being written to the client.
    writing: AtomicBool,
    /// Counts responses, so a new one starts a new window and a new grace
    /// period even when the window of the last one never ended.
    response: AtomicU64,
    /// The connection was cut for failing the floor.
    cut: AtomicBool,
}

impl ResponseFloor {
    /// Creates a floor with no response in flight.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the start of a response: the gateway now owes this client bytes.
    pub fn response_started(&self) {
        self.0.response.fetch_add(1, Ordering::Release);
        self.0.writing.store(true, Ordering::Release);
    }

    /// Marks the response fully written, failed, or abandoned.
    pub fn response_finished(&self) {
        self.0.writing.store(false, Ordering::Release);
    }

    /// True when the connection was cut for failing the floor.
    ///
    /// The access record reads this to log `client_too_slow` instead of
    /// `client_abort`: both are a connection cut mid-response, and only this
    /// says the gateway cut it.
    #[must_use]
    pub fn was_cut(&self) -> bool {
        self.0.cut.load(Ordering::Acquire)
    }

    fn is_writing(&self) -> bool {
        self.0.writing.load(Ordering::Acquire)
    }

    fn response(&self) -> u64 {
        self.0.response.load(Ordering::Acquire)
    }

    /// Records that this connection was cut for failing the floor.
    pub(crate) fn record_cut(&self) {
        self.0.cut.store(true, Ordering::Release);
    }
}

/// A response body that keeps the floor armed while it is being written.
///
/// Wrapping is what arms the floor, and dropping is what disarms it: the body
/// is dropped when the response has been relayed, has failed, or has been
/// abandoned, which is also when the gateway stops owing the client bytes.
#[derive(Debug)]
pub struct MeteredResponse<B> {
    inner: B,
    floor: ResponseFloor,
}

impl<B> MeteredResponse<B> {
    /// Wraps `inner`, arming `floor` for the length of the response.
    #[must_use]
    pub fn new(inner: B, floor: ResponseFloor) -> Self {
        floor.response_started();
        Self { inner, floor }
    }
}

impl<B> Drop for MeteredResponse<B> {
    fn drop(&mut self) {
        self.floor.response_finished();
    }
}

impl<B> Body for MeteredResponse<B>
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

/// One connection's tumbling window.
///
/// The meter lives in the stream, which sees every write-path poll, and is
/// polled from the connection's own task: all of its own state is plain, not
/// atomic. Only the socket counter it reads is shared, with the
/// [`crate::idle::CountingStream`] below the TLS layer that feeds it.
#[derive(Debug)]
pub struct RateMeter {
    /// Bytes that must reach the socket in each window.
    required: u64,
    floor: ResponseFloor,
    /// Fires at the end of the current window, so a client that stops reading
    /// is noticed while the connection is parked on its pending write.
    sleep: Pin<Box<Sleep>>,
    /// Bytes the socket under this connection has accepted (ADR-0024).
    socket: SocketProgress,
    /// The counter total this meter has already credited.
    observed: u64,
    /// Bytes the socket has accepted in the current window.
    credited: u64,
    /// Time already charged to the current window.
    elapsed: Duration,
    /// When the span that is now ending began.
    since: Option<Instant>,
    /// The previous poll left the write pending, so the time since then was
    /// spent waiting for this client.
    blocked: bool,
    /// Which response the current window belongs to.
    response: u64,
    /// This response's first window is its grace period.
    grace: bool,
}

impl RateMeter {
    /// Creates a meter requiring `rate` bytes per second of `socket`.
    ///
    /// `rate` is validated at startup, so the multiplication cannot overflow;
    /// it saturates rather than panicking for a configuration built in code.
    ///
    /// Whatever the counter already holds is not credit for a response: the
    /// handshake's bytes are taken as the opening baseline, as
    /// [`crate::idle::IdleTimeoutStream::watching_socket`] takes them.
    #[must_use]
    pub fn new(rate: u64, floor: ResponseFloor, socket: SocketProgress) -> Self {
        Self {
            required: rate.saturating_mul(WINDOW.as_secs()),
            floor,
            sleep: Box::pin(tokio::time::sleep(WINDOW)),
            observed: socket.count(),
            socket,
            credited: 0,
            elapsed: Duration::ZERO,
            since: None,
            blocked: false,
            response: 0,
            grace: true,
        }
    }

    /// Credits this window with bytes the socket has accepted since the last
    /// look, and takes the new total as the next baseline.
    ///
    /// One load and one subtraction, run from the task that writes the
    /// counter. The counter wraps rather than overflowing, so the delta is
    /// taken wrapping too: at one byte per nanosecond it would take 585 years
    /// to reach that, and a wrapped total must not read as a negative delta.
    fn credit(&mut self) {
        let accepted = self.socket.count();
        self.credited = self
            .credited
            .saturating_add(accepted.wrapping_sub(self.observed));
        self.observed = accepted;
    }

    /// Call after every write-path poll. `true` means cut the connection.
    ///
    /// `blocked` says whether this poll left the write pending. Only time that
    /// followed such a poll counts towards the window, because only then is
    /// the gateway known to have been holding bytes this client would not
    /// take. The gap after a poll that completed is charged to nobody: the
    /// gateway may have spent it waiting for the upstream, which is not the
    /// client's fault. On a client that has stopped reading that gap is
    /// microseconds, so the window still closes on time.
    pub fn observe(&mut self, cx: &mut Context<'_>, blocked: bool) -> bool {
        let now = Instant::now();
        // Before anything else, so that bytes the socket accepted while
        // nothing was owed move the baseline and are then thrown away by the
        // restarts below, instead of turning up in a later window.
        self.credit();
        let mut since = self.since.take();
        let was_blocked = self.blocked;
        self.blocked = blocked;

        // A new response gets a new window and a new grace period, whatever
        // became of the last one. The span in progress goes with it: time the
        // previous response spent blocked is not this one's.
        let response = self.floor.response();
        if response != self.response {
            self.response = response;
            self.grace = true;
            since = None;
            self.restart();
        }

        // Nothing is owed: no window runs. This is the keep-alive wait and
        // anything else that writes to a client the gateway owes nothing.
        if !self.floor.is_writing() {
            self.restart();
            return false;
        }

        if let Some(since) = since.filter(|_| was_blocked) {
            self.elapsed = self
                .elapsed
                .saturating_add(now.saturating_duration_since(since));
        }

        if self.elapsed >= WINDOW {
            let met = self.grace || self.credited >= self.required;
            self.grace = false;
            self.restart();

            if !met {
                self.floor.record_cut();
                return true;
            }
        }

        self.since = Some(now);
        if blocked {
            self.sleep
                .as_mut()
                .reset(due(now, WINDOW.saturating_sub(self.elapsed)));
            // The result does not matter: polling is what registers the waker
            // that brings this task back when the window ends.
            let _ = self.sleep.as_mut().poll(cx);
        }

        false
    }

    /// Starts the window over, crediting nothing forward -- including the
    /// socket's start-up overrun, which the first window therefore absorbs
    /// instead of selling to the next one.
    fn restart(&mut self) {
        self.elapsed = Duration::ZERO;
        self.credited = 0;
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
    use tokio::time::{Instant, Sleep};

    use super::{MeteredResponse, RateMeter, ResponseFloor, WINDOW};
    use crate::idle::{CountingStream, IdleTimeoutStream, ReadIdleGate, SocketProgress};

    /// Idle bounds long enough that nothing here reaches them: the floor must
    /// be what cuts a client, never `read_idle` or `write_idle`.
    const LONG: Duration = Duration::from_secs(3600);
    /// One kibibyte per second, so one window requires 10 KiB.
    const RATE: u64 = 1024;
    /// Response frames, small enough that at most this much is ever in flight
    /// and uncounted at a window boundary.
    const FRAME: usize = 256;

    /// A socket that drains at a fixed byte rate: a client that reads steadily.
    ///
    /// Bytes taken are computed from a fixed origin rather than accumulated per
    /// poll, so the model cannot drift. `capacity` is the buffer below: writes
    /// are accepted until it is full, as a kernel socket buffer behaves.
    struct PacedSink {
        rate: u64,
        capacity: u64,
        origin: Instant,
        offered: u64,
        sleep: Pin<Box<Sleep>>,
    }

    impl PacedSink {
        fn new(rate: u64, capacity: u64) -> Self {
            Self {
                rate,
                capacity,
                origin: Instant::now(),
                offered: 0,
                sleep: Box::pin(tokio::time::sleep(Duration::ZERO)),
            }
        }

        /// Bytes the peer has taken by now.
        fn taken(&self) -> u64 {
            let nanos = Instant::now()
                .saturating_duration_since(self.origin)
                .as_nanos();
            let allowed = nanos * u128::from(self.rate) / 1_000_000_000;
            self.offered.min(u64::try_from(allowed).unwrap_or(u64::MAX))
        }

        /// Wakes this task once `bytes` more have drained.
        fn wake_after(&mut self, bytes: u64, cx: &mut Context<'_>) {
            let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(self.rate);
            // Never zero: a zero sleep would spin instead of letting the
            // paused clock move on.
            let wait = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
                .max(Duration::from_nanos(1));
            self.sleep.as_mut().reset(Instant::now() + wait);
            let _ = self.sleep.as_mut().poll(cx);
        }
    }

    impl AsyncRead for PacedSink {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for PacedSink {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            let room = this.capacity.saturating_sub(this.offered - this.taken());

            if room == 0 {
                this.wake_after(1, cx);
                return Poll::Pending;
            }

            let taken = u64::try_from(buffer.len()).unwrap_or(u64::MAX).min(room);
            this.offered += taken;
            Poll::Ready(Ok(usize::try_from(taken).unwrap_or(usize::MAX)))
        }

        /// Completes once the peer has taken everything offered.
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            let queued = this.offered - this.taken();

            if queued == 0 {
                return Poll::Ready(Ok(()));
            }

            this.wake_after(queued, cx);
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// A socket that takes a burst and then nothing: the slow-read attacker.
    ///
    /// While `reading` it takes everything offered and every flush completes.
    /// Once it stops, `room` more bytes go into its send buffer -- the bounded
    /// start-up overrun a counted socket gives a client that stops reading
    /// (ADR-0024) -- and then it accepts nothing and no flush completes again.
    struct BurstThenStall {
        room: usize,
        reading: Arc<AtomicBool>,
    }

    impl BurstThenStall {
        fn new(reading: &Arc<AtomicBool>) -> Self {
            Self {
                room: 64 * 1024,
                reading: Arc::clone(reading),
            }
        }

        fn reading(&self) -> bool {
            self.reading.load(Ordering::Acquire)
        }
    }

    impl AsyncRead for BurstThenStall {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for BurstThenStall {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            if self.reading() {
                return Poll::Ready(Ok(buffer.len()));
            }
            if self.room == 0 {
                return Poll::Pending;
            }
            let taken = buffer.len().min(self.room);
            self.room -= taken;
            Poll::Ready(Ok(taken))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            if self.reading() {
                return Poll::Ready(Ok(()));
            }
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Writes one frame and flushes it, the way a server streams a body.
    async fn write_frame<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut IdleTimeoutStream<S>,
        frame: &[u8],
    ) -> io::Result<()> {
        stream.write_all(frame).await?;
        stream.flush().await
    }

    /// Writes frames until one fails, which is how a cut surfaces.
    async fn write_until_cut<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut IdleTimeoutStream<S>,
    ) -> io::Error {
        loop {
            if let Err(error) = write_frame(stream, &[b'x'; FRAME]).await {
                return error;
            }
        }
    }

    /// A floored stream over `sink` as the socket, counted the way production
    /// counts it: a [`CountingStream`] around the socket, and the floor above
    /// reading the counter it feeds.
    fn floored<S>(
        sink: S,
        rate: u64,
        floor: &ResponseFloor,
    ) -> IdleTimeoutStream<CountingStream<S>> {
        let socket = SocketProgress::new();
        floored_above(
            CountingStream::new(sink, socket.clone()),
            &socket,
            rate,
            floor,
        )
    }

    /// As [`floored`], for a stack whose counter is already wrapped further
    /// down -- under a TLS layer, which is where production puts it.
    fn floored_above<S>(
        io: S,
        socket: &SocketProgress,
        rate: u64,
        floor: &ResponseFloor,
    ) -> IdleTimeoutStream<S> {
        IdleTimeoutStream::new(io, LONG, LONG, ReadIdleGate::new())
            .watching_socket(socket.clone())
            .with_rate_floor(rate, floor.clone(), socket.clone())
    }

    /// The test that matters most: a floor that cuts healthy slow clients is
    /// worse than no floor.
    ///
    /// This client reads at 4 KiB/s against a 1 KiB/s floor -- slow in
    /// absolute terms, and steady. The transfer spans six windows, so the
    /// floor is evaluated five times after the grace window and must pass
    /// every one of them.
    #[tokio::test(start_paused = true)]
    async fn a_slow_but_steady_client_above_the_floor_is_never_cut() {
        const WINDOWS: u64 = 6;
        const CLIENT_RATE: u64 = RATE * 4;

        let floor = ResponseFloor::new();
        let mut stream = floored(PacedSink::new(CLIENT_RATE, 4096), RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let frames = usize::try_from(CLIENT_RATE * WINDOW.as_secs() * WINDOWS).unwrap() / FRAME;
        for frame in 0..frames {
            write_frame(&mut stream, &[b'x'; FRAME])
                .await
                .unwrap_or_else(|error| panic!("frame {frame} of {frames}: {error}"));
        }

        assert!(
            started.elapsed() > WINDOW * 5,
            "the transfer must outlast several windows to prove anything, took {:?}",
            started.elapsed()
        );
        assert!(
            !floor.was_cut(),
            "a client reading above the floor must be kept"
        );
    }

    /// The case deadline credit misses, and the reason for a tumbling window.
    ///
    /// The burst is six times what a window requires, so Apache-style credit
    /// would buy this client over half an hour of silence at this rate. A
    /// tumbling window starts from zero, so the burst buys nothing and the cut
    /// comes one window after the grace window.
    #[tokio::test(start_paused = true)]
    async fn a_burst_then_stall_client_is_cut_after_one_window_and_the_grace() {
        let reading = Arc::new(AtomicBool::new(true));
        let floor = ResponseFloor::new();
        let mut stream = floored(BurstThenStall::new(&reading), RATE, &floor);
        floor.response_started();

        // The burst: 64 KiB taken and flushed at once.
        write_frame(&mut stream, &vec![b'x'; 64 * 1024])
            .await
            .expect("the burst is taken");

        reading.store(false, Ordering::Release);
        let started = Instant::now();
        let error = write_until_cut(&mut stream).await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            floor.was_cut(),
            "the cut must be the floor's, so the request is logged client_too_slow"
        );
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the grace window, then the first window the client fails"
        );
    }

    /// The two bounds as `serve` installs them, and which one fires first.
    ///
    /// Production builds one stream carrying both: the socket counter the
    /// write deadline reads (ADR-0024, #415) and this floor. The other tests
    /// here set both idle bounds to [`LONG`] so that only the floor can cut,
    /// which deliberately removes that race; this one runs it, with the
    /// shipped `write_idle` default of 30 s and a socket counter that stops
    /// advancing because the client has stopped reading.
    ///
    /// The floor must win. It cuts at `WINDOW * 2`, a third sooner, so the
    /// request is logged `client_too_slow` and not `client_abort` -- which is
    /// the whole operational point of the new outcome.
    ///
    /// Set `write_idle` below `WINDOW * 2` and the deadline wins this case
    /// instead: measured here at 15 s, the cut arrives with `was_cut()` false
    /// and the request is logged `client_abort`, so the floor is invisible on
    /// a client that stops dead. It still catches the client it exists for --
    /// one taking a few bytes every few seconds resets the deadline for ever
    /// while the window accrues -- so this is an attribution limit, not an
    /// inert feature, and `CONFIG_VALIDATION.md` says so.
    #[tokio::test(start_paused = true)]
    async fn the_floor_cuts_before_the_shipped_write_idle_does() {
        const WRITE_IDLE: Duration = Duration::from_secs(30);

        let reading = Arc::new(AtomicBool::new(true));
        let floor = ResponseFloor::new();
        // No byte is ever credited to the counter: a client that has stopped
        // reading stops the socket accepting, which is what #415 measured.
        let socket = SocketProgress::new();
        let mut stream = IdleTimeoutStream::new(
            BurstThenStall::new(&reading),
            LONG,
            WRITE_IDLE,
            ReadIdleGate::new(),
        )
        .watching_socket(socket.clone())
        .with_rate_floor(RATE, floor.clone(), socket);
        assert!(
            stream.meters_throughput(),
            "a configured rate must reach the stream even with the socket watch on it"
        );
        floor.response_started();

        write_frame(&mut stream, &vec![b'x'; 64 * 1024])
            .await
            .expect("the burst is taken");

        reading.store(false, Ordering::Release);
        let started = Instant::now();
        let error = write_until_cut(&mut stream).await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            floor.was_cut(),
            "the floor must reach this client before write_idle does, or the \
             cut is logged client_abort and the floor is invisible"
        );
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the grace window, then the first window the client fails"
        );
        assert!(
            started.elapsed() < WRITE_IDLE,
            "the floor is only the reported cause while it is the earlier one"
        );
    }

    /// The exit criterion's second clause: a client idle while the gateway owes
    /// it nothing is not cut.
    ///
    /// The write here stays pending for ten windows with no response in
    /// flight, which is what the tail of a finished response and a keep-alive
    /// connection look like from the socket's side.
    #[tokio::test(start_paused = true)]
    async fn a_client_the_gateway_owes_nothing_is_not_cut() {
        let reading = Arc::new(AtomicBool::new(true));
        let floor = ResponseFloor::new();
        let mut stream = floored(BurstThenStall::new(&reading), RATE, &floor);

        floor.response_started();
        write_frame(&mut stream, b"the response")
            .await
            .expect("the response is written");
        floor.response_finished();
        reading.store(false, Ordering::Release);

        let waited = tokio::time::timeout(WINDOW * 10, write_until_cut(&mut stream)).await;

        assert!(
            waited.is_err(),
            "nothing is owed, so no window runs and nothing is cut"
        );
        assert!(!floor.was_cut());
    }

    /// A new response starts a new window and a new grace period, so neither
    /// an earlier idle period nor an earlier window carries into it.
    #[tokio::test(start_paused = true)]
    async fn a_new_response_starts_its_own_window() {
        let reading = Arc::new(AtomicBool::new(false));
        let floor = ResponseFloor::new();
        let mut stream = floored(BurstThenStall::new(&reading), RATE, &floor);

        // A first response that uses up its grace window and is then
        // abandoned before the window that would have cut it ends.
        floor.response_started();
        let abandoned = tokio::time::timeout(WINDOW * 3 / 2, write_until_cut(&mut stream)).await;
        assert!(
            abandoned.is_err(),
            "the grace window cannot cut anyone, so nothing has happened yet"
        );
        floor.response_finished();

        // The next response is measured from its own start.
        floor.response_started();
        let started = Instant::now();
        let error = write_until_cut(&mut stream).await;

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the new response gets its own grace window"
        );
    }

    /// Over real TLS: the bytes that count are the ones the socket took.
    ///
    /// The client completes a handshake and then reads nothing. `tokio-rustls`
    /// keeps accepting plaintext into its own buffer and reporting it written
    /// -- here it accepts more than a window requires -- while almost nothing
    /// reaches the transport. A floor measured where plaintext is accepted
    /// would call this client fast and never cut it; measured on the socket
    /// counter below the handshake (ADR-0025), it cuts it one window after the
    /// grace window.
    ///
    /// The counter goes around the transport **before** `accept`, as `serve`
    /// wraps it, so the handshake's own bytes are the opening baseline and not
    /// credit for the response.
    #[tokio::test(start_paused = true)]
    async fn over_tls_only_the_bytes_the_socket_took_count() {
        use std::sync::Arc;

        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
        use tokio::io::AsyncReadExt;

        let key = rcgen::KeyPair::generate().expect("generate a key");
        let certificate = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .expect("the certificate parameters are valid")
            .self_signed(&key)
            .expect("sign a throwaway certificate");

        let provider = || Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .expect("the certificate and key match");

        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(certificate.der().clone())
            .expect("the certificate is a usable trust anchor");
        let client = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();

        // A transport that holds little, so the client's own window is what
        // bounds what can leave: a stalled peer, not a stalled gateway.
        let (server_io, client_io) = tokio::io::duplex(2048);

        let peer = tokio::spawn(async move {
            let mut stream = tokio_rustls::TlsConnector::from(Arc::new(client))
                .connect(
                    ServerName::try_from("localhost").expect("a valid server name"),
                    client_io,
                )
                .await
                .expect("the handshake completes");

            // One read, to prove the connection works, and then nothing: this
            // is the client that stops reading.
            let mut byte = [0u8; 1];
            let _ = stream.read(&mut byte).await;
            std::future::pending::<()>().await;
        });

        let socket = SocketProgress::new();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(server))
            .accept(CountingStream::new(server_io, socket.clone()))
            .await
            .expect("the handshake completes");

        let floor = ResponseFloor::new();
        let mut stream = floored_above(tls, &socket, RATE, &floor);
        floor.response_started();
        let started = Instant::now();
        let handshake = socket.count();
        let required = RATE * WINDOW.as_secs();
        // More than a window requires, and well inside what `tokio-rustls`
        // will take into its own buffer.
        let offer = required + required / 5;

        // The grace window: the response's first bytes are never held against
        // it, however little of them arrives.
        offer_plaintext(&mut stream, offer)
            .await
            .expect("the first window of a response is exempt");
        tokio::time::advance(WINDOW).await;

        // The second window. The TLS layer accepts another full offer of fresh
        // plaintext, so measured where plaintext is accepted this client is
        // comfortably above the floor. The peer has read nothing at all.
        let accepted = offer_plaintext(&mut stream, offer)
            .await
            .expect("the second window is not over yet");
        tokio::time::advance(WINDOW).await;

        let error = offer_plaintext(&mut stream, u64::try_from(FRAME).unwrap())
            .await
            .expect_err("a client that takes nothing must be cut");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(floor.was_cut(), "the floor is what cut this client");
        assert!(
            accepted >= required,
            "the TLS layer must accept a window's worth of plaintext after the \
             grace window for this to prove anything, accepted {accepted}"
        );
        assert!(
            socket.count() - handshake < required * 2,
            "the transport holds far less than the two windows of plaintext \
             the TLS layer took, or this proves nothing about where bytes are \
             counted: the socket took {}",
            socket.count() - handshake
        );
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the grace window, then the first window the client fails"
        );

        peer.abort();
    }

    /// Hands up to `budget` bytes of plaintext to the layer below, then polls
    /// one flush, and returns the plaintext it accepted.
    ///
    /// Always ready, so the test keeps the clock: a pending flush is reported
    /// as the layer below having taken what it took, not awaited.
    async fn offer_plaintext<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut IdleTimeoutStream<S>,
        budget: u64,
    ) -> io::Result<u64> {
        std::future::poll_fn(|cx| {
            let mut accepted = 0;
            let mut stream = Pin::new(&mut *stream);

            while accepted < budget {
                match stream.as_mut().poll_write(cx, &[b'x'; FRAME]) {
                    Poll::Ready(Ok(0)) | Poll::Pending => break,
                    Poll::Ready(Ok(written)) => {
                        accepted += u64::try_from(written).unwrap_or(0);
                    }
                    Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                }
            }

            match stream.poll_flush(cx) {
                Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) | Poll::Pending => Poll::Ready(Ok(accepted)),
            }
        })
        .await
    }

    /// A socket that accepts `room` bytes and then takes nothing, as a real
    /// one does once the client stops reading and its send buffer fills.
    /// `u64::MAX` is a client that keeps reading.
    struct Socket {
        room: u64,
    }

    impl AsyncRead for Socket {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for Socket {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            if this.room == 0 {
                // `WouldBlock`, the way a full send buffer reports itself.
                return Poll::Pending;
            }
            let taken = u64::try_from(buffer.len())
                .unwrap_or(u64::MAX)
                .min(this.room);
            this.room -= taken;
            Poll::Ready(Ok(usize::try_from(taken).unwrap_or(usize::MAX)))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Stands in for the whole client-facing TLS pipeline, as #415 measured
    /// it: `poll_write` always reports the plaintext taken, because
    /// `tokio-rustls` copies it into its own buffer, and `poll_flush` **never
    /// completes**, because hyper refills that buffer from the response body
    /// before rustls' `sendable_tls` can empty -- 46 of 46 flush polls
    /// returned `Pending` in the measured run, with 15,063,727 bytes delivered
    /// through them.
    ///
    /// A write hands the plaintext to the socket below, which is where the
    /// counter sits, so what this layer reports and what the socket takes are
    /// independent -- which is the whole of #416.
    struct TlsShaped<S> {
        socket: S,
    }

    impl<S: AsyncRead + Unpin> AsyncRead for TlsShaped<S> {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.get_mut().socket).poll_read(cx, buffer)
        }
    }

    impl<S: AsyncWrite + Unpin> AsyncWrite for TlsShaped<S> {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            // What the socket takes of it is the socket's business; the TLS
            // layer reports the plaintext buffered either way.
            let _ = Pin::new(&mut this.socket).poll_write(cx, buffer);
            Poll::Ready(Ok(buffer.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            let _ = Pin::new(&mut this.socket).poll_flush(cx);
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// The production stack in miniature: a socket that accepts `room` bytes,
    /// the counter around it, a TLS layer whose flush never completes, and the
    /// floor above all three.
    fn over_tls_shaped(
        room: u64,
        rate: u64,
        floor: &ResponseFloor,
    ) -> (
        SocketProgress,
        IdleTimeoutStream<TlsShaped<CountingStream<Socket>>>,
    ) {
        let socket = SocketProgress::new();
        let io = TlsShaped {
            socket: CountingStream::new(Socket { room }, socket.clone()),
        };
        let stream = floored_above(io, &socket, rate, floor);
        (socket, stream)
    }

    /// #416, the case the old byte source got wrong: a TLS client the socket
    /// is draining is never cut, however long the transfer runs, even though
    /// no flush ever completes.
    ///
    /// This is the mirror of `idle::tests::a_tls_client_the_socket_is_draining_is_never_cut`
    /// for the floor. **It is the test that proves the byte source matters.**
    /// Put the credit back on a completed flush -- `wrote` parking bytes and
    /// `flushed` moving them into the window, as #414 shipped it -- and this
    /// fails on the first window it judges: `window 2 of 6: minimum response
    /// throughput`. The pipeline completes no flush at all, so every window
    /// is credited zero bytes however fast the client reads, which is what
    /// #415 measured on a real client taking 15 MB at 483 KiB/s.
    #[tokio::test(start_paused = true)]
    async fn a_tls_client_the_socket_is_draining_is_never_cut() {
        const WINDOWS: u32 = 6;

        let floor = ResponseFloor::new();
        let (socket, mut stream) = over_tls_shaped(u64::MAX, RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let required = RATE * WINDOW.as_secs();
        for window in 0..WINDOWS {
            let before = socket.count();
            offer_plaintext(&mut stream, required * 2)
                .await
                .unwrap_or_else(|error| panic!("window {window} of {WINDOWS}: {error}"));
            assert!(
                socket.count() - before >= required,
                "window {window}: the socket must take a window's worth for this \
                 to prove anything, took {}",
                socket.count() - before
            );
            tokio::time::advance(WINDOW).await;
        }

        assert!(
            !floor.was_cut(),
            "a client whose socket keeps accepting is above the floor, whatever \
             the flush says"
        );
        assert_eq!(
            started.elapsed(),
            WINDOW * WINDOWS,
            "the transfer must outlast several windows to prove anything"
        );
    }

    /// The other half: a TLS client that takes nothing is still cut at two
    /// windows, after the socket's bounded overrun.
    ///
    /// The socket here absorbs 256,397 bytes -- one kernel send buffer plus
    /// one 64 KiB rustls buffer, as #415 measured on Windows loopback -- and
    /// then accepts nothing, while the layer above it keeps taking plaintext
    /// and reporting it written. The overrun is more than two windows require
    /// at this rate and still buys nothing, because it lands in the response's
    /// exempt first window and no window carries credit forward.
    #[tokio::test(start_paused = true)]
    async fn a_tls_client_that_takes_nothing_is_cut_after_the_bounded_overrun() {
        /// The measured overrun on Windows loopback (#415, ADR-0024).
        const OVERRUN: u64 = 256_397;

        let floor = ResponseFloor::new();
        let (socket, mut stream) = over_tls_shaped(OVERRUN, RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let required = RATE * WINDOW.as_secs();

        // The grace window, where the whole overrun is absorbed.
        offer_plaintext(&mut stream, OVERRUN + required)
            .await
            .expect("the first window of a response is exempt");
        assert_eq!(
            socket.count(),
            OVERRUN,
            "the socket takes its buffers and not a byte more"
        );
        tokio::time::advance(WINDOW).await;

        // The second window: the TLS layer takes another window's worth of
        // plaintext, and the socket takes none of it.
        let accepted = offer_plaintext(&mut stream, required)
            .await
            .expect("the second window is not over yet");
        tokio::time::advance(WINDOW).await;

        let error = offer_plaintext(&mut stream, u64::try_from(FRAME).unwrap())
            .await
            .expect_err("a client whose socket takes nothing must be cut");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(floor.was_cut(), "the floor is what cut this client");
        assert!(
            accepted >= required,
            "the layer above must accept a window's worth for this to prove \
             anything, accepted {accepted}"
        );
        assert_eq!(socket.count(), OVERRUN, "nothing more reached the socket");
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the grace window, then the first window the client fails"
        );
    }

    /// `0` is off, and off means no meter at all: no timer, no counter, and
    /// nothing to do per write beyond testing one `Option`.
    #[tokio::test(start_paused = true)]
    async fn the_default_rate_installs_no_meter() {
        let reading = Arc::new(AtomicBool::new(false));
        let floor = ResponseFloor::new();
        let mut stream = floored(BurstThenStall::new(&reading), 0, &floor);

        assert!(
            !stream.meters_throughput(),
            "a rate of 0 must install no meter"
        );

        // A client that takes nothing for a hundred windows is still not cut
        // by the floor; only `write_idle`, which is an hour away here, bounds
        // it at all.
        floor.response_started();
        let waited = tokio::time::timeout(WINDOW * 100, write_until_cut(&mut stream)).await;

        assert!(waited.is_err(), "the floor is off");
        assert!(!floor.was_cut());
    }
    /// A socket that takes everything offered, so no write is ever pending.
    ///
    /// The shape of a perfectly co-operative client, which is what makes it
    /// the one that shows whether the *gateway's* own waiting is charged to
    /// the window.
    struct Accepts;

    impl AsyncRead for Accepts {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for Accepts {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buffer.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// A socket that takes nothing, in three shapes the other sinks here
    /// cannot make.
    ///
    /// - [`TakesNothing::stalls`]: accepts nothing and signals nothing, so the
    ///   window's own timer is the only thing that polls the write again.
    /// - [`TakesNothing::wakes_once_after`]: signals writability once and
    ///   still accepts nothing, which is what `tokio-rustls` does with a full
    ///   plaintext buffer. It ends one blocked span without ending the window,
    ///   which is the only shape that tells a timer armed for the rest of a
    ///   window from one armed for a whole window.
    /// - [`TakesNothing::fails_after`]: resets the connection, while the
    ///   window it is in is already lost.
    ///
    /// `BurstThenStall` cannot stand in for any of them: it takes its whole
    /// burst in one poll, so no span is ever partial, and it never fails.
    struct TakesNothing {
        origin: Instant,
        wake_after: Option<Duration>,
        woken: bool,
        fail_after: Option<Duration>,
        sleep: Pin<Box<Sleep>>,
    }

    impl TakesNothing {
        /// Accepts nothing, ever, and schedules nothing.
        fn stalls() -> Self {
            Self {
                origin: Instant::now(),
                wake_after: None,
                woken: false,
                fail_after: None,
                sleep: Box::pin(tokio::time::sleep(Duration::ZERO)),
            }
        }

        /// As [`Self::stalls`], but wakes the writer once after `delay`
        /// without taking anything.
        fn wakes_once_after(delay: Duration) -> Self {
            Self {
                wake_after: Some(delay),
                ..Self::stalls()
            }
        }

        /// As [`Self::stalls`], but fails every write from `delay` onwards.
        fn fails_after(delay: Duration) -> Self {
            Self {
                fail_after: Some(delay),
                ..Self::stalls()
            }
        }

        fn since_start(&self) -> Duration {
            Instant::now().saturating_duration_since(self.origin)
        }

        fn failing(&self) -> bool {
            self.fail_after
                .is_some_and(|delay| self.since_start() >= delay)
        }

        /// Takes nothing. Schedules the one spurious wake, if it is still owed.
        fn stall(&mut self, cx: &mut Context<'_>) {
            let owed = if self.woken { None } else { self.wake_after };
            if let Some(delay) = owed {
                self.woken = true;
                self.sleep.as_mut().reset(self.origin + delay);
                let _ = self.sleep.as_mut().poll(cx);
            }
        }
    }

    impl AsyncRead for TakesNothing {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for TakesNothing {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            _buffer: &[u8],
        ) -> Poll<io::Result<usize>> {
            let this = self.get_mut();
            if this.failing() {
                return Poll::Ready(Err(io::Error::from(io::ErrorKind::ConnectionReset)));
            }
            this.stall(cx);
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            if this.failing() {
                return Poll::Ready(Err(io::Error::from(io::ErrorKind::ConnectionReset)));
            }
            this.stall(cx);
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Writes frames without flushing between them, which is what hyper does:
    /// #415 measured 702 `poll_write` polls against 58 `poll_flush` polls in
    /// the thirty seconds before a cut.
    async fn write_unflushed_until_cut<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut IdleTimeoutStream<S>,
    ) -> io::Error {
        loop {
            if let Err(error) = stream.write_all(&[b'x'; FRAME]).await {
                return error;
            }
        }
    }

    /// Arming the floor is the response body's job, and wrapping is the
    /// arming: `serve` puts a [`MeteredResponse`] around every response body,
    /// and nothing else in the gateway calls `response_started`.
    ///
    /// Every other test in this module arms the floor by hand, so deleting
    /// that call from `MeteredResponse::new` passed the whole suite -- with no
    /// response ever measured and the feature inert.
    #[tokio::test(start_paused = true)]
    async fn wrapping_a_response_is_what_arms_the_floor() {
        let floor = ResponseFloor::new();
        let mut stream = floored(TakesNothing::stalls(), RATE, &floor);

        // The body is never polled: holding it is the whole of the arming.
        let body = MeteredResponse::new((), floor.clone());

        let error = tokio::time::timeout(WINDOW * 4, write_until_cut(&mut stream))
            .await
            .expect("a wrapped response arms the floor, which cuts this client");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(floor.was_cut());
        drop(body);
    }

    /// Dropping the body is the disarming, which is what makes the floor per
    /// response rather than per connection: the keep-alive wait that follows a
    /// response must not be measured against it.
    #[tokio::test(start_paused = true)]
    async fn dropping_a_response_is_what_disarms_the_floor() {
        let floor = ResponseFloor::new();
        let mut stream = floored(TakesNothing::stalls(), RATE, &floor);

        drop(MeteredResponse::new((), floor.clone()));

        let waited = tokio::time::timeout(WINDOW * 4, write_until_cut(&mut stream)).await;

        assert!(
            waited.is_err(),
            "the response is over, so nothing is owed and no window runs"
        );
        assert!(!floor.was_cut());
    }

    /// The floor is measured on the write arm as well as the flush arm.
    ///
    /// `write_frame` flushes every frame, so every cut in this module could
    /// have come from `poll_flush` alone -- and over TLS that is the arm #415
    /// measured as 8% of the write-path polls. This writes without flushing,
    /// as hyper does while a response streams.
    ///
    /// It also pins the grace period on a response's *first* window. The other
    /// cut tests here deliver a burst or a bounded overrun that meets the
    /// first window on credit, so nothing held the exemption itself.
    #[tokio::test(start_paused = true)]
    async fn a_response_written_without_a_flush_is_still_measured() {
        let floor = ResponseFloor::new();
        let mut stream = floored(TakesNothing::stalls(), RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let error = tokio::time::timeout(WINDOW * 4, write_unflushed_until_cut(&mut stream))
            .await
            .expect("the write arm must cut a client that takes nothing");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(floor.was_cut());
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the grace window, then the first window the client fails"
        );
    }

    /// The floor's boundary, driven directly.
    ///
    /// A window requires `min_response_rate * WINDOW` bytes and is met at
    /// exactly that count: ADR-0023's first validation item is that a client
    /// *at or above* the floor is never cut. Neither edge is reachable through
    /// a socket -- `PacedSink` cannot deliver an exact count at an exact
    /// instant -- so the meter is driven here instead, with the counter fed
    /// through a [`CountingStream`] as production feeds it.
    #[tokio::test(start_paused = true)]
    async fn a_window_is_met_at_exactly_the_required_count() {
        /// `true` when a window carrying `delivered` bytes cuts the client.
        async fn cuts_after(delivered: u64) -> bool {
            let floor = ResponseFloor::new();
            let socket = SocketProgress::new();
            let mut meter = RateMeter::new(RATE, floor.clone(), socket.clone());
            let mut counted = CountingStream::new(Accepts, socket.clone());
            let mut cx = Context::from_waker(Waker::noop());

            floor.response_started();
            assert!(!meter.observe(&mut cx, true), "the window has not run yet");
            tokio::time::advance(WINDOW).await;
            assert!(
                !meter.observe(&mut cx, true),
                "the first window is the grace period"
            );

            counted
                .write_all(&vec![
                    b'x';
                    usize::try_from(delivered).expect("the count fits")
                ])
                .await
                .expect("the sink takes everything");
            tokio::time::advance(WINDOW).await;
            meter.observe(&mut cx, true)
        }

        let required = RATE * WINDOW.as_secs();

        assert!(
            !cuts_after(required).await,
            "a client delivering exactly the floor must be kept"
        );
        assert!(
            cuts_after(required - 1).await,
            "a client one byte below the floor must be cut"
        );
    }

    /// The other half of `a_slow_but_steady_client_above_the_floor_is_never_cut`.
    ///
    /// Both existing cut tests stall completely, so nothing distinguished a
    /// floor of `rate * WINDOW` bytes a window from one of `rate` bytes a
    /// window -- a floor ten times too permissive, which no stalled client can
    /// tell apart because it delivers nothing either way. This client is
    /// steadily above the second and steadily below the first.
    #[tokio::test(start_paused = true)]
    async fn a_steady_client_below_the_floor_is_cut() {
        // A fifth of the floor: comfortably above the `RATE` bytes a window a
        // per-second requirement would ask for, and comfortably below the
        // `RATE * 10` a window the floor does ask for.
        const CLIENT_RATE: u64 = RATE / 5;

        let floor = ResponseFloor::new();
        let mut stream = floored(PacedSink::new(CLIENT_RATE, 256), RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let error = tokio::time::timeout(WINDOW * 6, write_until_cut(&mut stream))
            .await
            .expect("a client steadily below the floor must be cut");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(floor.was_cut());
        assert!(
            started.elapsed() >= WINDOW * 2 && started.elapsed() < WINDOW * 4,
            "the cut comes after the grace window and the window it failed, took {:?}",
            started.elapsed()
        );
    }

    /// The counter wraps rather than overflowing, so the delta is taken
    /// wrapping too. A saturating subtraction reads a wrapped total as a
    /// client that delivered nothing and cuts one that is delivering.
    ///
    /// No test can drive a counter 2^64 bytes, so it is seeded next to the
    /// boundary, as `selection`'s `a_cursor_at_the_wrap_keeps_rotating` is.
    #[tokio::test(start_paused = true)]
    async fn a_counter_at_the_wrap_still_credits_its_window() {
        let required = RATE * WINDOW.as_secs();
        let floor = ResponseFloor::new();
        let socket = SocketProgress::new();
        // Half the requirement short of the boundary, so the window's bytes
        // straddle it.
        socket.seed(u64::MAX - required / 2);

        let mut meter = RateMeter::new(RATE, floor.clone(), socket.clone());
        let mut counted = CountingStream::new(Accepts, socket.clone());
        let mut cx = Context::from_waker(Waker::noop());

        floor.response_started();
        assert!(!meter.observe(&mut cx, true), "the window has not run yet");
        tokio::time::advance(WINDOW).await;
        assert!(
            !meter.observe(&mut cx, true),
            "the first window is the grace period"
        );

        counted
            .write_all(&vec![
                b'x';
                usize::try_from(required).expect("the count fits")
            ])
            .await
            .expect("the sink takes everything");
        tokio::time::advance(WINDOW).await;

        assert!(
            !meter.observe(&mut cx, true),
            "a wrapped total is a delta, not a client that delivered nothing"
        );
    }

    /// A connection that sat idle between two responses must not have that
    /// idle time charged to the second one: the span in progress when a
    /// response ends goes with it.
    ///
    /// `a_new_response_starts_its_own_window` starts its second response in
    /// the instant the first ended, so the span was always zero and nothing
    /// held this. A keep-alive connection is the shape that does not.
    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_does_not_shorten_the_next_response() {
        let floor = ResponseFloor::new();
        let mut stream = floored(TakesNothing::stalls(), RATE, &floor);

        // A first response, abandoned part-way through its grace window.
        floor.response_started();
        let abandoned = tokio::time::timeout(WINDOW / 2, write_until_cut(&mut stream)).await;
        assert!(abandoned.is_err(), "the grace window cannot cut anyone");
        floor.response_finished();

        // Then a keep-alive wait: a whole window with nothing in flight and
        // nothing polling the stream.
        tokio::time::advance(WINDOW).await;

        floor.response_started();
        let started = Instant::now();
        let error = tokio::time::timeout(WINDOW * 4, write_until_cut(&mut stream))
            .await
            .expect("the second response is measured, and this client is cut");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "the second response gets a whole grace window of its own"
        );
    }

    /// Time that followed a write the socket *took* is charged to nobody.
    ///
    /// The gateway may have spent it waiting for the upstream, which is not
    /// the client's fault. This client takes everything the instant it is
    /// offered and is handed one small frame a window; charging those gaps to
    /// the window would cut the most co-operative client there is, for the
    /// gateway's own slowness.
    #[tokio::test(start_paused = true)]
    async fn time_the_gateway_spent_waiting_is_not_charged_to_the_client() {
        let floor = ResponseFloor::new();
        let mut stream = floored(Accepts, RATE, &floor);
        floor.response_started();

        for frame in 0..5 {
            write_frame(&mut stream, &[b'x'; FRAME])
                .await
                .unwrap_or_else(|error| panic!("frame {frame}: {error}"));
            // The next frame is a whole window away, from the upstream.
            tokio::time::advance(WINDOW).await;
        }

        assert!(
            !floor.was_cut(),
            "a client that takes everything offered must not be cut for the \
             gateway's own waiting"
        );
    }

    /// A window ends `WINDOW` after it began, counting only the time the
    /// gateway was held: a blocked span ended by something other than the
    /// window's own timer leaves that timer to cover the remainder, not
    /// another whole window.
    ///
    /// The shape that shows it is a peer that signals writability and then
    /// takes nothing. Without it every arming in this module happens with an
    /// empty window, where a timer set for the remainder and one set for a
    /// whole window are the same timer.
    #[tokio::test(start_paused = true)]
    async fn a_window_ends_on_time_after_a_spurious_wake() {
        const WAKE: Duration = Duration::from_secs(3);

        let floor = ResponseFloor::new();
        let mut stream = floored(TakesNothing::wakes_once_after(WAKE), RATE, &floor);
        floor.response_started();

        let started = Instant::now();
        let error = tokio::time::timeout(WINDOW * 4, write_until_cut(&mut stream))
            .await
            .expect("a client that takes nothing is cut");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            started.elapsed(),
            WINDOW * 2,
            "a wake inside the window must not push its end out by its own length"
        );
    }

    /// A write that already failed is not relabelled as a slow client.
    ///
    /// The connection is ending either way, and the floor must not take the
    /// attribution for another failure: a client that resets mid-response
    /// would otherwise be logged `client_too_slow`, which says the gateway cut
    /// it, instead of `client_abort`.
    #[tokio::test(start_paused = true)]
    async fn a_write_that_failed_is_not_relabelled_as_a_slow_client() {
        let floor = ResponseFloor::new();
        // The reset lands on the poll that would otherwise close the window
        // this client has already lost.
        let mut stream = floored(TakesNothing::fails_after(WINDOW * 2), RATE, &floor);
        floor.response_started();

        let error = tokio::time::timeout(WINDOW * 4, write_until_cut(&mut stream))
            .await
            .expect("the write fails");

        assert_eq!(
            error.kind(),
            io::ErrorKind::ConnectionReset,
            "the socket's own failure is the one reported"
        );
        assert!(
            !floor.was_cut(),
            "a reset connection is a client abort, not a slow client"
        );
    }
}
