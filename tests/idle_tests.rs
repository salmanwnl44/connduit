//! End-to-end regressions for #197: an idle deadline must only run while a read
//! or write is actually stalled.

mod support;

use std::net::SocketAddr;
use std::time::Duration;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str, read_idle: Duration, write_idle: Duration) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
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
            url: url::Url::parse(upstream).expect("the upstream URL parses"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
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
    reqwest::Client::builder()
        .build()
        .expect("the test client builds")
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
