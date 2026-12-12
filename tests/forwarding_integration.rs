//! Two-backend integration tests.
//!
//! Each test starts two mock backends on ephemeral loopback ports, points the
//! proxy at both through configuration, and asserts which backend received the
//! request. Nothing here touches the public internet.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, serve};
use http::Method;
use reqwest::StatusCode;
use tokio::net::TcpListener;

/// A backend that records every request it receives and answers with a fixed
/// body and status.
struct Backend {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Backend {
    fn start(body: &'static str, status: &'static str) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
        let address = listener.local_addr().expect("read the backend address");
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);

        let handle = std::thread::spawn(move || {
            // Two connections: one per test case that targets this backend.
            for _ in 0..2 {
                let Ok((mut socket, _)) = listener.accept() else {
                    return;
                };

                let mut raw = Vec::new();
                let mut buffer = [0u8; 4096];

                // Read the head, then the declared body if any.
                loop {
                    let Ok(read) = socket.read(&mut buffer) else {
                        return;
                    };
                    if read == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buffer[..read]);

                    if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);

                        if raw.len() >= head_end + 4 + length {
                            break;
                        }
                    }
                }

                let text = String::from_utf8_lossy(&raw).to_string();
                recorded
                    .lock()
                    .expect("the log lock is not poisoned")
                    .push(text);

                let response = format!(
                    "{status}\r\ncontent-length: {}\r\nx-backend: {body}\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes());
                let _ = socket.flush();
            }
        });

        Self {
            address,
            requests,
            handle: Some(handle),
        }
    }

    fn received(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("the log lock is not poisoned")
            .clone()
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // The threads exit when their listener is closed by process end; joining
        // here would block a test that did not use every connection.
        if let Some(handle) = self.handle.take() {
            drop(handle);
        }
    }
}

fn config_with(users: &SocketAddr, catalog: &SocketAddr) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        tls: None,
        upstreams: vec![
            ValidatedUpstream {
                id: "users".to_owned(),
                targets: vec![ValidatedTarget {
                    url: url::Url::parse(&format!("http://{users}")).expect("users URL"),
                    ca: None,
                }],
                preserve_host: false,
                max_in_flight: None,
                queue_wait: std::time::Duration::ZERO,
            },
            ValidatedUpstream {
                id: "catalog".to_owned(),
                targets: vec![ValidatedTarget {
                    url: url::Url::parse(&format!("http://{catalog}")).expect("catalog URL"),
                    ca: None,
                }],
                preserve_host: false,
                max_in_flight: None,
                queue_wait: std::time::Duration::ZERO,
            },
        ],
        routes: vec![
            ValidatedRoute {
                id: "users-api".to_owned(),
                path: "/api/users".to_owned(),
                path_type: PathType::Prefix,
                strip_prefix: false,
                methods: vec![Method::GET, Method::POST],
                upstream: "users".to_owned(),
            },
            ValidatedRoute {
                id: "catalog-api".to_owned(),
                path: "/api/catalog".to_owned(),
                path_type: PathType::Prefix,
                strip_prefix: false,
                methods: vec![Method::GET],
                upstream: "catalog".to_owned(),
            },
        ],
    }
}

fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

/// Starts the proxy in front of the two backends and returns its base URL.
async fn start_proxy(
    state: AppState,
) -> (
    String,
    tokio::task::JoinHandle<Result<(), connduit::StartupError>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let server = tokio::spawn(serve(listener, state));
    (format!("http://{address}"), server)
}

#[tokio::test]
async fn each_route_reaches_its_own_backend() {
    let users = Backend::start("users-body", "HTTP/1.1 200 OK");
    let catalog = Backend::start("catalog-body", "HTTP/1.1 201 Created");

    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let users_response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy answers");
    assert_eq!(users_response.status(), StatusCode::OK);
    assert_eq!(
        users_response.text().await.expect("body"),
        "users-body",
        "the users route must reach the users backend"
    );

    let catalog_response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/catalog/42"))
        .send()
        .await
        .expect("the proxy answers");
    assert_eq!(
        catalog_response.status(),
        StatusCode::CREATED,
        "the upstream status must be preserved"
    );
    assert_eq!(
        catalog_response.text().await.expect("body"),
        "catalog-body",
        "the catalog route must reach the catalog backend"
    );

    assert_eq!(users.received().len(), 1);
    assert_eq!(catalog.received().len(), 1);

    server.abort();
}

