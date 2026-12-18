//! A connection that has ended must not keep memory in the gateway.
//!
//! The accept loop keeps every connection's task in a set so that shutdown can
//! wait for them. A finished task stays in that set, with its allocation, until
//! it is joined. This test drives connections through the gateway and checks
//! that the set drains rather than growing by one entry for every connection
//! the process ever accepted.
//!
//! **It measures the set, not the process.** An earlier version inferred the
//! same thing from resident memory, which forced two compromises: a budget of
//! 4 MiB to clear the operating system's noise, against a signal of about
//! 0.1 MiB healthy and 14 MiB broken; and 43,000 connections to make that
//! signal visible at all. Both are gone. 43,000 rapid connections to one
//! destination port also exhausted the ephemeral port space, so the test
//! failed in `TcpStream::connect` with `WSAETIMEDOUT` before the assertion ran
//! -- it measured the machine, not the gateway (#450).
//!
//! The gauge counts set membership rather than live connections, which is the
//! whole point: a task that decremented a counter as it exited would read zero
//! while every finished task still sat in the set unjoined, and that is the
//! regression. `serve` publishes the set's own `len`, so the number cannot
//! drift from the set it describes.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use connduit::config::{Limits, Timeouts, ValidatedConfig};
use connduit::{AppState, serve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Connections opened and closed before the set is checked.
///
/// The broken version grew the set by one for every connection, so any count
/// above a handful is conclusive. This is small enough to stay far inside the
/// ephemeral port range on every supported platform, which is what the
/// 43,000-connection version was not.
const CONNECTIONS: usize = 500;

/// Client connections in flight at once.
const WORKERS: usize = 16;

/// Scheduler turns allowed for the accept loop to join what it spawned.
///
/// Not a timeout: each turn yields to the runtime so the accept loop can run,
/// and the loop exits as soon as the set is empty. The bound only stops a
/// regression from hanging the suite instead of failing it, which is the
/// hazard `AGENTS.md` records for deadlines in tests.
const TURNS: usize = 50_000;

fn config() -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        // Port zero: the test owns its ports, and a fixed one fails the suite
        // when anything else on the machine holds it (`AGENTS.md`, and #420).
        admin_address: "127.0.0.1:0"
            .parse()
            .expect("the test admin address parses"),
        timeouts: Timeouts::default(),
        limits: Limits::default(),
        upstreams: Vec::new(),
        routes: Vec::new(),
    }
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
    let workers: Vec<_> = (0..WORKERS)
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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_connection_does_not_stay_in_the_task_set() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let client = connduit::forwarding::build_client().expect("the test client builds");
    let state = AppState::new(config(), client);
    // Taken before the state moves into `serve`.
    let counters = state.counters_handle();
    tokio::spawn(serve(listener, state));

    open_and_close(address, CONNECTIONS).await;

    // Every client future has completed, so every connection has been answered
    // and closed. What remains is for the accept loop to join the tasks, which
    // it does as they end -- so this settles in a few turns unless they are
    // not being joined at all.
    let mut remaining = counters.connection_tasks();
    let mut turns = 0;
    while remaining > 0 && turns < TURNS {
        tokio::task::yield_now().await;
        remaining = counters.connection_tasks();
        turns += 1;
    }

    assert_eq!(
        remaining, 0,
        "{CONNECTIONS} closed connections left {remaining} tasks in the set \
         after {turns} scheduler turns; finished tasks are not being joined"
    );
}
