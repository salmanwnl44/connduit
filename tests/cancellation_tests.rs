//! Cancellation must return every permit.
//!
//! A client that gives up while queued, or disconnects mid-body, drops the
//! handler future and the response body. These tests observe the permit counts
//! afterwards, so "released on every path" is measured rather than assumed.

mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(
    upstream: &str,
    global: usize,
    per_upstream: Option<usize>,
    queue_wait: Duration,
) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits {
            max_in_flight: global,
            ..Limits::default()
        },
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: per_upstream,
            queue_wait,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET],
            upstream: "users".to_owned(),
        }],
    }
}

fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

/// Starts the gateway and returns the address plus a handle for observations.
async fn start(config: ValidatedConfig) -> (SocketAddr, AppState) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let state = AppState::new(config, client());
    let observer = state.clone();
    tokio::spawn(async move {
        let _ = connduit::serve(listener, state).await;
    });
    (address, observer)
}

async fn wait_for_connection(upstream: &MockUpstream) {
    let deadline = Instant::now() + Duration::from_secs(5);

    while upstream.connections() == 0 {
        assert!(Instant::now() < deadline, "the upstream never accepted");
        tokio::task::yield_now().await;
    }
}

/// Polls until `condition` holds or the deadline expires.
async fn wait_until<F: Fn() -> bool>(condition: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);

    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_while_queued_returns_both_permits() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(300))
        .connections(2)
        .start();
    let (address, state) =
        start(config(&upstream.url(), 10, Some(1), Duration::from_secs(2))).await;

    let first = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );
    wait_for_connection(&upstream).await;

    // The second request waits on the upstream permit, then gives up.
    let cancelled = client()
        .get(format!("http://{address}/api/users"))
        .timeout(Duration::from_millis(50))
        .send()
        .await;

    assert!(cancelled.is_err(), "the client must give up while queued");

    assert_eq!(
        first
            .await
            .expect("the task completes")
            .expect("the request answers")
            .status(),
        200
    );

    wait_until(
        || state.capacity().global_available() == 10,
        "the global permits to return",
    )
    .await;
    wait_until(
        || state.capacity().upstream_available("users") == Some(1),
        "the upstream permit to return",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnecting_mid_body_returns_the_permit() {
    let upstream = MockUpstream::builder()
        .chunked(&["alpha", "beta", "gamma"])
        .delay_between_chunks(Duration::from_millis(100))
        .connections(1)
        .start();
    let (address, state) = start(config(&upstream.url(), 1, None, Duration::ZERO)).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("headers arrive");

    // Drop the response without reading the body: the client disconnects and
    // the guarded stream must drop its permit.
    drop(response);

    wait_until(
        || state.capacity().global_available() == 1,
        "the permit to return after a client disconnect",
    )
    .await;
}
