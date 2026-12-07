//! A connection that has ended must not keep memory in the gateway.
//!
//! The accept loop keeps every connection's task in a set so that shutdown can
//! wait for them. A finished task stays in that set, with its allocation, until
//! it is joined. This test opens and closes many connections and checks that
//! the process does not grow with their number.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use connduit::config::{Limits, Timeouts, ValidatedConfig};
use connduit::{AppState, serve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Connections opened before the first measurement, so that pools, buffers and
/// the allocator's own reserves are already at their working size.
const WARM_UP: usize = 3_000;
/// Connections opened between the two measurements.
const MEASURED: usize = 40_000;
/// Growth allowed across `MEASURED` connections. Retaining every finished task
/// measured about 14 MiB here, and joining them about 0.1 MiB.
const ALLOWED_GROWTH_KIB: u64 = 4 * 1024;

fn config() -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: Vec::new(),
        routes: Vec::new(),
    }
}

/// Resident memory of this process in KiB, or `None` where it cannot be read.
fn resident_kib() -> Option<u64> {
    let pid = std::process::id().to_string();

    if cfg!(target_os = "linux") {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
        return line.split_whitespace().nth(1)?.parse().ok();
    }

    let output = if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .ok()?
    } else {
        std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .ok()?
    };
    let text = String::from_utf8_lossy(&output.stdout);
    // `tasklist` prints the size last, as "12,345 K"; `ps` prints the number.
    let field = text.trim().rsplit("\",\"").next()?;
    let digits: String = field.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// One request on its own connection, read to the end.
async fn one_connection(address: SocketAddr) {
    let mut stream = TcpStream::connect(address)
        .await
        .expect("connect to the gateway");
    stream
        .write_all(b"GET /nowhere HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write the request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read the response");
    assert!(
        response.starts_with(b"HTTP/1.1 404"),
        "the gateway answers every connection"
    );
}

async fn open_and_close(address: SocketAddr, count: usize) {
    let next = Arc::new(AtomicUsize::new(0));
    let workers: Vec<_> = (0..16)
        .map(|_| {
            let next = Arc::clone(&next);
            tokio::spawn(async move {
                while next.fetch_add(1, Ordering::Relaxed) < count {
                    one_connection(address).await;
                }
            })
        })
        .collect();
    for worker in workers {
        worker.await.expect("a client worker finishes");
    }
    // Let the last connection tasks end before memory is read.
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_does_not_grow_with_the_number_of_closed_connections() {
    let Some(_) = resident_kib() else {
        eprintln!("resident memory cannot be read on this platform; nothing checked");
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let client = connduit::forwarding::build_client().expect("the test client builds");
    tokio::spawn(serve(listener, AppState::new(config(), client)));

    open_and_close(address, WARM_UP).await;
    let before = resident_kib().expect("memory was readable a moment ago");

    open_and_close(address, MEASURED).await;
    let after = resident_kib().expect("memory was readable a moment ago");

    let growth = after.saturating_sub(before);
    assert!(
        growth < ALLOWED_GROWTH_KIB,
        "{MEASURED} closed connections left {growth} KiB behind \
         ({before} KiB before, {after} KiB after)"
    );
}
