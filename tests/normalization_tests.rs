//! End-to-end path normalization: one value feeds matching and forwarding.
//!
//! These tests speak raw HTTP on purpose. A normal client resolves dot segments
//! before sending, which would hide the behaviour under test.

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

fn config(upstream: &str, route_path: &str) -> ValidatedConfig {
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
            path: route_path.to_owned(),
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

/// An encoded dot is a dot. A request whose encoded dot segments climb out of
/// the route's prefix must be routed on where it actually points, so here it
/// matches no route and never reaches the upstream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encoded_dot_segments_cannot_leave_the_matched_route() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    for path in [
        "/api/users/%2e%2e/%2e%2e/admin",
        "/api/users/%2E%2E/%2E%2E/admin",
        "/api/users/.%2e/.%2E/admin",
        "/api/users/%2e%2e/secrets",
    ] {
        let response = exchange(address, get(path)).await;
        assert!(
            response.starts_with("HTTP/1.1 404"),
            "{path} points outside the route and must not match it, got: {response}"
        );
    }

    assert!(
        upstream.requests().is_empty(),
        "nothing outside the route may reach the upstream: {:?}",
        upstream.requests()
    );
}

/// The path the upstream receives is the path the route was chosen on, for
/// every spelling of a dot segment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_upstream_receives_exactly_the_path_that_was_routed() {
    for (raw, forwarded) in [
        ("/api/users/7/%2e%2e/8", "/api/users/8"),
        ("/api/users/%2e/7", "/api/users/7"),
        ("/api/x/%2E%2E/users/7", "/api/users/7"),
        ("/api/users/v1%2E2", "/api/users/v1.2"),
    ] {
        let upstream = MockUpstream::builder().body("ok").start();
        let address = start(config(&upstream.url(), "/api/users")).await;

        let response = exchange(address, get(raw)).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{raw}: {response}");

        let requests = upstream.requests();
        assert!(
            requests[0].starts_with(&format!("GET {forwarded} HTTP/1.1")),
            "{raw} must be forwarded as {forwarded}, got: {}",
            requests[0]
        );
    }
}

/// Characters a URI may not carry unencoded are refused: the client library
/// would re-encode them, and the forwarded path would no longer be the routed
/// one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_the_client_library_would_rewrite_is_refused() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users")).await;

    for path in ["/api/users/{id}", "/api/users/a^b", "/api/users/a`b"] {
        let response = exchange(address, get(path)).await;
        assert!(
            response.starts_with("HTTP/1.1 400"),
            "{path} must be refused, got: {response}"
        );
    }

    assert!(upstream.requests().is_empty());
}

/// `NormalizedPath` is public, and these two implementations are the part of
/// it nothing inside the crate calls: every caller uses `as_str`. Mutation
/// testing reached them and no test minded, so they are covered here rather
/// than left to a downstream user to discover.
#[test]
fn the_public_conversions_agree_with_as_str() {
    for raw in ["/", "/api/users", "/a//b", "/a/./b", "/x/../y"] {
        let path = connduit::routing::NormalizedPath::parse(raw).expect("a valid path");
        let expected = path.as_str();

        assert_eq!(path.to_string(), expected, "Display for {raw}");
        assert_eq!(
            AsRef::<str>::as_ref(&path),
            expected,
            "AsRef<str> for {raw}"
        );
        assert!(!expected.is_empty(), "a normalized path is never empty");
    }
}

/// The byte scan steps over a percent-encoded sequence by three. Mutation
/// testing showed nothing noticed when that step was wrong in a way that
/// jumps further: the bytes it skipped were never scanned. A forbidden byte
/// sitting just past an encoded sequence is the case that tells.
#[test]
fn a_forbidden_byte_after_an_encoded_sequence_is_still_refused() {
    use connduit::routing::NormalizedPath;

    // `%41` is `A`, so these differ from a plain path only in the step the
    // scan takes over it.
    for raw in ["/a%41BS", "/ab%41xBS", "/a%41%41BS"] {
        let raw = raw.replace("BS", "\\");
        assert!(
            NormalizedPath::parse(&raw).is_err(),
            "a backslash after an encoding must be refused: {raw:?}"
        );
    }

    // The same positions without the forbidden byte stay valid, so the test
    // above is about the byte and not about the encoding.
    for raw in ["/a%41", "/ab%41x", "/a%41%41"] {
        assert!(NormalizedPath::parse(raw).is_ok(), "{raw:?}");
    }
}