#[tokio::test]
async fn post_body_and_method_are_forwarded() {
    let users = Backend::start("accepted", "HTTP/1.1 200 OK");
    let catalog = Backend::start("unused", "HTTP/1.1 200 OK");

    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let response = client()
        .post(format!("{base}/api/users"))
        .body("payload=42")
        .send()
        .await
        .expect("the proxy answers");

    assert_eq!(response.status(), StatusCode::OK);

    let received = users.received();
    let request = received.first().expect("the backend received one request");
    let head = request.to_ascii_lowercase();

    assert!(head.starts_with("post /api/users"), "got: {head}");
    assert!(request.contains("payload=42"), "the body must be forwarded");

    server.abort();
}

#[tokio::test]
async fn the_query_string_is_preserved() {
    let users = Backend::start("ok", "HTTP/1.1 200 OK");
    let catalog = Backend::start("unused", "HTTP/1.1 200 OK");

    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users?active=1&sort=name"))
        .send()
        .await
        .expect("the proxy answers");
    assert_eq!(response.status(), StatusCode::OK);

    let received = users.received();
    let request = received.first().expect("the backend received one request");
    let first_line = request.lines().next().unwrap_or_default();

    assert!(
        first_line.contains("?active=1&sort=name"),
        "the query string must reach the upstream unchanged, got: {first_line}"
    );

    server.abort();
}

// ---------- structured logging ----------

use std::sync::OnceLock;

static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

/// A writer that appends formatted log output to a shared buffer.
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("the log buffer is not poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Installs the capturing subscriber once and returns the shared buffer.
fn capture_logs() -> Arc<Mutex<Vec<u8>>> {
    LOGS.get_or_init(|| {
        let buffer: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let writer = Arc::clone(&buffer);

        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || Sink(Arc::clone(&writer)))
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();

        let _ = tracing::subscriber::set_global_default(subscriber);
        buffer
    })
    .clone()
}

#[tokio::test]
async fn request_logs_carry_the_required_fields_and_no_secrets() {
    let logs = capture_logs();

    let users = Backend::start("ok", "HTTP/1.1 200 OK");
    let catalog = Backend::start("unused", "HTTP/1.1 200 OK");
    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let response = client()
        .get(format!("{base}/api/users?token=SUPERSECRET"))
        .header("authorization", "Bearer TOPSECRET")
        .header("cookie", "session=COOKIESECRET")
        .send()
        .await
        .expect("the proxy answers");

    assert_eq!(response.status(), StatusCode::OK);

    // Other tests log concurrently into the same buffer, so the line is
    // selected by this request's own ID. The event is written when the
    // response body has been relayed, so read the body, then wait for it.
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .expect("every response carries the request ID")
        .to_owned();
    let _ = response.bytes().await.expect("the body arrives");

    let needle = format!("request_id={request_id}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let captured = loop {
        let captured =
            String::from_utf8_lossy(&logs.lock().expect("the log buffer is not poisoned"))
                .to_string();
        if captured.contains(&needle) {
            break captured;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the request never produced a log line"
        );
        tokio::task::yield_now().await;
    };

    let line = captured
        .lines()
        .find(|line| line.contains("request completed") && line.contains(&needle))
        .expect("the request produced a log line");

    // Required fields.
    assert!(line.contains("route_id=users-api"), "route id: {line}");
    assert!(line.contains("method=GET"), "method: {line}");
    assert!(line.contains("status=200"), "status: {line}");
    assert!(line.contains("duration_ms="), "duration: {line}");
    assert!(line.contains("outcome=forwarded"), "outcome: {line}");

    // Redaction: no credential, cookie, or query string may reach the log.
    // The values are fixed test markers, not credentials.
    for marker in ["SUPERSECRET", "TOPSECRET", "COOKIESECRET", "token="] {
        assert!(
            !captured.contains(marker),
            "logs must not contain the marker {marker:?}"
        );
    }

    server.abort();
}

