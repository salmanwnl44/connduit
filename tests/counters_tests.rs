//! Counters observed through the running gateway.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedUpstream,
};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(upstream).expect("the test URL parses"),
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
    reqwest::Client::builder()
        .build()
        .expect("the test client builds")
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

    assert_eq!(
        client()
            .get(format!("http://{address}/api/users"))
            .send()
            .await
            .expect("the gateway answers")
            .status(),
        200
    );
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

    let first = tokio::spawn(reqwest::get(format!("http://{address}/api/users")));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the upstream never started"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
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
