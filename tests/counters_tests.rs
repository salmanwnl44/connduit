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
