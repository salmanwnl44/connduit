//! End-to-end checks for `limits.min_response_rate` (ADR-0023).
//!
//! The floor itself is measured at the stream, where bytes reach the socket,
//! and `src/throughput.rs` tests it there with paused time: a client above the
//! floor, a burst-then-stall client, a client the gateway owes nothing, and one
//! over real TLS. None of that can be driven through a socket here, because the
//! window is fixed at ten seconds and a real-time end-to-end cut would cost
//! twenty seconds of wall clock per test.
//!
//! What these tests do cover is the wiring: a configured floor must not change
//! what an ordinary client sees, neither for a buffered response nor for a
//! streamed one, and the request must still be logged `forwarded`.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::telemetry::counters::Outcome;
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

/// A gateway with the response throughput floor set to `rate` bytes a second.
fn config(upstream: &str, rate: u64) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits {
            min_response_rate: rate,
            ..Limits::default()
        },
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

async fn start(config: ValidatedConfig) -> (SocketAddr, AppState) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let state = AppState::new(config, client());
    tokio::spawn(serve(listener, state.clone()));
    (address, state)
}

fn counted(state: &AppState, outcome: Outcome) -> u64 {
    state
        .counters()
        .snapshot()
        .outcomes
        .iter()
        .find(|entry| entry.outcome == outcome.code())
        .map_or(0, |entry| entry.count)
}

/// A floor is a floor, not a ceiling: a client that reads promptly is
/// unaffected, and its request is still `forwarded`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_client_is_unaffected_by_a_configured_floor() {
    let upstream = MockUpstream::builder().body("ok").start();
    // A megabyte a second: far above anything this transfer achieves in its
    // first window, which is exempt, and the exchange is over long before a
    // second window could begin.
    let (address, state) = start(config(&upstream.url(), 1024 * 1024)).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("the body arrives"), "ok");
    assert_eq!(counted(&state, Outcome::ClientTooSlow), 0);
    assert_eq!(counted(&state, Outcome::Forwarded), 1);
}

/// The meter sits in the write path of every response, so a streamed body has
/// to come through it byte for byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_response_passes_through_the_meter_intact() {
    let chunks = ["chunk"; 32];
    let upstream = MockUpstream::builder().chunked(&chunks).start();
    let (address, state) = start(config(&upstream.url(), 1024)).await;

    let response = client()
        .get(format!("http://{address}/api/stream"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.text().await.expect("the stream ends cleanly"),
        "chunk".repeat(32)
    );
    assert_eq!(counted(&state, Outcome::ClientTooSlow), 0);
}

/// Two requests on one connection: the floor is per response, so the second
/// must be served as the first was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_request_on_the_same_connection_is_served() {
    let upstream = MockUpstream::builder().body("ok").connections(2).start();
    let (address, state) = start(config(&upstream.url(), 1024)).await;
    let client = client();

    for request in 0..2 {
        let response = client
            .get(format!("http://{address}/api/users"))
            .send()
            .await
            .unwrap_or_else(|error| panic!("request {request}: {error}"));

        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.expect("the body arrives"), "ok");
    }

    assert_eq!(counted(&state, Outcome::Forwarded), 2);
    assert_eq!(counted(&state, Outcome::ClientTooSlow), 0);
}
