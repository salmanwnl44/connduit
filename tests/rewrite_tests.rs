//! `strip_prefix` rewriting, per match type.
//!
//! Rewriting runs on the normalized path, after the route decision, so the
//! remaining path cannot come from a different value than the one matched.

mod support;

use std::net::SocketAddr;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str, path: &str, path_type: PathType, strip_prefix: bool) -> ValidatedConfig {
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
            path: path.to_owned(),
            path_type,
            strip_prefix,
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

async fn get(address: SocketAddr, path: &str) -> reqwest::Response {
    connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}{path}"))
        .send()
        .await
        .expect("the gateway answers")
}

/// The request line the upstream received.
fn forwarded(upstream: &MockUpstream) -> String {
    upstream
        .requests()
        .first()
        .cloned()
        .expect("the upstream received a request")
}

#[tokio::test]
async fn a_nested_prefix_is_removed_and_the_query_is_kept() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api", PathType::Prefix, true)).await;

    let response = get(address, "/api/users/7?x=1&y=two").await;
    assert_eq!(response.status(), 200);

    let request = forwarded(&upstream);
    assert!(
        request.starts_with("GET /users/7?x=1&y=two HTTP/1.1"),
        "got: {request}"
    );
}

#[tokio::test]
async fn the_bare_prefix_becomes_the_root() {
    let upstream = MockUpstream::builder().body("ok").connections(2).start();
    let address = start(config(&upstream.url(), "/api", PathType::Prefix, true)).await;

    assert_eq!(get(address, "/api").await.status(), 200);
    assert_eq!(get(address, "/api/").await.status(), 200);

    let requests = upstream.requests();
    assert!(
        requests[0].starts_with("GET / HTTP/1.1"),
        "got: {}",
        requests[0]
    );
    assert!(
        requests[1].starts_with("GET / HTTP/1.1"),
        "got: {}",
        requests[1]
    );
}

#[tokio::test]
async fn an_exact_match_becomes_the_root() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api/users", PathType::Exact, true)).await;

    assert_eq!(get(address, "/api/users").await.status(), 200);

    let request = forwarded(&upstream);
    assert!(request.starts_with("GET / HTTP/1.1"), "got: {request}");
}

#[tokio::test]
async fn the_default_forwards_the_path_unchanged() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api", PathType::Prefix, false)).await;

    assert_eq!(get(address, "/api/users/7").await.status(), 200);

    let request = forwarded(&upstream);
    assert!(
        request.starts_with("GET /api/users/7 HTTP/1.1"),
        "got: {request}"
    );
}

#[tokio::test]
async fn an_exact_route_without_stripping_forwards_its_own_path() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(
        &upstream.url(),
        "/api/users",
        PathType::Exact,
        false,
    ))
    .await;

    assert_eq!(get(address, "/api/users").await.status(), 200);

    let request = forwarded(&upstream);
    assert!(
        request.starts_with("GET /api/users HTTP/1.1"),
        "got: {request}"
    );
}

/// #329: `/api//name/x` minus `/api` is `//name/x`, which common URL handling
/// reads as the host `name`. The request is refused and nothing is forwarded.
#[tokio::test]
async fn a_rewrite_that_would_begin_with_two_slashes_is_refused() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api", PathType::Prefix, true)).await;

    for path in ["/api//other.example/x?y=1", "/api///a", "/api//"] {
        let response = get(address, path).await;
        assert_eq!(response.status(), 400, "{path}");
    }

    assert!(
        upstream.requests().is_empty(),
        "nothing reaches the upstream: {:?}",
        upstream.requests()
    );
}

/// A root route matches such a path too, with no prefix removed: `/.//name/x`
/// normalizes to `//name/x`. That was refused before this change as well,
/// though later than routing; the test pins that no layer ever forwards it. A
/// client library resolves the dot segment away, so the request must be raw.
#[tokio::test]
async fn a_root_route_does_not_forward_a_path_that_normalizes_to_two_slashes() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/", PathType::Prefix, false)).await;

    let request = format!("GET /.//other.example/x HTTP/1.1@Host: {address}@Connection: close@@")
        .replace('@', "\r\n");
    let status_line = raw(address, request.into_bytes()).await;

    assert!(
        status_line.starts_with("HTTP/1.1 400"),
        "got: {status_line}"
    );
    assert!(
        upstream.requests().is_empty(),
        "nothing reaches the upstream: {:?}",
        upstream.requests()
    );
}

/// Sends `request` as it is written and returns the response's status line.
async fn raw(address: SocketAddr, request: Vec<u8>) -> String {
    use std::io::{Read, Write};

    tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("read timeout");
        let _ = socket.write_all(&request);
        let _ = socket.flush();
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response.replace("\r\n", " | ")
    })
    .await
    .expect("the blocking client completes")
}

/// Repeated slashes after the first segment are not a rewrite artefact and
/// stay as the client sent them.
#[tokio::test]
async fn repeated_slashes_inside_the_remaining_path_are_kept() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), "/api", PathType::Prefix, true)).await;

    let response = get(address, "/api/a//b").await;
    assert_eq!(response.status(), 200);

    let request = forwarded(&upstream);
    assert!(request.starts_with("GET /a//b HTTP/1.1"), "got: {request}");
}
