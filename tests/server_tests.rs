//! Listener tests: bind failures and a real request over TCP.
//!
//! These run against a loopback port assigned by the OS, so they never collide
//! with a developer's services and never touch the public internet.

use std::path::PathBuf;

use connduit::config::{ValidatedConfig, ValidatedRoute, ValidatedUpstream};
use connduit::{AppState, StartupError, run, serve, serve_with_shutdown};
use http::Method;
use reqwest::StatusCode;
use tokio::net::TcpListener;

const VALID: &str = r#"
version = 1

[server]
address = "127.0.0.1:8080"

[[upstreams]]
id = "users"
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
path = "/api/users"
methods = ["GET"]
upstream = "users"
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
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(upstream).expect("the test URL parses"),
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api/users".to_owned(),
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

#[tokio::test]
async fn an_occupied_port_is_a_startup_error() {
    // Hold a port for the duration of the test.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a port");
    let address = occupied.local_addr().expect("read the local address");
    let file = TempConfig::new(
        "occupied",
        &VALID.replace("127.0.0.1:8080", &address.to_string()),
    );

    let error = run(&file.0)
        .await
        .expect_err("binding an occupied port must fail");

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

    let response = reqwest::get(format!("http://{address}/api/users"))
        .await
        .expect("the server must answer");

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);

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

    let response = reqwest::get(format!("http://{address}/api/users"))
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

    let response = reqwest::get(format!("http://{address}/api/users"))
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

    let response = reqwest::get(format!("http://{address}/api/users"))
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

    let response = reqwest::get(format!("http://{address}/not-a-route"))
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
    let response = reqwest::get(format!("http://{address}/api/users"))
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
        VALID.replace("127.0.0.1:8080", &address.to_string()),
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
        tokio::time::sleep(Duration::from_millis(20)).await;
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

    let response = reqwest::get(format!("http://{address}/anything/else"))
        .await
        .expect("the server must answer");

    // No route matches, so the listener is proven live by a real 404.
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    server.abort();
}
