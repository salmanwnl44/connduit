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

/// The permits live until the response *body* finishes, not until its head
/// arrives.
///
/// `max_in_flight` is a bound on concurrent work, and for a streaming response
/// almost all of the work follows the head. Replacing `GuardedStream` with a
/// `drop(guard)` at the head passed all 550 tests, because every other test in
/// this file stalls its upstream and so holds its permit *before* a head
/// arrives: none of them has a permit that has to survive into a body. With
/// the permit released early a gateway serving slow streaming responses
/// accounts for none of them, and the budget stops bounding the thing it
/// exists to bound.
///
/// The second request is issued while the first response's upstream is still
/// sending chunks, which is what keeps the first permit alive: the gateway's
/// own write to this client completes immediately into the socket buffer, so
/// the upstream's pace is the only thing holding the body open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streaming_response_holds_its_permit_until_the_body_ends() {
    let upstream = MockUpstream::builder()
        .chunked(&["one", "two", "three", "four"])
        // Three gaps, so the body is open for most of a second: long enough
        // for the second request's whole round trip, short enough to keep the
        // suite quick. The mock sleeps on its own thread, which is its
        // documented fault mode rather than a sleep in the test.
        .delay_between_chunks(Duration::from_millis(300))
        .connections(2)
        .start();
    let address = start(config(&upstream.url(), 1, None, Duration::ZERO)).await;

    // The head has arrived; the body has not been read, and cannot have ended
    // because the upstream has sent one chunk of four.
    let streaming = get(address)
        .send()
        .await
        .expect("the first response head arrives");
    assert_eq!(streaming.status(), 200);

    let refused = get(address)
        .send()
        .await
        .expect("the gateway answers the second request");

    assert_eq!(
        refused.status(),
        503,
        "the only slot is still held by a body that has not finished"
    );

    assert_eq!(
        streaming.text().await.expect("the body completes"),
        "onetwothreefour",
        "the first response is unaffected by the refusal"
    );
}
