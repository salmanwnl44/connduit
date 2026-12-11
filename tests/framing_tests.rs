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
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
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
        tls: None,
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse("http://127.0.0.1:3001").expect("the test URL parses"),
                ca: None,
            }],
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
    connduit::forwarding::build_client().expect("the test client builds")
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
async fn an_http11_request_without_host_is_rejected() {
    let address = start().await;

    let status = raw(address, b"GET /nope HTTP/1.1\r\nConnection: close\r\n\r\n").await;

    assert!(
        status.contains("400"),
        "HTTP/1.1 without Host must be refused, got: {status}"
    );
}

/// HTTP/1.0 predates `Host`, so its absence is not an error there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_http10_request_without_host_reaches_the_handler() {
    let address = start().await;

    let status = raw(address, b"GET /nope HTTP/1.0\r\n\r\n").await;

    assert!(
        status.contains("404"),
        "HTTP/1.0 without Host must reach routing, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_or_malformed_host_is_rejected() {
    let address = start().await;

    for request in [
        &b"GET /nope HTTP/1.1\r\nHost:\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: a b/c@d\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: evil.example, other\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: http://x/\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.0\r\nHost: a b\r\n\r\n"[..],
    ] {
        let status = raw(address, request).await;

        assert!(
            status.contains("400"),
            "{:?} must be refused, got: {status}",
            String::from_utf8_lossy(request)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_host_forms_reach_the_handler() {
    let address = start().await;

    for request in [
        &b"GET /nope HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: example.com:8443\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nConnection: close\r\n\r\n"[..],
        &b"GET /nope HTTP/1.1\r\nHost: [::1]:8080\r\nConnection: close\r\n\r\n"[..],
    ] {
        let status = raw(address, request).await;

        assert!(
            status.contains("404"),
            "{:?} must reach routing, got: {status}",
            String::from_utf8_lossy(request)
        );
    }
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
        status.contains("400"),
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
        status.contains("400"),
        "conflicting Content-Length must be refused, got: {status}"
    );
}

/// Sends one request with both framing headers and returns the gateway's raw
/// response plus what the upstream received.
///
/// The request does **not** ask for `Connection: close`: the read only ends
/// because the gateway closes the connection itself.
async fn send_with_both_framing_headers(request: &'static [u8]) -> (String, String) {
    let upstream = MockUpstream::builder().body("ok").start();

    let mut config = config();
    config.upstreams[0].targets[0].url = url::Url::parse(&upstream.url()).expect("upstream URL");
    config.routes[0].methods = vec![Method::POST];

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(serve(listener, AppState::new(config, client())));

    let response = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        socket.write_all(request).expect("write the request");

        let mut response = String::new();
        socket
            .read_to_string(&mut response)
            .expect("the gateway must close the connection, not leave it open");
        response
    })
    .await
    .expect("the blocking client completes");

    let forwarded = upstream
        .requests()
        .first()
        .expect("the request is forwarded")
        .to_ascii_lowercase();

    (response.to_ascii_lowercase(), forwarded)
}

fn assert_resolved_by_transfer_encoding(response: &str, forwarded: &str) {
    assert!(response.starts_with("http/1.1 200"), "got: {response}");
    assert!(
        response.contains("connection: close"),
        "the connection must be closed after the response: {response}"
    );
    assert!(
        forwarded.contains("transfer-encoding: chunked"),
        "the upstream must see chunked framing: {forwarded}"
    );
    assert!(
        !forwarded.contains("content-length:"),
        "the upstream must never see both framing headers: {forwarded}"
    );
    assert!(
        forwarded.ends_with("5\r\nhello\r\n0\r\n\r\n"),
        "the body is the chunked one, not the declared length: {forwarded}"
    );
}

