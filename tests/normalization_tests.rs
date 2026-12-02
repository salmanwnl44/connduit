//! End-to-end path normalization: one value feeds matching and forwarding.
//!
//! These tests speak raw HTTP on purpose. A normal client resolves dot segments
//! before sending, which would hide the behaviour under test.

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

fn config(upstream: &str, route_path: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(upstream).expect("the test URL parses"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: route_path.to_owned(),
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

/// Sends `request` verbatim and returns everything the gateway wrote back.
async fn exchange(address: SocketAddr, request: String) -> String {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");

        socket
            .write_all(request.as_bytes())
            .expect("write the request");
        socket.flush().expect("flush");

        // `Connection: close` makes the gateway end the response, so the read
        // terminates without a timer.
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response
    })
    .await
    .expect("the blocking client completes")
}

fn get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_normalized_path_matches_and_forwards() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    // The raw path does not start with `/api/users`, so matching it unchanged
    // would be a 404. A 200 plus a normalized upstream target proves one value
    // was used for both.
    let response = exchange(address, get("/api/./users")).await;

    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the raw path would not match, got: {response}"
    );

    let forwarded = upstream.requests();
    let request = forwarded.first().expect("the upstream received a request");
    assert!(
        request.starts_with("GET /api/users HTTP/1.1"),
        "the upstream must see the normalized path, got: {request}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parent_segment_is_resolved() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    let response = exchange(address, get("/api/users/../users/7")).await;

    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
    let forwarded = upstream.requests();
    assert!(
        forwarded[0].starts_with("GET /api/users/7 HTTP/1.1"),
        "got: {}",
        forwarded[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dot_segments_above_the_root_are_clamped() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    let response = exchange(address, get("/../api/users")).await;

    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
    let forwarded = upstream.requests();
    assert!(
        forwarded[0].starts_with("GET /api/users HTTP/1.1"),
        "got: {}",
        forwarded[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_slashes_are_preserved() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api")).await;

    let response = exchange(address, get("/api//users")).await;

    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
    let forwarded = upstream.requests();
    assert!(
        forwarded[0].starts_with("GET /api//users HTTP/1.1"),
        "empty segments must not be merged, got: {}",
        forwarded[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_query_is_preserved_verbatim() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    let response = exchange(address, get("/api/./users/7?x=%2F&y=2")).await;

    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
    let forwarded = upstream.requests();
    assert!(
        forwarded[0].starts_with("GET /api/users/7?x=%2F&y=2 HTTP/1.1"),
        "the query must not be normalized, got: {}",
        forwarded[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_refused_form_is_a_400_before_forwarding() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    let refused = [
        "/api/users%2F7",
        "/api/users%5C7",
        "/api/users%007",
        "/api/users%zz",
        "/api/users%2",
    ];

    for path in refused {
        let response = exchange(address, get(path)).await;

        assert!(
            response.starts_with("HTTP/1.1 400"),
            "{path} must be refused, got: {response}"
        );
        assert!(
            response.contains("bad_request"),
            "{path} must use the documented error code, got: {response}"
        );
    }

    assert!(
        upstream.requests().is_empty(),
        "a refused path must never reach the upstream"
    );
}
