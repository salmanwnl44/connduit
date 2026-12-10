//! Capacity rejection: global and per-upstream in-flight budgets.

mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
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

async fn start(config: ValidatedConfig) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(serve(listener, AppState::new(config, client())));
    address
}

/// Waits until the mock upstream has accepted the in-flight request.
async fn wait_for_connection(upstream: &MockUpstream) {
    let deadline = Instant::now() + Duration::from_secs(5);

    while upstream.connections() == 0 {
        assert!(
            Instant::now() < deadline,
            "the upstream never accepted a connection"
        );
        // The accept happens on another thread; poll rather than guess a delay.
        tokio::task::yield_now().await;
    }
}

fn get(address: SocketAddr) -> reqwest::RequestBuilder {
    client().get(format!("http://{address}/api/users"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_global_budget_is_503_with_retry_after() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(300))
        .connections(2)
        .start();
    let address = start(config(&upstream.url(), 1, None, Duration::ZERO)).await;

    let first = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );
    wait_for_connection(&upstream).await;

    let refused = get(address).send().await.expect("the gateway answers");

    assert_eq!(refused.status(), 503);
    assert_eq!(
        refused
            .headers()
            .get("retry-after")
            .expect("a capacity refusal is retryable"),
        "1"
    );
    let body = refused.text().await.expect("the error body");
    assert!(body.contains("capacity_exceeded"), "got: {body}");

    assert_eq!(
        first
            .await
            .expect("the task completes")
            .expect("the request answers")
            .status(),
        200,
        "the admitted request must finish"
    );

    // The permit is released when the first response body ends.
    assert_eq!(
        get(address)
            .send()
            .await
            .expect("the gateway answers")
            .status(),
        200
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upstream_queue_wait_gives_up_with_503() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(400))
        .connections(2)
        .start();
    let address = start(config(
        &upstream.url(),
        10,
        Some(1),
        Duration::from_millis(100),
    ))
    .await;

    let first = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );
    wait_for_connection(&upstream).await;

    let started = Instant::now();
    let refused = get(address).send().await.expect("the gateway answers");
    let elapsed = started.elapsed();

    assert_eq!(refused.status(), 503);
    assert_eq!(
        refused
            .headers()
            .get("retry-after")
            .expect("a capacity refusal is retryable"),
        "1"
    );
    assert!(
        elapsed >= Duration::from_millis(90),
        "the queue wait must elapse before refusal, measured {elapsed:?}"
    );

    assert_eq!(
        first
            .await
            .expect("the task completes")
            .expect("the request answers")
            .status(),
        200
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zero_queue_wait_fails_fast() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(300))
        .connections(2)
        .start();
    let address = start(config(&upstream.url(), 10, Some(1), Duration::ZERO)).await;

    let first = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );
    wait_for_connection(&upstream).await;

    let started = Instant::now();
    let refused = get(address).send().await.expect("the gateway answers");

    assert_eq!(refused.status(), 503);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "a zero queue wait must not block"
    );

    let _ = first.await;
}
