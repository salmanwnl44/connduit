//! The request-body cap: declared and streaming overflow both become 413.

mod support;

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

const CAP: u64 = 10;

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits {
            max_request_body: CAP,
            ..Limits::default()
        },
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(upstream).expect("the test URL parses"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
            ca: None,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::POST],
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

async fn exchange(address: SocketAddr, request: Vec<u8>) -> String {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        socket.write_all(&request).expect("write the request");
        socket.flush().expect("flush");

        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response
    })
    .await
    .expect("the blocking client completes")
}

#[tokio::test]
async fn a_declared_body_over_the_cap_is_413_before_forwarding() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .post(format!("http://{address}/api/users"))
        .body("01234567890") // eleven bytes
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 413);
    let body = response.text().await.expect("the error body");
    assert!(body.contains("payload_too_large"), "got: {body}");
    assert!(
        upstream.requests().is_empty(),
        "an oversized body must never reach the upstream"
    );
}

#[tokio::test]
async fn a_declared_body_at_the_cap_is_forwarded() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .post(format!("http://{address}/api/users"))
        .body("0123456789") // exactly ten bytes
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    assert_eq!(upstream.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streaming_body_over_the_cap_is_413() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    // Eleven bytes in two chunk frames, with no declared length.
    let request = b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\n01234\r\n6\r\n567890\r\n0\r\n\r\n".to_vec();
    let response = exchange(address, request).await;

    assert!(
        response.starts_with("HTTP/1.1 413"),
        "a streaming overflow must be 413, got: {response}"
    );
    assert!(response.contains("payload_too_large"), "got: {response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streaming_body_at_the_cap_is_forwarded() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let request = b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\n01234\r\n5\r\n56789\r\n0\r\n\r\n".to_vec();
    let response = exchange(address, request).await;

    assert!(
        response.starts_with("HTTP/1.1 200"),
        "a body at the cap must be forwarded, got: {response}"
    );
}
