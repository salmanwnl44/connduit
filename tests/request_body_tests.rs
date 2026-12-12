//! Request-body streaming: the upstream receives every byte, chunked.
//!
//! The gateway re-frames the inbound body as a stream, so the upstream sees
//! `Transfer-Encoding: chunked` even when the client sent a declared length.
//! These tests decode what actually arrived instead of trusting a status code.

mod support;

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        tls: None,
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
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

/// Sends bytes verbatim so the framing is under the test's control.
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

/// Decodes a chunked body from the upstream's recorded request.
fn decode_chunked(raw: &str) -> String {
    let body_start = raw
        .find("\r\n\r\n")
        .expect("the recorded request has a head")
        + 4;
    let mut rest = &raw.as_bytes()[body_start..];
    let mut decoded = Vec::new();

    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .expect("each chunk has a size line");
        let size_text = std::str::from_utf8(&rest[..line_end]).expect("the size is ASCII");
        let size = usize::from_str_radix(size_text.split(';').next().expect("a size"), 16)
            .expect("the size is hexadecimal");

        rest = &rest[line_end + 2..];

        if size == 0 {
            return String::from_utf8(decoded).expect("the body is UTF-8");
        }

        decoded.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

fn upstream_request(upstream: &MockUpstream) -> String {
    upstream
        .requests()
        .first()
        .cloned()
        .expect("the upstream received a request")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_chunked_body_arrives_intact_and_still_chunked() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let request = b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nalpha\r\n6\r\n-beta-\r\n5\r\ngamma\r\n0\r\n\r\n".to_vec();
    let response = exchange(address, request).await;

    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");

    let forwarded = upstream_request(&upstream);
    let head = forwarded.to_ascii_lowercase();

    assert!(
        head.contains("transfer-encoding: chunked"),
        "the upstream must see chunked framing: {head}"
    );
    assert!(
        !head.contains("content-length:"),
        "a copied length would describe the wrong bytes: {head}"
    );
    assert_eq!(decode_chunked(&forwarded), "alpha-beta-gamma");
}

/// A fixed-length upload keeps its declared length (ADR-0015). Before #203 it
/// was re-framed as chunked, which some origin servers do not accept.
#[tokio::test]
async fn a_declared_length_body_is_forwarded_with_its_length() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    // Large enough that an accidental truncation or doubling is visible.
    let payload = "connduit-".repeat(16_384);

    let response = client()
        .post(format!("http://{address}/api/users"))
        .body(payload.clone())
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);

    let forwarded = upstream_request(&upstream);
    let (head, body) = forwarded
        .split_once("\r\n\r\n")
        .expect("the recorded request has a head");
    let head = head.to_ascii_lowercase();

    assert!(
        head.contains(&format!("content-length: {}", payload.len())),
        "the declared length must be forwarded: {head}"
    );
    assert!(!head.contains("transfer-encoding:"), "got: {head}");
    assert_eq!(body, payload);
}

/// Starts a gateway in front of a fresh upstream answering `hello`, sends one
/// request, and returns the lower-cased response head and the body.
async fn head_and_body(request: &'static [u8]) -> (String, String) {
    let upstream = MockUpstream::builder().body("hello").start();
    let mut config = config(&upstream.url());
    config.routes[0].methods = vec![Method::GET, Method::HEAD];
    let address = start(config).await;

    let response = exchange(address, request.to_vec()).await;
    let (head, body) = response
        .split_once("\r\n\r\n")
        .expect("the response has a head");
    (head.to_ascii_lowercase(), body.to_owned())
}

/// Regression for #203: the upstream's `Content-Length` was stripped, so every
/// response was chunked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_response_keeps_its_declared_length() {
    let (head, body) =
        head_and_body(b"GET /api/users HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n").await;

    assert!(head.starts_with("http/1.1 200"), "got: {head}");
    assert!(head.contains("content-length: 5"), "got: {head}");
    assert!(!head.contains("transfer-encoding:"), "got: {head}");
    assert_eq!(body, "hello");
}

/// Regression for #203: a `HEAD` response reported no length at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_head_response_keeps_its_declared_length() {
    let (head, body) =
        head_and_body(b"HEAD /api/users HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n").await;

    assert!(head.starts_with("http/1.1 200"), "got: {head}");
    assert!(head.contains("content-length: 5"), "got: {head}");
    assert_eq!(body, "", "a HEAD response has no body");
}

/// Regression for #204: a body on a `GET` was dropped without an error and the
/// request still answered `200`. It is forwarded with its declared length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_get_request_body_is_forwarded_not_dropped() {
    let upstream = MockUpstream::builder().body("ok").start();
    let mut config = config(&upstream.url());
    config.routes[0].methods = vec![Method::GET];
    let address = start(config).await;

    let response = exchange(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: test\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
            .to_vec(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");

    let forwarded = upstream_request(&upstream);
    let (head, body) = forwarded
        .split_once("\r\n\r\n")
        .expect("the recorded request has a head");
    let head = head.to_ascii_lowercase();

    assert!(head.starts_with("get /api/users"), "got: {head}");
    assert!(head.contains("content-length: 5"), "got: {head}");
    assert_eq!(body, "hello");
}

/// Sends the head and the first bytes of an upload, then closes the socket.
async fn abandon_upload(address: SocketAddr, request: &'static [u8]) {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .write_all(request)
            .expect("write the partial request");
        socket.flush().expect("flush");
        // Dropping the socket closes it with the body incomplete.
    })
    .await
    .expect("the blocking client completes");
}

/// Waits for the upstream to record a request, without a fixed sleep.
async fn recorded(upstream: &MockUpstream) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(request) = upstream.requests().first() {
            return request.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the upstream never saw the request"
        );
        tokio::task::yield_now().await;
    }
}

/// A chunked upload the client abandons must reach the upstream as an aborted
/// request: without the terminating chunk, so it cannot be mistaken for a
/// complete body.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_chunked_upload_is_not_completed_upstream() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    abandon_upload(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
    )
    .await;

    let forwarded = recorded(&upstream).await;
    assert!(
        !forwarded.ends_with("0\r\n\r\n"),
        "the upstream must not see a terminating chunk: {forwarded:?}"
    );
}

/// The same for a declared length: the upstream is told the full length and
/// receives fewer bytes, so it can tell the body is short.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_fixed_length_upload_is_not_completed_upstream() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    abandon_upload(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: test\r\nContent-Length: 100\r\n\r\nhello",
    )
    .await;

    let forwarded = recorded(&upstream).await;
    let (head, body) = forwarded
        .split_once("\r\n\r\n")
        .expect("the recorded request has a head");
    assert!(
        head.to_ascii_lowercase().contains("content-length: 100"),
        "the declared length is forwarded: {head}"
    );
    assert!(body.len() < 100, "the body is short: {} bytes", body.len());
}