#[tokio::test]
async fn error_requests_log_their_outcome() {
    let logs = capture_logs();

    let users = Backend::start("ok", "HTTP/1.1 200 OK");
    let catalog = Backend::start("unused", "HTTP/1.1 200 OK");
    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/definitely-not-a-route"))
        .send()
        .await
        .expect("the proxy answers");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let captured =
        String::from_utf8_lossy(&logs.lock().expect("the log buffer is not poisoned")).to_string();

    assert!(
        captured
            .lines()
            .any(|line| line.contains("outcome=route_not_found") && line.contains("status=404")),
        "a 404 must log its outcome"
    );

    server.abort();
}

// ---------- streaming shape ----------

/// Serves one response with chunked framing and the supplied chunks.
fn chunked_backend(chunks: Vec<Vec<u8>>) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);

        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        for chunk in chunks {
            let header = format!("{:x}\r\n", chunk.len());
            let _ = socket.write_all(header.as_bytes());
            let _ = socket.write_all(&chunk);
            let _ = socket.write_all(b"\r\n");
            let _ = socket.flush();
        }
        let _ = socket.write_all(b"0\r\n\r\n");
        let _ = socket.flush();
    });

    (address, handle)
}

#[tokio::test]
async fn an_unknown_length_response_is_relayed() {
    let chunks = vec![b"alpha".to_vec(), b"-beta-".to_vec(), b"gamma".to_vec()];
    let (backend, backend_thread) = chunked_backend(chunks);

    let config = config_with(&backend, &backend);
    let state = AppState::new(config, client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy answers");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.text().await.expect("the body reads"),
        "alpha-beta-gamma"
    );

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn a_large_body_is_relayed_without_truncation() {
    // 1 MiB in 8 KiB chunks: large enough that buffering would be obvious,
    // small enough to keep the suite fast.
    const CHUNK: usize = 8 * 1024;
    const CHUNKS: usize = 128;

    let chunks: Vec<Vec<u8>> = (0..CHUNKS)
        .map(|index| vec![(index % 251) as u8; CHUNK])
        .collect();
    let expected: Vec<u8> = chunks.concat();

    let (backend, backend_thread) = chunked_backend(chunks);

    let config = config_with(&backend, &backend);
    let state = AppState::new(config, client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy answers");

    assert_eq!(response.status(), StatusCode::OK);

    let received = response.bytes().await.expect("the body reads");
    assert_eq!(received.len(), expected.len(), "the body must arrive whole");
    assert_eq!(received.as_ref(), expected.as_slice(), "no byte may change");

    server.abort();
    let _ = backend_thread.join();
}

#[test]
fn the_forwarding_path_never_collects_a_body() {
    // A source-level guard: the streaming adapters must be the only way bodies
    // move. Reading the whole body would defeat them.
    let sources = [
        ("src/forwarding.rs", include_str!("../src/forwarding.rs")),
        ("src/lib.rs", include_str!("../src/lib.rs")),
    ];

    let forbidden = ["bytes().await", "text().await", "json().await"];

    for (name, source) in sources {
        for pattern in forbidden {
            assert!(
                !source.contains(pattern),
                "{name} must not call {pattern}: bodies are streamed, never collected"
            );
        }
    }
}

// ---------- failure and cancellation ----------

#[tokio::test]
async fn a_stream_error_after_headers_does_not_become_a_json_error() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend = listener.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        let _ = socket.write_all(b"5\r\nfirst\r\n");
        let _ = socket.flush();
        // Close mid-body: no terminating chunk.
    });

    let state = AppState::new(config_with(&backend, &backend), client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("headers arrive before the failure");

    assert_eq!(response.status(), StatusCode::OK);

    if let Ok(text) = response.text().await {
        assert!(
            !text.contains("upstream_error") && !text.contains("internal_error"),
            "a started response must not be replaced by an error body, got {text:?}"
        );
    }

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn a_client_disconnect_does_not_break_the_proxy() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend = listener.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        // First connection: stream forever until the client goes away.
        let (mut first, _) = listener.accept().expect("accept the streaming connection");
        let mut buffer = [0u8; 2048];
        let _ = first.read(&mut buffer);
        let _ = first.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        for _ in 0..10_000 {
            if first
                .write_all(b"20\r\n0123456789abcdef0123456789abcdef\r\n")
                .is_err()
            {
                break;
            }
            if first.flush().is_err() {
                break;
            }
        }
        drop(first);

        // Second connection: answer normally, proving the proxy still works.
        let (mut second, _) = listener.accept().expect("accept the second connection");
        let mut buffer = [0u8; 2048];
        let _ = second.read(&mut buffer);
        let _ = second.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nafter");
        let _ = second.flush();
    });

    let state = AppState::new(config_with(&backend, &backend), client());
    let (base, server) = start_proxy(state).await;

    // Read one chunk, then disconnect by dropping the response.
    let mut first = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy answers");
    let chunk = first.chunk().await.expect("a chunk arrives");
    assert!(chunk.is_some(), "the stream must start");
    drop(first);

    // A second, independent request must still succeed.
    let second = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy is still healthy");

    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(second.text().await.expect("the body reads"), "after");

    server.abort();
    let _ = backend_thread.join();
}

