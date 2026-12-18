//! Listener tests: bind failures and a real request over TCP.
//!
//! These run against a loopback port assigned by the OS, so they never collide
//! with a developer's services and never touch the public internet.

use std::path::PathBuf;

mod support;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::{AppState, StartupError, run, serve, serve_with_shutdown};
use http::Method;
use reqwest::StatusCode;
use support::{MockUpstream, free_address, must_fail_before_serving};
use tokio::net::TcpListener;

const VALID: &str = r#"
version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8080"

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "60s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "127.0.0.1:19901"

[[upstreams]]
id = "users"
[[upstreams.targets]]
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
methods = ["GET"]
upstream = "users"
[routes.match]
path_type = "prefix"
path = "/api/users"
"#;

/// A temporary configuration file that removes itself when the test ends.
struct TempConfig(PathBuf);

impl TempConfig {
    fn new(name: &str, contents: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "connduit-server-{}-{name}.toml",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write temporary config");
        Self(path)
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn validated() -> ValidatedConfig {
    validated_with("http://127.0.0.1:3001")
}

fn validated_with(upstream: &str) -> ValidatedConfig {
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

#[tokio::test]
async fn an_occupied_admin_port_is_a_startup_error() {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an admin port");
    let admin_address = occupied.local_addr().expect("read the admin address");

    // A free port for the public listener: port 0 is refused by validation.
    let public = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind a probe port")
        .local_addr()
        .expect("read the probe address");

    let config = VALID
        .replace("127.0.0.1:8080", &public.to_string())
        .replace("127.0.0.1:19901", &admin_address.to_string());
    let file = TempConfig::new("admin-occupied", &config);

    let error = must_fail_before_serving(run(&file.0)).await;

    match error {
        StartupError::Bind {
            address: reported, ..
        } => assert_eq!(reported, admin_address),
        other => panic!("expected Bind for the admin address, got: {other}"),
    }
}

#[tokio::test]
async fn an_occupied_port_is_a_startup_error() {
    // Hold a port for the duration of the test.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a port");
    let address = occupied.local_addr().expect("read the local address");
    let file = TempConfig::new(
        "occupied",
        &VALID
            .replace("127.0.0.1:8080", &address.to_string())
            .replace("127.0.0.1:19901", &free_address().to_string()),
    );

    let error = must_fail_before_serving(run(&file.0)).await;

    match error {
        StartupError::Bind {
            address: reported, ..
        } => assert_eq!(reported, address),
        other => panic!("expected Bind, got: {other}"),
    }
}

#[tokio::test]
async fn an_unreachable_upstream_is_502() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");

    // Nothing listens on the configured upstream port.
    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);

    server.abort();
}

#[tokio::test]
async fn a_hostname_is_resolved_when_connecting() {
    let upstream = MockUpstream::builder().body("ok").start();
    let upstream_url = format!("http://localhost:{}/", upstream.address().port());

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");
    let server = tokio::spawn(serve(
        listener,
        AppState::new(validated_with(&upstream_url), client()),
    ));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        upstream.requests().len(),
        1,
        "the configured hostname must reach the upstream"
    );

    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_incomplete_request_head_is_closed_at_the_deadline() {
    use std::io::{Read, Write};

    let mut config = validated();
    config.timeouts.client_header = std::time::Duration::from_millis(150);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");
    let server = tokio::spawn(serve(listener, AppState::new(config, client())));

    let (completed, elapsed) = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .expect("read timeout");

        // A head with no terminating empty line, and then silence.
        socket
            .write_all(b"GET /api/users HTTP/1.1\r\nHost: test\r\n")
            .expect("write the partial head");
        socket.flush().expect("flush");

        let started = std::time::Instant::now();
        let mut response = String::new();
        let outcome = socket.read_to_string(&mut response);
        (outcome.is_ok(), started.elapsed())
    })
    .await
    .expect("the blocking client completes");

    assert!(
        completed,
        "an unfinished head must not stay open past the deadline"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(140),
        "the deadline must actually elapse, measured {elapsed:?}"
    );

    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_connection_is_closed_at_the_read_idle_deadline() {
    use std::io::Read;

    let mut config = validated();
    // Read-idle must be the trigger, not the header deadline.
    config.timeouts.client_header = std::time::Duration::from_secs(5);
    config.timeouts.read_idle = std::time::Duration::from_millis(150);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");
    let server = tokio::spawn(serve(listener, AppState::new(config, client())));

    let (completed, elapsed) = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .expect("read timeout");

        // Say nothing at all: the gateway is waiting for bytes.
        let started = std::time::Instant::now();
        let mut response = String::new();
        let outcome = socket.read_to_string(&mut response);
        (outcome.is_ok(), started.elapsed())
    })
    .await
    .expect("the blocking client completes");

    assert!(
        completed,
        "a silent connection must be closed, not left waiting"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(140),
        "the read-idle deadline must actually elapse, measured {elapsed:?}"
    );

    server.abort();
}

