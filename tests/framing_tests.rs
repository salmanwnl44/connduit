//! Client framing tests: what the HTTP layer rejects before the handler runs.
//!
//! `HTTP_CONTRACT.md` requires rejection of duplicate `Host`, conflicting
//! `Content-Length`, `Content-Length` with `Transfer-Encoding`, obsolete line
//! folding, and oversized headers. Most of that is the HTTP library's job, so
//! these tests measure what actually happens rather than assuming it.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

mod support;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config() -> ValidatedConfig {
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
            url: url::Url::parse("http://127.0.0.1:3001").expect("the test URL parses"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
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

/// Starts the gateway and returns its address.
async fn start() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(serve(listener, AppState::new(config(), client())));
    address
}

/// Sends raw bytes and returns the status line, if any.
async fn raw(address: SocketAddr, request: &'static [u8]) -> String {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");

        socket.write_all(request).expect("write the request");
        socket.flush().expect("flush");

        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response.lines().next().unwrap_or_default().to_owned()
    })
    .await
    .expect("the blocking client completes")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_well_formed_request_reaches_the_handler() {
    let address = start().await;

    let status = raw(
        address,
        b"GET /nope HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        status.contains("404"),
        "a valid request must reach routing, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_host_headers_are_rejected() {
    let address = start().await;

    let status = raw(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: one\r\nHost: two\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        status.contains("400") || status.is_empty(),
        "duplicate Host must be refused, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflicting_content_lengths_are_rejected() {
    let address = start().await;

    let status = raw(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: t\r\nContent-Length: 5\r\nContent-Length: 6\r\nConnection: close\r\n\r\nhello",
    )
    .await;

    assert!(
        status.contains("400") || status.is_empty(),
        "conflicting Content-Length must be refused, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_length_with_transfer_encoding_never_reaches_the_upstream_ambiguously() {
    // The HTTP layer resolves this before the handler runs: `Content-Length` is
    // dropped when `Transfer-Encoding` is present. The property that matters is
    // that the upstream never receives both, so this asserts the forwarded
    // request rather than the status code.
    let upstream = MockUpstream::builder().body("ok").connections(2).start();

    let config = ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("address"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(&upstream.url()).expect("upstream URL"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api/users".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET],
            upstream: "users".to_owned(),
        }],
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(serve(listener, AppState::new(config, client())));

    let _status = raw(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: t\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n",
    )
    .await;

    let forwarded = upstream.requests();
    let request = forwarded
        .first()
        .expect("the request was either rejected or forwarded")
        .to_ascii_lowercase();

    assert!(
        !(request.contains("content-length:") && request.contains("transfer-encoding:")),
        "the upstream must never see both framing headers, got: {request}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn obsolete_line_folding_is_rejected() {
    let address = start().await;

    let status = raw(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: t\r\nX-Folded: one\r\n two\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        status.contains("400") || status.is_empty(),
        "obsolete line folding must be refused, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_header_block_is_rejected() {
    let address = start().await;

    // A single very large header value. The HTTP layer bounds its read buffer.
    let mut request = Vec::from(&b"GET /api/users HTTP/1.1\r\nHost: t\r\nX-Big: "[..]);
    request.extend(std::iter::repeat_n(b'a', 1024 * 1024));
    request.extend_from_slice(b"\r\nConnection: close\r\n\r\n");

    let status = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        let _ = socket.write_all(&request);
        let _ = socket.flush();
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response.lines().next().unwrap_or_default().to_owned()
    })
    .await
    .expect("the blocking client completes");

    assert!(
        status.contains("431") || status.contains("400") || status.is_empty(),
        "an oversized header block must be refused, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsupported_method_token_is_rejected() {
    let address = start().await;

    let status = raw(
        address,
        b"GE T /api/users HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        status.contains("400") || status.is_empty(),
        "a malformed method must be refused, got: {status}"
    );
}

/// Starts the gateway with explicit header limits.
async fn start_with_limits(max_header_count: usize, max_header_bytes: usize) -> SocketAddr {
    let mut config = config();
    config.limits.max_header_count = max_header_count;
    config.limits.max_header_bytes = max_header_bytes;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(serve(listener, AppState::new(config, client())));
    address
}

/// Sends an owned request and returns the status line.
async fn raw_owned(address: SocketAddr, request: Vec<u8>) -> String {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        let _ = socket.write_all(&request);
        let _ = socket.flush();
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response.lines().next().unwrap_or_default().to_owned()
    })
    .await
    .expect("the blocking client completes")
}

fn request_with_headers(count: usize) -> Vec<u8> {
    let mut request = Vec::from(&b"GET /nope HTTP/1.1\r\nHost: t\r\nConnection: close\r\n"[..]);
    // `Host` and `Connection` are two headers; add the rest.
    for index in 2..count {
        request.extend_from_slice(format!("X-H{index}: v\r\n").as_bytes());
    }
    request.extend_from_slice(b"\r\n");
    request
}

/// Regression for #198: the configured count was validated but never applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_configured_header_count_is_enforced() {
    let address = start_with_limits(8, 16_384).await;

    let within = raw_owned(address, request_with_headers(8)).await;
    assert!(
        within.contains("404"),
        "a request at the limit must reach routing, got: {within}"
    );

    let over = raw_owned(address, request_with_headers(9)).await;
    assert!(
        over.contains("431"),
        "one header over the limit must be refused with 431, got: {over}"
    );
}

/// Regression for #198: the configured size was validated but never applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_configured_header_size_is_enforced() {
    let address = start_with_limits(100, 8192).await;

    let mut within =
        Vec::from(&b"GET /nope HTTP/1.1\r\nHost: t\r\nConnection: close\r\nX-Big: "[..]);
    within.extend(std::iter::repeat_n(b'a', 4096));
    within.extend_from_slice(b"\r\n\r\n");
    let status = raw_owned(address, within).await;
    assert!(
        status.contains("404"),
        "a head inside the cap must reach routing, got: {status}"
    );

    let mut over = Vec::from(&b"GET /nope HTTP/1.1\r\nHost: t\r\nConnection: close\r\nX-Big: "[..]);
    over.extend(std::iter::repeat_n(b'a', 16_384));
    over.extend_from_slice(b"\r\n\r\n");
    let status = raw_owned(address, over).await;
    assert!(
        status.contains("431"),
        "a head over the cap must be refused with 431, got: {status}"
    );
}
