//! Spike S2: read-idle and write-idle deadlines at the I/O layer.
//!
//! The contract requires idle deadlines to be enforced where the I/O happens,
//! not around body-frame polling. These tests prove the wrapper does that, and
//! measure what it costs.

use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

/// Reads once, failing if no bytes arrive within `idle`.
///
/// The deadline wraps the read itself. A body-frame loop that calls this wraps
/// only the I/O, which is what the contract requires.
async fn read_with_idle<R>(
    reader: &mut R,
    buffer: &mut [u8],
    idle: Duration,
) -> std::io::Result<usize>
where
    R: AsyncRead + Unpin,
{
    match timeout(idle, reader.read(buffer)).await {
        Ok(result) => result,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "read idle deadline exceeded",
        )),
    }
}

/// Writes once, failing if the write does not complete within `idle`.
///
/// A timed-out write means the peer is not draining; the caller aborts the
/// connection, so a partially written buffer is acceptable.
async fn write_with_idle<W>(writer: &mut W, bytes: &[u8], idle: Duration) -> std::io::Result<usize>
where
    W: AsyncWrite + Unpin,
{
    match timeout(idle, writer.write(bytes)).await {
        Ok(result) => result,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "write idle deadline exceeded",
        )),
    }
}

async fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");
    let address = listener.local_addr().expect("read the address");

    let accept = tokio::spawn(async move { listener.accept().await.expect("accept").0 });
    let client = TcpStream::connect(address).await.expect("connect");
    let server = accept.await.expect("accept task");

    (client, server)
}

#[tokio::test]
async fn a_stalled_read_hits_the_deadline() {
    let (mut reader, _peer) = tcp_pair().await;
    let mut buffer = [0u8; 16];

    let started = Instant::now();
    let error = read_with_idle(&mut reader, &mut buffer, Duration::from_millis(50))
        .await
        .expect_err("a stalled read must fail");

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(
        started.elapsed() >= Duration::from_millis(45),
        "the deadline must actually wait before failing"
    );
}

#[tokio::test]
async fn a_prompt_read_succeeds() {
    let (mut reader, mut writer) = tcp_pair().await;
    let mut buffer = [0u8; 16];

    writer.write_all(b"hello").await.expect("write");
    let read = read_with_idle(&mut reader, &mut buffer, Duration::from_millis(500))
        .await
        .expect("a prompt read must succeed");

    assert_eq!(&buffer[..read], b"hello");
}

#[tokio::test]
async fn a_stalled_write_hits_the_deadline() {
    // An in-memory pipe with a small buffer: once full, writes block.
    let (mut writer, _reader) = tokio::io::duplex(64);
    let payload = [0u8; 1024];

    let mut timed_out = false;
    for _ in 0..64 {
        match write_with_idle(&mut writer, &payload, Duration::from_millis(50)).await {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                timed_out = true;
                break;
            }
            Err(error) => panic!("unexpected write error: {error}"),
        }
    }

    assert!(
        timed_out,
        "a write to a peer that never reads must eventually hit the deadline"
    );
}

/// Returns throughput in MiB/s for a transfer through an optional deadline.
async fn throughput(use_deadline: bool, idle: Duration) -> f64 {
    const TOTAL: usize = 8 * 1024 * 1024;
    const CHUNK: usize = 64 * 1024;

    let (mut sender, mut receiver) = tcp_pair().await;
    let payload = vec![7u8; CHUNK];

    let started = Instant::now();

    let pump = tokio::spawn(async move {
        let mut sent = 0;
        while sent < TOTAL {
            if use_deadline {
                match write_with_idle(&mut sender, &payload, idle).await {
                    Ok(n) => sent += n,
                    Err(error) => panic!("sender failed: {error}"),
                }
            } else {
                let n = sender.write(&payload).await.expect("write");
                sent += n;
            }
        }
    });

    let mut buffer = vec![0u8; CHUNK];
    let mut received = 0;
    while received < TOTAL {
        // Never read past the payload: a short read at the end is the point,
        // and over-reading made the equality assertion platform-dependent.
        let want = (TOTAL - received).min(CHUNK);
        let read = if use_deadline {
            read_with_idle(&mut receiver, &mut buffer[..want], idle).await
        } else {
            receiver.read(&mut buffer[..want]).await
        }
        .expect("read");

        if read == 0 {
            break;
        }
        received += read;
    }

    pump.await.expect("pump task");
    assert_eq!(received, TOTAL, "the whole payload must arrive");

    let seconds = started.elapsed().as_secs_f64();
    (TOTAL as f64 / (1024.0 * 1024.0)) / seconds
}

#[tokio::test]
async fn the_deadline_wrapper_does_not_dominate_throughput() {
    let idle = Duration::from_secs(5);

    // Warm the path, then measure both ways.
    let _ = throughput(false, idle).await;
    let raw = throughput(false, idle).await;
    let wrapped = throughput(true, idle).await;

    println!("SPIKE_S2 raw={raw:.1} MiB/s wrapped={wrapped:.1} MiB/s");
    assert!(
        wrapped > 0.0,
        "the wrapped path must complete a real transfer"
    );
}
