//! Connection-accepting layer with a hard concurrency bound.
//!
//! The limit is enforced by acquiring a permit **before** accepting, so the
//! gateway never takes ownership of a connection it cannot serve. Extra clients
//! wait in the kernel backlog rather than being accepted and dropped, which is
//! what the contract asks for.
//!
//! The permit is attached to the connection itself, so it is released when the
//! connection is dropped, on every exit path.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// A listener that accepts at most `limit` connections at a time.
#[derive(Debug)]
pub struct LimitedListener {
    inner: TcpListener,
    permits: Arc<Semaphore>,
    limit: usize,
}

impl LimitedListener {
    /// Wraps a bound listener with a connection limit.
    ///
    /// # Panics
    ///
    /// Panics if `limit` is zero. A zero limit cannot serve traffic, so it is a
    /// programming error rather than a runtime condition; configuration
    /// validation rejects it before this is reached.
    #[must_use]
    pub fn new(inner: TcpListener, limit: usize) -> Self {
        assert!(limit > 0, "a connection limit of zero cannot serve traffic");

        Self {
            inner,
            permits: Arc::new(Semaphore::new(limit)),
            limit,
        }
    }

    /// The configured limit.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Connections currently holding a permit.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.limit - self.permits.available_permits()
    }
}

impl Listener for LimitedListener {
    type Io = PermitStream;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        {
            // Acquire first: the accept happens only when a slot is free.
            let permit = Arc::clone(&self.permits)
                .acquire_owned()
                .await
                .expect("the connection semaphore is never closed");

            loop {
                match self.inner.accept().await {
                    Ok((stream, address)) => {
                        return (
                            PermitStream {
                                inner: stream,
                                _permit: permit,
                            },
                            address,
                        );
                    }
                    // The peer vanished between the SYN and the accept; try again
                    // with the same permit rather than losing the slot.
                    Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
                    Err(_) => {
                        // Transient resource exhaustion; back off briefly. The
                        // `Listener` trait has no error channel, so a loop is the
                        // only option, and it keeps the permit.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// A connection that owns the permit keeping it inside the limit.
#[derive(Debug)]
pub struct PermitStream {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
}

/// How the client reached the gateway on this connection.
///
/// It is what the gateway observed, so it is the value forwarding metadata
/// reports to the upstream, whatever the client claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scheme {
    /// A plaintext listener.
    #[default]
    Http,
    /// A listener with a `tls` table, after a completed handshake.
    Https,
}

impl Scheme {
    /// The value for `X-Forwarded-Proto`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

/// The peer address of an accepted connection.
///
/// A local wrapper is required: `axum` implements `Connected` only for its own
/// listener types, and the orphan rule forbids implementing it for
/// `SocketAddr` here. The handler extracts this through `ConnectInfo`.
#[derive(Debug, Clone, Copy)]
pub struct PeerAddr(pub std::net::SocketAddr);

impl PeerAddr {
    /// The peer's IP address, for trust decisions.
    #[must_use]
    pub fn ip(&self) -> std::net::IpAddr {
        self.0.ip()
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, LimitedListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, LimitedListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

/// The same mapping for a plain `TcpListener`.
///
/// Neither this impl nor the one above runs in this repository. Reaching
/// either needs `into_make_service_with_connect_info`, which appears nowhere,
/// and `axum::serve::IncomingStream` has no public constructor.
///
/// They are kept deliberately (#350). `listener` is a public module, so an
/// embedder serving one of these listeners through `axum::serve` needs them to
/// get a peer address out, and nothing else in this crate provides that. The
/// cost of keeping them is two unreachable functions and the mutation
/// survivors they produce; the cost of removing them is deciding that
/// embedding through `axum::serve` is unsupported, which is a larger claim
/// than the tidiness is worth.
///
/// The comment this replaced said they served "the unlimited listener the
/// tests and `serve` use". Neither clause was true, which is worth recording:
/// a justification that names a caller is wrong as soon as that caller stops
/// existing, so this one names the use instead.
impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TcpListener>>
    for PeerAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, TcpListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

impl AsyncRead for PermitStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buffer)
    }
}

impl AsyncWrite for PermitStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buffer)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    use axum::serve::Listener;

    use super::LimitedListener;

    /// Polls until `condition` holds, without a fixed sleep.
    async fn wait_until<F: Fn() -> bool>(condition: F, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn the_limit_holds_and_the_third_connection_waits() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let address = listener.local_addr().expect("read the address");
        let mut limited = LimitedListener::new(listener, 2);

        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepted);
        tokio::spawn(async move {
            loop {
                let (stream, _addr) = limited.accept().await;
                counter.fetch_add(1, Ordering::SeqCst);

                // Model a real connection: hold the permit until the peer closes.
                tokio::spawn(async move {
                    let mut stream = stream;
                    let mut buffer = [0u8; 64];
                    loop {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                });
            }
        });

        let first = TcpStream::connect(address).await.expect("first client");
        let second = TcpStream::connect(address).await.expect("second client");
        wait_until(|| accepted.load(Ordering::SeqCst) == 2, "two accepts").await;

        let third = TcpStream::connect(address).await.expect("third client");
        // Give the accept loop a chance to run; it must not have a permit.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            2,
            "a third connection must wait while two are held"
        );

        drop(first);
        wait_until(|| accepted.load(Ordering::SeqCst) == 3, "the third accept").await;
        drop((second, third));
    }

    #[tokio::test]
    async fn the_limit_is_reported() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");

        let limited = LimitedListener::new(listener, 7);
        assert_eq!(limited.limit(), 7);
        assert_eq!(limited.in_flight(), 0);
    }
}