/// ADR-0014: `Transfer-Encoding` wins, `Content-Length` is removed, and the
/// connection is closed. Asserted in both header orders.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn content_length_then_transfer_encoding_is_resolved_and_the_connection_closed() {
    let (response, forwarded) = send_with_both_framing_headers(
        b"POST /api/users HTTP/1.1\r\nHost: t\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    )
    .await;

    assert_resolved_by_transfer_encoding(&response, &forwarded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfer_encoding_then_content_length_is_resolved_and_the_connection_closed() {
    let (response, forwarded) = send_with_both_framing_headers(
        b"POST /api/users HTTP/1.1\r\nHost: t\r\nTransfer-Encoding: chunked\r\nContent-Length: 3\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    )
    .await;

    assert_resolved_by_transfer_encoding(&response, &forwarded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_encoding_that_does_not_end_in_chunked_is_rejected() {
    let address = start().await;

    let status = raw(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: t\r\nTransfer-Encoding: gzip\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(status.contains("400"), "got: {status}");
}

/// #328: the HTTP layer accepts any list that ends in `chunked`. Only
/// `chunked` alone is a supported transfer coding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_encoding_list_with_another_coding_is_rejected() {
    let address = start().await;

    for coding in [
        "Transfer-Encoding: gzip, chunked",
        "Transfer-Encoding: chunked, chunked",
        "Transfer-Encoding: identity, chunked",
        "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
    ] {
        let request = format!(
            "POST /api/users HTTP/1.1\r\nHost: t\r\n{coding}\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        );
        let status = raw_owned(address, request.into_bytes()).await;

        assert!(status.contains("400"), "{coding} got: {status}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunked_alone_is_accepted_in_any_case_and_with_padding() {
    let address = start().await;

    for coding in [
        "Transfer-Encoding: Chunked",
        "Transfer-Encoding:\tchunked ",
        // A leading or interior empty list element is ignored, not refused:
        // RFC 9110 section 5.6.1.2 requires a recipient to parse and ignore
        // them, so each of these is the same request as `chunked` alone
        // (#364). A *trailing* empty element is a separate case; see
        // `a_trailing_empty_element_is_refused_by_the_http_layer`.
        "Transfer-Encoding: , chunked",
        "Transfer-Encoding: ,,chunked",
    ] {
        let request = format!(
            "POST /api/users HTTP/1.1\r\nHost: t\r\n{coding}\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        );
        let status = raw_owned(address, request.into_bytes()).await;

        assert!(!status.contains("400"), "{coding} got: {status}");
    }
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
        status.contains("400"),
        "obsolete line folding must be refused, got: {status}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_header_block_is_rejected() {
    let address = start().await;

    // A head that fills the default cap without ever ending. See
    // `head_filling`: the size is exact so the refusal is a clean close.
    let request = head_filling(connduit::config::Limits::default().max_header_bytes);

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
        status.contains("431"),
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
        status.contains("400"),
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

/// An unfinished request head of exactly `size` bytes.
///
/// The HTTP layer refuses a head once its buffer holds `size` bytes. Sending
/// exactly that many means it has read everything the client sent when it
/// answers `431` and closes. A larger request would leave unread bytes in the
/// socket, the close would become a reset, and the client could lose the
/// response it is trying to read.
fn head_filling(size: usize) -> Vec<u8> {
    let mut request = Vec::from(&b"GET /nope HTTP/1.1\r\nHost: t\r\nX-Big: "[..]);
    let padding = size - request.len();
    request.extend(std::iter::repeat_n(b'a', padding));
    request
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

    let status = raw_owned(address, head_filling(8192)).await;
    assert!(
        status.contains("431"),
        "a head over the cap must be refused with 431, got: {status}"
    );
}

/// Sends a request and returns the lower-cased response head.
async fn response_head(address: SocketAddr, request: &'static [u8]) -> String {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        socket.write_all(request).expect("write the request");

        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response
            .split("\r\n\r\n")
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    })
    .await
    .expect("the blocking client completes")
}

/// Regression for #202: `CONNECT` was answered `400`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_is_answered_405() {
    let address = start().await;

    let head = response_head(
        address,
        b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(head.starts_with("http/1.1 405"), "got: {head}");
    assert!(head.contains("\r\nallow:"), "405 carries Allow: {head}");
}

/// Regression for #202: `TRACE` on a path without a route was answered `404`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trace_is_answered_405_whether_or_not_a_route_matches() {
    let address = start().await;

    for request in [
        &b"TRACE /nope HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"[..],
        &b"TRACE /api/users HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n"[..],
    ] {
        let head = response_head(address, request).await;
        assert!(head.starts_with("http/1.1 405"), "got: {head}");
        assert!(head.contains("\r\nallow:"), "405 carries Allow: {head}");
    }
}

/// #330, item 3: a port outside the valid range was accepted and handed to the
/// backend as `X-Forwarded-Host`.
///
/// The route's upstream has nothing listening, so a forwarded request answers
/// `502`. Asserting `400` therefore proves the request was refused at the head
/// rather than attempted — a weaker assertion could not tell the two apart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_with_an_out_of_range_port_is_refused() {
    let address = start().await;

    let status = raw(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: localhost:99999\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        status.contains("400"),
        "a port above 65535 is not a port, so the request must be refused \
         before it is forwarded, got: {status}"
    );
}
/// One response read from a connection that is left open.
struct Response {
    /// The status line and headers, as received.
    head: String,
    /// True when the peer closed instead of sending anything more.
    closed: bool,
}

/// Sends `request`, reads exactly one response, and reports whether the server
/// then closed the connection.
///
/// `raw` above reads to end of file, which cannot distinguish "the server
/// closed" from "the server is waiting for another request". These tests turn
/// on exactly that distinction, so this reads the head, consumes the declared
/// body, and then looks for end of file.
///
/// The second request, when given, is sent on the same connection and its
/// status line is returned too.
async fn exchange(
    address: SocketAddr,
    first: &'static [u8],
    second: Option<&'static [u8]>,
) -> (Response, Option<String>) {
    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        socket.write_all(first).expect("write the request");
        socket.flush().expect("flush");

        let read_one = |socket: &mut std::net::TcpStream| -> (String, bool) {
            let mut buffer = Vec::new();
            let mut byte = [0_u8; 1];
            // Read to the end of the head one byte at a time, so no part of a
            // following response is consumed by accident.
            loop {
                match socket.read(&mut byte) {
                    Ok(0) | Err(_) => return (String::from_utf8_lossy(&buffer).into_owned(), true),
                    Ok(_) => buffer.push(byte[0]),
                }
                if buffer.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buffer).into_owned();

            // Consume exactly the declared body, so the connection is left at a
            // message boundary and a reuse attempt is meaningful.
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if length > 0 {
                let mut body = vec![0_u8; length];
                if socket.read_exact(&mut body).is_err() {
                    return (head, true);
                }
            }
            (head, false)
        };

        let (head, closed_while_reading) = read_one(&mut socket);

        // Nothing more is expected on a connection the server is keeping: a
        // zero-length read here means it closed after answering.
        let closed = closed_while_reading || {
            socket
                .set_read_timeout(Some(Duration::from_millis(250)))
                .expect("short read timeout");
            let mut probe = [0_u8; 1];
            matches!(socket.read(&mut probe), Ok(0))
        };

        let reused = second.and_then(|request| {
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            socket.write_all(request).ok()?;
            socket.flush().ok()?;
            let (head, _) = read_one(&mut socket);
            head.lines().next().map(str::to_owned)
        });

        (Response { head, closed }, reused)
    })
    .await
    .expect("the blocking client completes")
}

/// RFC 9112 section 6.3, item 4: "If a Transfer-Encoding header field is
/// present in a request and the chunked transfer coding is not the final
/// encoding, the message body length cannot be determined reliably; the server
/// MUST respond with the 400 (Bad Request) status code and then close the
/// connection."
///
/// The status was already pinned. The close was not, and ADR-0020 reasons about
/// which layer answers without evidence, so this records what actually happens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_not_ending_in_chunked_is_refused_and_the_connection_closes() {
    let address = start().await;

    let (response, _) = exchange(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked, gzip\r\n\r\n0\r\n\r\n",
        None,
    )
    .await;

    let status = response.head.lines().next().unwrap_or_default();
    assert!(
        status.contains("400"),
        "a list not ending in chunked must be refused with 400, got: {status}"
    );
    assert!(
        response.closed,
        "RFC 9112 section 6.3 requires the connection to close after this \
         refusal; it stayed open. Head was: {head}",
        head = response.head
    );
}

/// The counterpart, and the claim ADR-0020 actually rests on: a refusal whose
/// list *does* end in `chunked` leaves the framing unambiguous, so the
/// connection should still be usable. If this fails, ADR-0020's reasoning is
/// wrong and the ADR needs amending, not this test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_survives_a_transfer_coding_refusal() {
    let address = start().await;

    let (response, reused) = exchange(
        address,
        b"POST /api/users HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        Some(b"GET /nope HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n"),
    )
    .await;

    let status = response.head.lines().next().unwrap_or_default();
    assert!(
        status.contains("400"),
        "an unsupported coding must be refused with 400, got: {status}"
    );

    match reused {
        Some(second) => assert!(
            second.contains("404"),
            "the connection must stay usable after this refusal, and the second \
             request must be routed normally, got: {second}"
        ),
        None => panic!(
            "the connection did not survive the refusal, so ADR-0020's \
             reasoning needs amending. Head was: {head}",
            head = response.head
        ),
    }
}

/// A list with no non-empty element is still invalid.
///
/// RFC 9110 section 5.6.1.2 requires empty list elements to be ignored, and
/// #364 made the gateway do that. The same section's examples keep `","` and
/// `",   ,"` invalid, because at least one non-empty element is required. So
/// ignoring empty elements must not slide into accepting a list that names no
/// coding at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_encoding_of_only_empty_elements_is_rejected() {
    let address = start().await;

    for coding in [
        "Transfer-Encoding: ,",
        "Transfer-Encoding: , ,",
        "Transfer-Encoding:  ",
    ] {
        let request = format!(
            "POST /api/users HTTP/1.1\r\nHost: t\r\n{coding}\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        );
        let status = raw_owned(address, request.into_bytes()).await;

        assert!(
            status.contains("400"),
            "a list naming no coding must be refused; {coding} got: {status}"
        );
    }
}

/// A trailing empty element is refused, and the gateway cannot change that.
///
/// RFC 9110 section 5.6.1.2's MUST covers this case too: `chunked,` should be
/// read as `chunked`. It is not, because the HTTP layer requires the coding
/// list to *end* in `chunked` and a trailing empty element means it does not,
/// so the request is refused before `transfer_encoding_is_acceptable` ever
/// runs. #364 closed the leading and interior cases, which are the gateway's
/// to decide; this one sits in the dependency.
///
/// The test pins the behaviour rather than endorsing it, so that if the HTTP
/// layer's parsing changes the divergence is noticed here instead of in
/// production. The discriminator is the status: accepted framing reaches
/// routing and comes back `405`, because the route allows only `GET`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trailing_empty_element_is_refused_by_the_http_layer() {
    let address = start().await;

    for coding in [
        "Transfer-Encoding: chunked,",
        "Transfer-Encoding: chunked, ",
        "Transfer-Encoding: , chunked ,",
    ] {
        let request = format!(
            "POST /api/users HTTP/1.1\r\nHost: t\r\n{coding}\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        );
        let status = raw_owned(address, request.into_bytes()).await;

        assert!(
            status.contains("400"),
            "a trailing empty element is refused by the HTTP layer; {coding} got: {status}"
        );
    }
}
