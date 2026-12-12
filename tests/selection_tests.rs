//! Round-robin target selection, end to end.
//!
//! Each test points one upstream at several loopback backends and asserts
//! which of them served each request. Nothing here touches the public
//! internet.
//!
//! # Why these tests assert counts and order rather than reachability
//!
//! "Both targets were reached" is satisfied by a selector that picks at
//! random, and by one that picks the first target nine times out of ten. Only
//! a distribution distinguishes round robin from either, so these tests pin
//! the sequence when requests are sequential and the exact counts when they
//! are concurrent.
//!
//! They are also what proves rotation happens at all, which was measured
//! rather than assumed: reverting the handler to `targets.first()` turns the
//! sequences below into a single repeated name and the concurrent count into
//! `[10, 0]`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A client built the way the gateway builds its own.
///
/// `reqwest::Client::new()` panics here: the crate pulls reqwest in with
/// manual roots and no crypto provider (ADR-0019), so the provider has to
/// come from the gateway's builder.
fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

/// The order in which backends served requests, shared by every backend in a
/// test so one log carries the whole sequence.
type ServedBy = Arc<Mutex<Vec<&'static str>>>;

/// Starts a backend that appends its own name to `served` for every request
/// and answers `200` with its name as the body.
///
/// It accepts for as long as the test runs rather than a fixed number of
/// connections, because the number of connections the proxy's pool opens for a
/// given number of requests is not something a test should have to predict.
async fn backend(name: &'static str, served: ServedBy) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let served = Arc::clone(&served);

            // One task per connection: the proxy keeps connections alive and
            // may send a second request on one it already holds.
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buffer = [0u8; 1024];

                loop {
                    let Ok(read) = socket.read(&mut buffer).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buffer[..read]);

                    // These tests send bodyless GETs, so the head is the whole
                    // request and its end is the end of the request.
                    if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                        served.lock().expect("the log is not poisoned").push(name);

                        let response = format!(
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{name}",
                            name.len()
                        );
                        if socket.write_all(response.as_bytes()).await.is_err() {
                            return;
                        }
                        raw.clear();
                    }
                }
            });
        }
    });

    address
}

/// One upstream whose targets are `addresses`, behind a route at `/`.
fn config_with(addresses: &[SocketAddr]) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        tls: None,
        upstreams: vec![ValidatedUpstream {
            id: "pool".to_owned(),
            targets: addresses
                .iter()
                .map(|address| ValidatedTarget {
                    url: url::Url::parse(&format!("http://{address}")).expect("a target URL"),
                    ca: None,
                })
                .collect(),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "pool-api".to_owned(),
            path: "/".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET],
            upstream: "pool".to_owned(),
        }],
    }
}

/// Starts the proxy in front of `addresses` and returns its base URL.
async fn start_proxy(addresses: &[SocketAddr]) -> String {
    let state = AppState::new(config_with(addresses), client());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    tokio::spawn(serve(listener, state));

    format!("http://{address}")
}

/// How many of `served` each name took.
fn counts(served: &[&'static str], names: &[&'static str]) -> Vec<usize> {
    names
        .iter()
        .map(|name| served.iter().filter(|entry| *entry == name).count())
        .collect()
}

#[tokio::test]
async fn sequential_requests_alternate_between_two_targets() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let first = backend("first", Arc::clone(&served)).await;
    let second = backend("second", Arc::clone(&served)).await;
    let proxy = start_proxy(&[first, second]).await;

    let client = client();
    for _ in 0..6 {
        let response = client.get(&proxy).send().await.expect("the proxy answers");
        assert_eq!(response.status(), 200);
        // Read the body so the request is complete before the next one, which
        // is what makes the order below deterministic.
        response.text().await.expect("a body");
    }

    let log = served.lock().expect("the log is not poisoned").clone();
    assert_eq!(
        log,
        vec!["first", "second", "first", "second", "first", "second"],
        "sequential requests should alternate strictly"
    );
}

#[tokio::test]
async fn three_targets_each_take_a_third() {
    // Two targets cannot tell rotation apart from "alternate", which a
    // one-bit toggle would also satisfy. Three can.
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let a = backend("a", Arc::clone(&served)).await;
    let b = backend("b", Arc::clone(&served)).await;
    let c = backend("c", Arc::clone(&served)).await;
    let proxy = start_proxy(&[a, b, c]).await;

    let client = client();
    for _ in 0..6 {
        let response = client.get(&proxy).send().await.expect("the proxy answers");
        response.text().await.expect("a body");
    }

    let log = served.lock().expect("the log is not poisoned").clone();
    assert_eq!(log, vec!["a", "b", "c", "a", "b", "c"]);
}

#[tokio::test]
async fn concurrent_requests_are_spread_evenly() {
    // Concurrency makes the order indeterminate -- the cursor is incremented
    // with `Relaxed` ordering and tasks may reach the backend out of turn --
    // but the counts are exact, because `fetch_add` hands out every position
    // once. This is the property round robin actually promises under load.
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let first = backend("first", Arc::clone(&served)).await;
    let second = backend("second", Arc::clone(&served)).await;
    let proxy = start_proxy(&[first, second]).await;

    let client = client();
    let requests = (0..10).map(|_| {
        let client = client.clone();
        let proxy = proxy.clone();
        tokio::spawn(async move {
            let response = client.get(&proxy).send().await.expect("the proxy answers");
            response.text().await.expect("a body")
        })
    });

    for request in requests.collect::<Vec<_>>() {
        request.await.expect("the request task finishes");
    }

    let log = served.lock().expect("the log is not poisoned").clone();
    assert_eq!(log.len(), 10);
    assert_eq!(
        counts(&log, &["first", "second"]),
        vec![5, 5],
        "ten requests over two targets should be five each, whatever the order"
    );
}

#[tokio::test]
async fn one_target_still_serves_every_request() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let only = backend("only", Arc::clone(&served)).await;
    let proxy = start_proxy(&[only]).await;

    let client = client();
    for _ in 0..3 {
        let response = client.get(&proxy).send().await.expect("the proxy answers");
        assert_eq!(response.status(), 200);
        response.text().await.expect("a body");
    }

    let log = served.lock().expect("the log is not poisoned").clone();
    assert_eq!(log, vec!["only", "only", "only"]);
}