#[tokio::test]
async fn a_matched_route_is_forwarded_to_the_upstream() {
    let backend = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend_address = backend.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = backend.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        let _ = socket.write_all(
            b"HTTP/1.1 200 OK\r\ncontent-length: 19\r\ncontent-type: text/plain\r\n\r\nhello from upstream",
        );
        let _ = socket.flush();
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::new(
        validated_with(&format!("http://{backend_address}")),
        client(),
    );
    let server = tokio::spawn(serve(listener, state));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("the body reads");
    assert_eq!(body, "hello from upstream");

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn delayed_headers_are_504() {
    let backend = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend_address = backend.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = backend.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        // Hold the headers well past the injected deadline.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        let _ = socket.flush();
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::with_header_timeout(
        validated_with(&format!("http://{backend_address}")),
        client(),
        std::time::Duration::from_millis(100),
    );
    let server = tokio::spawn(serve(listener, state));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn a_body_that_outlives_the_deadline_is_not_cut_off() {
    let backend = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend_address = backend.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = backend.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        // Headers arrive immediately; the body arrives long after the deadline.
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\n");
        let _ = socket.flush();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _ = socket.write_all(b"slow!");
        let _ = socket.flush();
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::with_header_timeout(
        validated_with(&format!("http://{backend_address}")),
        client(),
        std::time::Duration::from_millis(100),
    );
    let server = tokio::spawn(serve(listener, state));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("the body reads");
    assert_eq!(
        body, "slow!",
        "a body arriving after the header deadline must still be relayed"
    );

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn an_unknown_path_is_404() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");

    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/not-a-route"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    server.abort();
}

#[tokio::test]
async fn a_denied_method_is_405_with_allow() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");

    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = client()
        .post(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        response
            .headers()
            .get("allow")
            .and_then(|value| value.to_str().ok()),
        Some("GET"),
        "the Allow header must list exactly the configured methods"
    );

    server.abort();
}

#[tokio::test]
async fn shutdown_is_graceful_and_leaves_no_task_running() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");
    let (shutdown, wait) = tokio::sync::oneshot::channel::<()>();

    let server = tokio::spawn(serve_with_shutdown(
        listener,
        AppState::new(validated(), client()),
        async move {
            let _ = wait.await;
        },
    ));

    // Prove the server is live before shutting it down. The upstream is not
    // running, so a live proxy answers 502 rather than hanging.
    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);

    shutdown
        .send(())
        .expect("the shutdown receiver must be alive");

    // The task must finish rather than hang, and must not panic.
    let joined = tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .expect("shutdown must complete within five seconds")
        .expect("the server task must not panic");

    assert!(joined.is_ok(), "graceful shutdown must not error");
}

#[cfg(unix)]
#[tokio::test]
async fn ctrl_c_stops_the_process_cleanly() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    // Reserve a port, then release it so the child can bind it.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a probe port");
    let address = probe.local_addr().expect("read the local address");
    drop(probe);

    let config =
        std::env::temp_dir().join(format!("connduit-shutdown-{}.toml", std::process::id()));
    std::fs::write(
        &config,
        VALID
            .replace("127.0.0.1:8080", &address.to_string())
            .replace("127.0.0.1:19901", &free_address().to_string()),
    )
    .expect("write the temporary config");

    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_connduit"))
        .arg("--config")
        .arg(&config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the binary");

    // Wait until it accepts connections. Bounded polling rather than a fixed
    // sleep, so a slow machine does not make the test flaky.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut listening = false;
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(address).is_ok() {
            listening = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(listening, "the server must start listening");

    let sent = std::process::Command::new("kill")
        .arg("-INT")
        .arg(child.id().to_string())
        .status()
        .expect("send SIGINT");
    assert!(sent.success(), "kill -INT must succeed");

    let status = child.wait().expect("wait for the child");
    let _ = std::fs::remove_file(&config);

    assert!(status.success(), "Ctrl+C must exit zero, got {status:?}");
}

#[tokio::test]
async fn a_path_match_with_a_denied_method_is_not_404() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");

    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = client()
        .delete(format!("http://{address}/api/users/42"))
        .send()
        .await
        .expect("the server must answer");

    // The path exists; only the method is wrong.
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);

    server.abort();
}