/// #330: the gateway refuses upgrade requests, so a `101` from an upstream
/// answers a question nobody asked. The client gets 502, not the 101.
#[tokio::test]
async fn an_unsolicited_101_from_the_upstream_is_a_502() {
    let users = Backend::start("raw bytes", "HTTP/1.1 101 Switching Protocols");
    let catalog = Backend::start("unused", "HTTP/1.1 200 OK");

    let state = AppState::new(config_with(&users.address, &catalog.address), client());
    let (base, server) = start_proxy(state).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("{base}/api/users"))
        .send()
        .await
        .expect("the proxy answers");

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = response.text().await.expect("the error body is readable");
    assert!(body.contains("upstream_error"), "got: {body}");

    server.abort();
}

/// A backend that answers with a valid head and then a chunk length that is
/// not hex. `together` puts both in one packet, which is what a client sees
/// when the head and the broken body arrive at once.
fn broken_chunk_backend(together: bool) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);

        let head = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n";
        let broken = b"zzzz not a chunk length\r\n";
        if together {
            let mut packet = Vec::from(&head[..]);
            packet.extend_from_slice(broken);
            let _ = socket.write_all(&packet);
        } else {
            let _ = socket.write_all(head);
            let _ = socket.flush();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = socket.write_all(broken);
        }
        let _ = socket.flush();
    });

    (address, handle)
}

/// #330: an upstream that breaks chunk framing is answered, or recorded.
///
/// The two arrangements are different failures and now get different answers.
/// When the broken chunk shares a packet with the head, the error is already
/// buffered when the gateway inspects the body, so the status is still the
/// gateway's to choose: it answers `502`. When the chunk arrives later, the
/// head has been relayed and is already the client's answer, so the only
/// honest thing left is to cut the body and record the exchange as
/// `upstream_abort`.
///
/// What is required of both: the client is never left waiting, and exactly one
/// record is written.
#[tokio::test]
async fn a_malformed_chunk_after_the_head_is_logged_as_an_upstream_abort() {
    let logs = capture_logs();

    for together in [true, false] {
        let (backend, backend_thread) = broken_chunk_backend(together);

        // Another test in this file also aborts a response, and both write to
        // the one log buffer. A route id of its own identifies this record.
        let route_id = format!("broken-chunk-{together}");
        let mut config = config_with(&backend, &backend);
        config.routes[0].id = route_id.clone();
        let state = AppState::new(config, client());
        let (base, server) = start_proxy(state).await;

        // Neither arrangement may hang, so the absence of a timeout here is
        // part of the assertion.
        let sent = connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("{base}/api/users"))
            .send()
            .await;

        if together {
            let response = sent.expect("a buffered failure is answered, not dropped");
            assert_eq!(
                response.status(),
                StatusCode::BAD_GATEWAY,
                "a body already broken when the head arrives must be answered 502"
            );
        } else if let Ok(response) = sent {
            assert_eq!(response.status(), StatusCode::OK, "together={together}");
            assert!(
                response.text().await.is_err(),
                "a broken body must not read as complete, together={together}"
            );
        }

        // The record travels with the body, so it is written as the stream ends.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let text = String::from_utf8(logs.lock().expect("the log buffer is readable").clone())
            .expect("the log is text");
        let completed: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("request completed") && line.contains(&route_id))
            .collect();

        assert_eq!(
            completed.len(),
            1,
            "one record for {route_id}, together={together}: {text}"
        );
        // The outcome follows the answer: a 502 the gateway chose is an
        // upstream error, while a body cut after the head is an abort.
        let expected = if together {
            "outcome=upstream_error"
        } else {
            "outcome=upstream_abort"
        };
        assert!(
            completed[0].contains(expected),
            "together={together} expected {expected}, got: {}",
            completed[0]
        );

        server.abort();
        let _ = backend_thread.join();
    }
}

