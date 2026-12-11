//! Counters observed through the running gateway.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api/users".to_owned(),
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

fn counted(state: &AppState, code: &str) -> u64 {
    state
        .counters()
        .snapshot()
        .outcomes
        .iter()
        .find(|entry| entry.outcome == code)
        .map(|entry| entry.count)
        .expect("the outcome is part of the fixed set")
}

#[tokio::test]
async fn outcomes_are_counted_through_the_handler() {
    let upstream = MockUpstream::builder().body("ok").start();
    let (address, state) = start(config(&upstream.url())).await;

    // A forwarded request is counted when its body has been relayed, so the
    // body is read and the count awaited rather than assumed.
    let forwarded = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    assert_eq!(forwarded.status(), 200);
    let _ = forwarded.bytes().await.expect("the body arrives");
    wait_for(&state, "forwarded").await;

    assert_eq!(
        client()
            .get(format!("http://{address}/nope"))
            .send()
            .await
            .expect("the gateway answers")
            .status(),
        404
    );
    assert_eq!(
        client()
            .post(format!("http://{address}/api/users"))
            .send()
            .await
            .expect("the gateway answers")
            .status(),
        405
    );

    let snapshot = state.counters().snapshot();

    assert_eq!(snapshot.requests_total, 3);
    assert_eq!(counted(&state, "forwarded"), 1);
    assert_eq!(counted(&state, "route_not_found"), 1);
    assert_eq!(counted(&state, "method_not_allowed"), 1);
    assert_eq!(
        snapshot.outcomes.len(),
        connduit::telemetry::counters::Outcome::ALL.len()
    );
    assert_eq!(snapshot.capacity_rejections_total, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capacity_refusal_is_counted() {
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(Duration::from_millis(300))
        .connections(1)
        .start();

    let mut config = config(&upstream.url());
    config.limits.max_in_flight = 1;
    let (address, state) = start(config).await;

    let first = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the upstream never started"
        );
        tokio::task::yield_now().await;
    }

    let refused = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    assert_eq!(refused.status(), 503);

    let snapshot = state.counters().snapshot();
    assert_eq!(snapshot.capacity_rejections_total, 1);
    assert_eq!(counted(&state, "capacity_exceeded"), 1);

    let _ = first.await;
}

/// Waits for an outcome to be counted, without a fixed sleep.
async fn wait_for(state: &AppState, code: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while counted(state, code) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "`{code}` was never counted; outcomes: {:?}",
            state.counters().snapshot().outcomes
        );
        tokio::task::yield_now().await;
    }
}

/// `Counters::default()` is the set a caller gets without naming `new`. It has
/// to be the same zeroed, fixed-cardinality set, because `/stats` promises one
/// entry per outcome and nothing else: a default that pre-counted anything
/// would show traffic the process never served.
#[test]
fn a_default_counter_set_starts_at_zero_with_every_outcome() {
    let snapshot = connduit::telemetry::counters::Counters::default().snapshot();

    assert_eq!(snapshot.requests_total, 0);
    assert_eq!(snapshot.retries_total, 0);
    assert_eq!(snapshot.capacity_rejections_total, 0);
    assert_eq!(
        snapshot.outcomes.len(),
        connduit::telemetry::counters::Outcome::ALL.len(),
        "the outcome list is the whole cardinality"
    );
    for entry in &snapshot.outcomes {
        assert_eq!(entry.count, 0, "{} must start at zero", entry.outcome);
    }
}

/// Regression for #207: the outcome was recorded when headers arrived, so a
/// response that failed mid-stream was counted as `forwarded`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mid_stream_upstream_failure_is_counted_as_an_upstream_abort() {
    let upstream = MockUpstream::builder().reset_after_first_chunk().start();
    let (address, state) = start(config(&upstream.url())).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the headers arrive");
    assert_eq!(response.status(), 200);
    assert!(
        response.bytes().await.is_err(),
        "the body must be truncated, not completed"
    );

    wait_for(&state, "upstream_abort").await;
    assert_eq!(counted(&state, "forwarded"), 0);
}

/// Regression for #207: a client that left mid-stream was counted as
/// `forwarded`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_leaves_mid_stream_is_counted_as_a_client_abort() {
    let upstream = MockUpstream::builder()
        .chunked(&["one", "two", "three", "four", "five", "six"])
        .delay_between_chunks(Duration::from_millis(100))
        .start();
    let (address, state) = start(config(&upstream.url())).await;

    let mut response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the headers arrive");
    let first = response.chunk().await.expect("the first chunk arrives");
    assert!(first.is_some());
    drop(response);

    wait_for(&state, "client_abort").await;
    assert_eq!(counted(&state, "forwarded"), 0);
}