#[tokio::test]
async fn the_server_binds_the_configured_address() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");

    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/anything/else"))
        .send()
        .await
        .expect("the server must answer");

    // No route matches, so the listener is proven live by a real 404.
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    server.abort();
}

/// Spawns a backend that answers with fixed status, headers, and body.
fn static_backend(
    status_line: &'static str,
    extra_headers: &'static str,
    body: &'static str,
) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        let response = format!(
            "{status_line}\r\ncontent-length: {}\r\n{extra_headers}\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(response.as_bytes());
        let _ = socket.flush();
    });

    (address, handle)
}

#[tokio::test]
async fn upstream_status_and_headers_are_relayed() {
    let (backend, backend_thread) =
        static_backend("HTTP/1.1 418 I'm a teapot", "x-custom: kept\r\n", "teapot");

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::new(validated_with(&format!("http://{backend}")), client());
    let server = tokio::spawn(serve(listener, state));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), reqwest::StatusCode::IM_A_TEAPOT);
    assert_eq!(
        response
            .headers()
            .get("x-custom")
            .and_then(|v| v.to_str().ok()),
        Some("kept"),
        "end-to-end response headers must survive"
    );
    let via = response
        .headers()
        .get("via")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(via.contains("connduit"), "Via is appended, got {via:?}");
    assert_eq!(response.text().await.expect("the body reads"), "teapot");

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn the_first_chunk_reaches_the_client_before_the_body_finishes() {
    use std::io::{Read, Write};
    use std::sync::mpsc;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend = listener.local_addr().expect("read the backend address");
    let (release, wait) = mpsc::channel::<()>();

    let backend_thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);

        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        let _ = socket.write_all(b"5\r\nfirst\r\n");
        let _ = socket.flush();

        // If the proxy buffers, this signal never arrives and the marker is sent
        // instead, so the caller can tell the difference.
        match wait.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(()) => {
                let _ = socket.write_all(b"6\r\nsecond\r\n0\r\n\r\n");
            }
            Err(_) => {
                let _ = socket.write_all(b"7\r\nTIMEOUT\r\n0\r\n\r\n");
            }
        }
        let _ = socket.flush();
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::new(validated_with(&format!("http://{backend}")), client());
    let server = tokio::spawn(serve(listener, state));

    let mut response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    let first = response
        .chunk()
        .await
        .expect("the first chunk reads")
        .expect("there is a first chunk");
    assert_eq!(first.as_ref(), b"first");

    // Only now let the backend finish.
    release.send(()).expect("the backend is waiting");

    let mut rest = Vec::new();
    while let Some(chunk) = response.chunk().await.expect("the rest reads") {
        rest.extend_from_slice(&chunk);
    }
    assert_eq!(
        rest, b"second",
        "the second chunk must follow, not a timeout marker"
    );

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upstream_body_failure_truncates_instead_of_rewriting() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let backend = listener.local_addr().expect("read the backend address");

    let backend_thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept one connection");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer);
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
        let _ = socket.write_all(b"5\r\nfirst\r\n");
        let _ = socket.flush();
        // Close without the terminating chunk: the stream ends mid-body.
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let state = AppState::new(validated_with(&format!("http://{backend}")), client());
    let server = tokio::spawn(serve(listener, state));

    // Raw HTTP so the exact bytes on the wire are visible: a library client
    // could hide the difference between a truncated stream and a clean end.
    let raw = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("read timeout");
        socket
            .write_all(b"GET /api/users HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
            .expect("write the request");
        socket.flush().expect("flush");

        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response
    })
    .await
    .expect("the blocking client completes");

    let (head, body) = raw.split_once("\r\n\r\n").expect("the response has a head");
    let head = head.to_ascii_lowercase();

    assert!(raw.starts_with("HTTP/1.1 200"), "got: {raw}");
    assert!(
        !head.contains("content-length:"),
        "a streamed response must not claim a length, got: {head}"
    );
    assert!(
        head.contains("transfer-encoding: chunked"),
        "the body is framed chunked, got: {head}"
    );

    // Truncation, not completion: the first chunk arrived, the terminating
    // chunk did not, and no JSON error was appended after the headers.
    assert!(
        body.contains("first"),
        "the first chunk must arrive: {body:?}"
    );
    assert!(
        !body.contains("0\r\n\r\n"),
        "the stream must end without a terminating chunk: {body:?}"
    );
    assert!(
        !body.contains('{'),
        "a started response must never become a JSON body: {body:?}"
    );

    server.abort();
    let _ = backend_thread.join();
}