/// A backend that answers immediately and sends its first chunk much later.
fn slow_chunk_backend(
    delay: std::time::Duration,
) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);

        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        let _ = socket.flush();
        std::thread::sleep(delay);
        let _ = socket.write_all(b"5\r\nhello\r\n0\r\n\r\n");
        let _ = socket.flush();
    });

    (address, handle)
}

/// A response whose first chunk comes long after its head still streams.
///
/// This is the counterpart to the `502` above, and the reason the body is
/// polled with a waker that wakes nothing rather than awaited. A
/// server-sent-events stream answers immediately and sends its first event
/// whenever there is one; a gateway that waited for that chunk before
/// answering would hold back every such response.
///
/// The assertion is on time, because that is the thing at risk: the head must
/// reach the client well before the backend has sent any body at all. It also
/// covers the other hazard of that design -- a stream left holding a waker
/// that wakes nothing would never deliver its body, so the body arriving at
/// all is the second half of the test.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_head_is_relayed_before_a_slow_first_chunk() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let delay = std::time::Duration::from_millis(600);
    let (backend, backend_thread) = slow_chunk_backend(delay);
    let config = config_with(&backend, &backend);
    let state = AppState::new(config, client());
    let (base, server) = start_proxy(state).await;

    let address: std::net::SocketAddr = base
        .trim_start_matches("http://")
        .parse()
        .expect("the proxy address parses");

    let started = std::time::Instant::now();
    let mut socket = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to the proxy");
    socket
        .write_all(b"GET /api/users HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
        .await
        .expect("write the request");

    // Read only as far as the end of the head, so the measurement is the time
    // to the head and not the time to the body.
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = tokio::time::timeout(delay * 3, socket.read(&mut byte))
            .await
            .expect("the head must arrive without waiting for the body")
            .expect("the head reads");
        assert!(
            read == 1,
            "the connection closed before the head was complete"
        );
        head.push(byte[0]);
    }
    let to_head = started.elapsed();

    let text = String::from_utf8_lossy(&head).to_string();
    assert!(
        text.starts_with("HTTP/1.1 200 OK"),
        "the upstream status is relayed: {text}"
    );
    assert!(
        to_head < delay,
        "the head must not wait for the first chunk: it took {to_head:?} with a {delay:?} delay"
    );

    // And the body still arrives, which a stream holding a waker that wakes
    // nothing would not deliver.
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(delay * 4, socket.read_to_end(&mut rest)).await;
    let body = String::from_utf8_lossy(&rest).to_string();
    assert!(
        body.contains("hello"),
        "the body must still be relayed after the head: {body:?}"
    );

    drop(server);
    let _ = backend_thread.join();
}

