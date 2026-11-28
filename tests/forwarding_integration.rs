//! Two-backend integration tests.
//!
//! Each test starts two mock backends on ephemeral loopback ports, points the
//! proxy at both through configuration, and asserts which backend received the
//! request. Nothing here touches the public internet.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use connduit::config::{ValidatedConfig, ValidatedRoute, ValidatedUpstream};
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
        upstreams: vec![
            ValidatedUpstream {
                id: "users".to_owned(),
                url: url::Url::parse(&format!("http://{users}")).expect("users URL"),
            },
            ValidatedUpstream {
                id: "catalog".to_owned(),
                url: url::Url::parse(&format!("http://{catalog}")).expect("catalog URL"),
            },
        ],
        routes: vec![
            ValidatedRoute {
                id: "users-api".to_owned(),
                path: "/api/users".to_owned(),
                methods: vec![Method::GET, Method::POST],
                upstream: "users".to_owned(),
            },
            ValidatedRoute {
                id: "catalog-api".to_owned(),
                path: "/api/catalog".to_owned(),
                methods: vec![Method::GET],
                upstream: "catalog".to_owned(),
            },
        ],
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .build()
        .expect("the test client builds")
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

    let users_response = reqwest::get(format!("{base}/api/users"))
        .await
        .expect("the proxy answers");
    assert_eq!(users_response.status(), StatusCode::OK);
    assert_eq!(
        users_response.text().await.expect("body"),
        "users-body",
        "the users route must reach the users backend"
    );

    let catalog_response = reqwest::get(format!("{base}/api/catalog/42"))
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

    let response = reqwest::get(format!("{base}/api/users?active=1&sort=name"))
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

    let captured =
        String::from_utf8_lossy(&logs.lock().expect("the log buffer is not poisoned")).to_string();

    let line = captured
        .lines()
        .find(|line| line.contains("request completed") && line.contains("users-api"))
        .expect("the request produced a log line");

    // Required fields.
    assert!(line.contains("route_id=users-api"), "route id: {line}");
    assert!(line.contains("method=GET"), "method: {line}");
    assert!(line.contains("status=200"), "status: {line}");
    assert!(line.contains("duration_ms="), "duration: {line}");
    assert!(line.contains("outcome=forwarded"), "outcome: {line}");

    // Redaction: no credential, cookie, or query string may reach the log.
    for secret in ["SUPERSECRET", "TOPSECRET", "COOKIESECRET", "token="] {
        assert!(
            !captured.contains(secret),
            "logs must not contain {secret:?}"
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

    let response = reqwest::get(format!("{base}/definitely-not-a-route"))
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
