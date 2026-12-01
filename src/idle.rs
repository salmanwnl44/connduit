//! Per-operation idle deadlines at the I/O layer.
//!
//! `HTTP_CONTRACT.md` requires `read_idle` and `write_idle` to bound the actual
//! reads and writes, not the time around a request future. This wrapper sits
//! between the socket and Hyper: each poll arms a deadline, progress re-arms it,
//! and expiry surfaces as an I/O error so the connection is aborted mid-stream.
//!
//! It is deliberately per operation. A total deadline would cut a healthy slow
//! transfer; an idle deadline only fires when no bytes move.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

/// Wraps a stream and aborts a read or write that stays idle too long.
#[derive(Debug)]
pub struct IdleTimeoutStream<S> {
    inner: S,
    read_idle: Duration,
    write_idle: Duration,
    read_deadline: Pin<Box<Sleep>>,
    write_deadline: Pin<Box<Sleep>>,
}

impl<S> IdleTimeoutStream<S> {
    /// Wraps `inner` with the two idle bounds.
    #[must_use]
    pub fn new(inner: S, read_idle: Duration, write_idle: Duration) -> Self {
        Self {
            inner,
            read_idle,
            write_idle,
            read_deadline: Box::pin(tokio::time::sleep(read_idle)),
            write_deadline: Box::pin(tokio::time::sleep(write_idle)),
        }
    }

    fn arm_read(&mut self) {
        self.read_deadline
            .as_mut()
            .reset(Instant::now() + self.read_idle);
    }

    fn arm_write(&mut self) {
        self.write_deadline
            .as_mut()
            .reset(Instant::now() + self.write_idle);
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

        if this.read_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(timed_out("read idle timeout")));
        }

        let result = Pin::new(&mut this.inner).poll_read(cx, buffer);

        if matches!(result, Poll::Ready(Ok(()))) {
            this.arm_read();
        }

        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for IdleTimeoutStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();

        if this.write_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(timed_out("write idle timeout")));
        }

        let result = Pin::new(&mut this.inner).poll_write(cx, buffer);

        if matches!(result, Poll::Ready(Ok(_))) {
            this.arm_write();
        }

        result
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();

        if this.write_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(timed_out("write idle timeout")));
        }

        let result = Pin::new(&mut this.inner).poll_flush(cx);

        if matches!(result, Poll::Ready(Ok(()))) {
            this.arm_write();
        }

        result
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();

        if this.write_deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(timed_out("write idle timeout")));
        }

        let result = Pin::new(&mut this.inner).poll_shutdown(cx);

        if matches!(result, Poll::Ready(Ok(()))) {
            this.arm_write();
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    use super::IdleTimeoutStream;

    #[tokio::test]
    async fn a_stalled_read_aborts_at_the_deadline() {
        let (input, _peer) = duplex(64);
        let mut stream =
            IdleTimeoutStream::new(input, Duration::from_millis(50), Duration::from_secs(5));

        let mut buffer = [0u8; 1];
        let error = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buffer))
            .await
            .expect("the read must not hang")
            .expect_err("a stalled read must fail");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn a_stalled_write_aborts_at_the_deadline() {
        // Capacity one, and the peer never reads: the second byte cannot move.
        let (output, _peer) = duplex(1);
        let mut stream =
            IdleTimeoutStream::new(output, Duration::from_secs(5), Duration::from_millis(50));

        stream
            .write_all(b"a")
            .await
            .expect("the buffered byte is accepted");

        let error = tokio::time::timeout(Duration::from_secs(1), stream.write_all(b"b"))
            .await
            .expect("the write must not hang")
            .expect_err("a stalled write must fail");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn activity_re_arms_the_deadline() {
        let (output, mut peer) = duplex(64);
        let mut stream =
            IdleTimeoutStream::new(output, Duration::from_millis(80), Duration::from_millis(80));

        for _ in 0..4 {
            stream
                .write_all(b"x")
                .await
                .expect("a moving write succeeds");
            tokio::time::sleep(Duration::from_millis(30)).await;
            let mut buffer = [0u8; 1];
            peer.read_exact(&mut buffer)
                .await
                .expect("the byte arrives");
        }
    }
}
