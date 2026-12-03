//! Spike S1: client pooling, stale reuse, and cancellation.
//!
//! These tests exist to answer questions the design depends on, not to test
//! production code. Each asserts a claim that will be written into the spike
//! document; if a claim is wrong, the test fails and the design changes.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use connduit::forwarding::build_client;

/// A backend that counts connections and optionally closes after one response.
fn backend(close_after_first: bool) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");
    let connections = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&connections);

    std::thread::spawn(move || {
        loop {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);

            let mut served = 0usize;
            loop {
                let mut buffer = [0u8; 4096];
                let Ok(read) = socket.read(&mut buffer) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                served += 1;

                let body = "ok";
                let connection = if close_after_first {
                    "close"
                } else {
                    "keep-alive"
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: {connection}\r\n\r\n{body}",
                    body.len()
                );
                if socket.write_all(response.as_bytes()).is_err() {
                    break;
                }
                let _ = socket.flush();

                if close_after_first || served >= 3 {
                    break;
                }
            }
        }
    });

    (address, connections)
}

#[tokio::test]
async fn sequential_requests_reuse_one_connection() {
    let (address, connections) = backend(false);
    let client = build_client().expect("the client builds");

    for _ in 0..3 {
        let response = client
            .get(format!("http://{address}/"))
            .send()
            .await
            .expect("the request completes");
        assert_eq!(response.status(), 200);
    }

    assert_eq!(
        connections.load(Ordering::SeqCst),
        1,
        "three sequential requests must reuse one connection"
    );
}

#[tokio::test]
async fn a_server_closed_connection_is_replaced_transparently() {
    let (address, connections) = backend(true);
    let client = build_client().expect("the client builds");

    for _ in 0..2 {
        let response = client
            .get(format!("http://{address}/"))
            .send()
            .await
            .expect("a closed idle connection must not surface as an error");
        assert_eq!(response.status(), 200);
    }

    assert_eq!(
        connections.load(Ordering::SeqCst),
        2,
        "a server that closes after each response forces a new connection"
    );
}

#[tokio::test]
async fn cancelling_a_request_leaves_the_client_usable() {
    use std::time::Duration;

    // A backend that never answers, so the request can only end by cancellation.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a stalling port");
    let stalled = listener.local_addr().expect("read the stalled address");
    std::thread::spawn(move || {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept() {
            held.push(socket); // accept and never respond
        }
    });

    let (healthy, _) = backend(false);
    let client = build_client().expect("the client builds");

    let cancelled = tokio::time::timeout(
        Duration::from_millis(100),
        client.get(format!("http://{stalled}/")).send(),
    )
    .await;
    assert!(cancelled.is_err(), "the stalled request must time out");

    // The same client must still work afterwards.
    let response = client
        .get(format!("http://{healthy}/"))
        .send()
        .await
        .expect("the client remains usable after cancellation");
    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn a_refused_connection_is_distinguishable_from_a_timeout() {
    // A port obtained by binding `127.0.0.1:0` and dropping the listener is not
    // reserved: the ephemeral range is shared with every other test in the run.
    // On Windows CI another test was handed this port between the drop and the
    // connect and answered with a 200, so the client saw a success instead of a
    // refusal. Port 1 is privileged, so no test can bind it, and connecting to it
    // is unprivileged and refused.
    let refused = "127.0.0.1:1";
    use std::time::Duration;

    let client = build_client().expect("the client builds");
    // A bounded wait turns a filtered port into a failed assertion rather than a
    // hung job.
    let attempt = tokio::time::timeout(
        Duration::from_secs(5),
        client.get(format!("http://{refused}/")).send(),
    )
    .await
    .expect("connecting to a closed loopback port must not hang");
    let error = attempt.expect_err("a refused connection must fail");

    assert!(
        error.is_connect(),
        "a refused connection must be reportable as a connect failure, got {error:?}"
    );
}