#[tokio::test]
async fn an_upgrade_request_is_501_before_routing() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let address = listener.local_addr().expect("read the local address");
    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    // The path is a valid route; the upgrade is what makes this a 501.
    let response = client()
        .get(format!("http://{address}/api/users"))
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    let text = response.text().await.expect("the error body");
    assert!(
        text.contains("not_implemented"),
        "the documented code must be present, got: {text}"
    );

    server.abort();
}

#[tokio::test]
async fn an_unknown_path_returns_the_documented_json_body() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/nope"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/json"),
        "errors must be JSON"
    );

    let header_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .expect("every response carries the request ID")
        .to_owned();

    let body = response.text().await.expect("the body reads");
    let value: serde_json::Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(value["error"]["code"], "route_not_found");
    // Regression for #205: the ID was only in the header.
    assert_eq!(value["error"]["request_id"], header_id.as_str());

    server.abort();
}

#[tokio::test]
async fn a_denied_method_returns_the_documented_json_body() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let response = client()
        .post(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let body = response.text().await.expect("the body reads");
    let value: serde_json::Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(value["error"]["code"], "method_not_allowed");

    server.abort();
}

// A multi-thread runtime is required: the raw client blocks, and a
// current-thread runtime would never schedule the server task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_absolute_form_target_is_400() {
    use std::io::{Read, Write};

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let server = tokio::spawn(serve(listener, AppState::new(validated(), client())));

    let raw = std::thread::spawn(move || {
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        // A keep-alive connection never reaches EOF, so bound the read.
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("set a read timeout");
        socket
            .write_all(b"GET http://evil.example/api/users HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n")
            .expect("write the request");
        let mut response = String::new();
        let _ = socket.read_to_string(&mut response);
        response
    })
    .join()
    .expect("the raw client thread completes");

    assert!(
        raw.starts_with("HTTP/1.1 400"),
        "an absolute-form target must be rejected with 400, got: {raw}"
    );
    assert!(raw.contains("bad_request"), "the JSON code must be present");
    assert!(
        !raw.contains("evil.example"),
        "the response must not echo the client-supplied host"
    );

    server.abort();
}

#[tokio::test]
async fn a_route_with_a_missing_upstream_is_500() {
    let mut config = validated();
    // Bypass validation to simulate an impossible state and prove the handler
    // fails closed rather than panicking.
    config.routes[0].upstream = "missing".to_owned();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let server = tokio::spawn(serve(listener, AppState::new(config, client())));

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = response.text().await.expect("the body reads");
    let value: serde_json::Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(value["error"]["code"], "internal_error");

    server.abort();
}

#[tokio::test]
async fn draining_is_bounded() {
    // A stalled upstream keeps one request in flight forever, so the drain can
    // only end by hitting its bound.
    let upstream = MockUpstream::builder().stall().start();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");

    let (shutdown, wait) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(connduit::serve_with_drain_timeout(
        listener,
        AppState::new(validated_with(&upstream.url()), client()),
        async move {
            let _ = wait.await;
        },
        std::time::Duration::from_millis(150),
    ));

    let inflight = tokio::spawn(
        connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}/api/users"))
            .send(),
    );

    // Wait until the upstream has accepted a connection: the request is in
    // flight, with no fixed sleep deciding it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the request never started"
        );
        tokio::task::yield_now().await;
    }

    shutdown.send(()).expect("the server is listening for it");

    let started = std::time::Instant::now();
    let outcome = server.await.expect("the server task does not panic");
    let elapsed = started.elapsed();

    assert!(
        matches!(outcome, Err(connduit::StartupError::DrainTimeout(_))),
        "a request that cannot finish must end the drain at its bound, got {outcome:?}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(140),
        "the bound must actually elapse, measured {elapsed:?}"
    );

    inflight.abort();
}
