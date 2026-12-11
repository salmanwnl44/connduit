//! End-to-end regressions for #197: an idle deadline must only run while a read
//! or write is actually stalled.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str, read_idle: Duration, write_idle: Duration) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts {
            read_idle,
            write_idle,
            ..Timeouts::default()
        },
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the upstream URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET, Method::POST],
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_upstream_is_not_cut_by_write_idle() {
    // The upstream answers after four times the write-idle bound. Nothing is
    // stalled on the client side, so the response must arrive.
    let upstream = MockUpstream::builder()
        .body("late")
        .delay_headers(Duration::from_millis(400))
        .start();
    let address = start(config(
        &upstream.url(),
        Duration::from_secs(30),
        Duration::from_millis(100),
    ))
    .await;

    let response = client()
        .get(format!("http://{address}/api/slow"))
        .send()
        .await
        .expect("the gateway answers instead of dropping the connection");

    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("the body arrives"), "late");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flowing_response_outlives_read_idle() {
    // Fifteen chunks 100 ms apart: the stream lasts longer than the one-second
    // read-idle bound, and the client sends nothing after its request head.
    // The bound is ten times the gap, so a slow runner that stretches a gap
    // does not turn it into a genuine idle period.
    let chunks = ["x"; 15];
    let upstream = MockUpstream::builder()
        .chunked(&chunks)
        .delay_between_chunks(Duration::from_millis(100))
        .start();
    let address = start(config(
        &upstream.url(),
        Duration::from_secs(1),
        Duration::from_secs(30),
    ))
    .await;

    let response = client()
        .get(format!("http://{address}/api/stream"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.text().await.expect("the stream ends cleanly"),
        "x".repeat(15)
    );
}

/// Regression for #206: nothing bounded an upstream that stalled after its
/// response headers, so its permits stayed held until the client gave up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upstream_that_stalls_mid_body_is_cut_and_its_permits_released() {
    // The gap between chunks is ten times the read-idle bound.
    let upstream = MockUpstream::builder()
        .chunked(&["first", "second"])
        .delay_between_chunks(Duration::from_secs(2))
        .start();
    let config = config(
        &upstream.url(),
        Duration::from_millis(200),
        Duration::from_secs(30),
    );
    let in_flight = config.limits.max_in_flight;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let state = AppState::new(config, client());
    tokio::spawn(serve(listener, state.clone()));

    let response = client()
        .get(format!("http://{address}/api/stream"))
        .send()
        .await
        .expect("the headers arrive");
    assert_eq!(response.status(), 200);
    assert!(
        response.bytes().await.is_err(),
        "the stream must be truncated, not left hanging or completed"
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while state.capacity().global_available() != in_flight {
        assert!(
            std::time::Instant::now() < deadline,
            "the in-flight permit was never released"
        );
        tokio::task::yield_now().await;
    }

    let aborted = state
        .counters()
        .snapshot()
        .outcomes
        .iter()
        .find(|entry| entry.outcome == "upstream_abort")
        .map_or(0, |entry| entry.count);
    assert_eq!(aborted, 1, "the stall is the upstream's, not the client's");
}

/// An upstream that neither reads the request body nor answers is bounded by
/// the response-header deadline, whatever the upload is doing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upstream_that_stops_reading_an_upload_is_bounded_by_the_header_deadline() {
    let upstream = MockUpstream::builder().stall().start();
    let config = config(
        &upstream.url(),
        Duration::from_secs(30),
        Duration::from_secs(30),
    );

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let state = AppState::with_header_timeout(config, client(), Duration::from_millis(300));
    tokio::spawn(serve(listener, state));

    let response = client()
        .post(format!("http://{address}/api/upload"))
        .body(vec![b'x'; 4 * 1024 * 1024])
        .send()
        .await
        .expect("the gateway answers instead of hanging");

    assert_eq!(response.status(), 504);
}

/// Polls until the upstream has accepted a connection.
async fn wait_for_connection(upstream: &MockUpstream) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the first request never reached the upstream"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Regression for #308: `read_idle` ran while the gateway had not started
/// reading a request body, so a request with a body that waited for a capacity
/// slot, or for an upstream connection, longer than `read_idle` was reset
/// without an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_with_a_body_waiting_for_capacity_outlives_read_idle() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(1500))
        .connections(2)
        .start();
    let mut config = config(
        &upstream.url(),
        Duration::from_millis(100),
        Duration::from_secs(30),
    );
    config.upstreams[0].max_in_flight = Some(1);
    config.upstreams[0].queue_wait = Duration::from_millis(600);
    let address = start(config).await;

    // The first request holds the only slot.
    let first = tokio::spawn(client().get(format!("http://{address}/api/slow")).send());
    wait_for_connection(&upstream).await;

    // The second has a body, fully sent, and waits six times `read_idle` for
    // a slot. The client is not idle: the gateway has not asked for the body.
    let started = std::time::Instant::now();
    let refused = client()
        .post(format!("http://{address}/api/upload"))
        .body("a body the gateway has not read yet")
        .send()
        .await
        .expect("the gateway must answer, not reset the connection");

    assert_eq!(refused.status(), 503);
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "the queue wait must elapse, measured {:?}",
        started.elapsed()
    );

    assert_eq!(
        first
            .await
            .expect("the task completes")
            .expect("the first request answers")
            .status(),
        200
    );
}