/// A backend that accepts a connection and then says nothing.
///
/// The gateway never gets to forward anything in this test, so the backend
/// only has to exist.
fn silent_backend() -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        if let Ok((socket, _)) = listener.accept() {
            std::thread::sleep(std::time::Duration::from_millis(900));
            drop(socket);
        }
    });

    (address, handle)
}

/// #322: a client that stalls mid-upload is told apart from one that hangs up.
///
/// Both answer `400` -- the stalled client is unlikely to read either status,
/// which is why the status is not what this is about. The outcome is: a stall
/// means `read_idle` is tighter than the clients in front of the gateway,
/// which is a tuning problem, while an abort is the client or the network.
/// Until this change both were logged `client_abort` and an operator could not
/// tell which they had.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_stalls_mid_upload_is_logged_as_a_timeout_not_an_abort() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let logs = capture_logs();
    let (backend, backend_thread) = silent_backend();

    let route_id = "stalled-upload";
    let mut config = config_with(&backend, &backend);
    config.routes[0].id = route_id.to_owned();
    config.timeouts.read_idle = std::time::Duration::from_millis(250);

    let state = AppState::new(config, client());
    let (base, server) = start_proxy(state).await;
    let address: std::net::SocketAddr = base
        .trim_start_matches("http://")
        .parse()
        .expect("the proxy address parses");

    let mut socket = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to the proxy");

    // A body that promises more than it sends, then stops. The promise is what
    // keeps the gateway reading, so `read_idle` is the thing that ends it.
    socket
        .write_all(b"POST /api/users HTTP/1.1\r\nHost: t\r\nContent-Length: 100\r\n\r\npartial")
        .await
        .expect("write the head and a partial body");
    socket.flush().await.expect("flush the partial body");

    let mut received = Vec::new();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        socket.read_to_end(&mut received),
    )
    .await;
    let answer = String::from_utf8_lossy(&received).to_string();

    assert!(
        answer.starts_with("HTTP/1.1 400"),
        "a stalled upload is refused, got: {answer:?}"
    );

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let text = String::from_utf8(logs.lock().expect("the log buffer is readable").clone())
        .expect("the log is text");
    let completed: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("request completed") && line.contains(route_id))
        .collect();

    assert_eq!(completed.len(), 1, "one record for {route_id}: {text}");
    assert!(
        completed[0].contains("outcome=client_timeout"),
        "a stall must not be reported as an abort, got: {}",
        completed[0]
    );

    drop(server);
    let _ = backend_thread.join();
}

/// The control for the test above: a client that really hangs up is still an
/// abort.
///
/// Without this, a stall detector that answered `true` for every body error
/// would pass the timeout test and silently relabel every disconnect. The two
/// tests only mean something as a pair.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_hangs_up_mid_upload_is_still_logged_as_an_abort() {
    use tokio::io::AsyncWriteExt;

    let logs = capture_logs();
    let (backend, backend_thread) = silent_backend();

    let route_id = "abandoned-upload";
    let mut config = config_with(&backend, &backend);
    config.routes[0].id = route_id.to_owned();
    // Long enough that it cannot be what ends the request.
    config.timeouts.read_idle = std::time::Duration::from_secs(30);

    let state = AppState::new(config, client());
    let (base, server) = start_proxy(state).await;
    let address: std::net::SocketAddr = base
        .trim_start_matches("http://")
        .parse()
        .expect("the proxy address parses");

    let mut socket = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to the proxy");
    socket
        .write_all(b"POST /api/users HTTP/1.1\r\nHost: t\r\nContent-Length: 100\r\n\r\npartial")
        .await
        .expect("write the head and a partial body");
    socket.flush().await.expect("flush the partial body");

    // Hang up without sending the rest.
    drop(socket);

    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let text = String::from_utf8(logs.lock().expect("the log buffer is readable").clone())
        .expect("the log is text");
    let completed: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("request completed") && line.contains(route_id))
        .collect();

    assert_eq!(completed.len(), 1, "one record for {route_id}: {text}");
    assert!(
        completed[0].contains("outcome=client_abort"),
        "a disconnect must stay an abort, got: {}",
        completed[0]
    );

    drop(server);
    let _ = backend_thread.join();
}
