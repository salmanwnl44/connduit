//! The log contract: required fields, and the guarantee that secrets stay out.
//!
//! The subscriber writes synchronously to a captured sink, so a line is already
//! present when the request or startup event returns.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedUpstream,
};
use http::Method;
use tokio::net::TcpListener;

#[path = "../support/mod.rs"]
mod support;

use support::MockUpstream;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("the capture buffer is not poisoned")
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn contents(&self) -> String {
        String::from_utf8_lossy(
            &self
                .0
                .lock()
                .expect("the capture buffer is not poisoned")
                .clone(),
        )
        .to_string()
    }
}

static CAPTURE: OnceLock<Capture> = OnceLock::new();

fn capture() -> Capture {
    CAPTURE
        .get_or_init(|| {
            let sink = Capture::default();
            let writer = sink.clone();

            let subscriber = tracing_subscriber::fmt()
                .json()
                .with_writer(move || writer.clone())
                .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
                .finish();

            tracing::subscriber::set_global_default(subscriber)
                .expect("the subscriber is installed exactly once");

            sink
        })
        .clone()
}

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            url: url::Url::parse(upstream).expect("the test URL parses"),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
            ca: None,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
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
    tokio::spawn(connduit::serve(listener, AppState::new(config, client())));
    address
}

#[tokio::test]
async fn the_request_event_has_every_required_field() {
    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .header("authorization", "Bearer TOPSECRET")
        .header("cookie", "session=TOPSECRET")
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let id = response
        .headers()
        .get("x-request-id")
        .expect("the request id header is present")
        .to_str()
        .expect("the id is visible ASCII")
        .to_owned();

    // The event is written when the exchange ends, so read the body and wait
    // for the line rather than assuming it is already there.
    let _ = response.bytes().await.expect("the body arrives");
    let needle = format!("\"request_id\":\"{id}\"");
    let deadline = Instant::now() + Duration::from_secs(5);
    let contents = loop {
        let contents = capture.contents();
        if contents.contains(&needle) {
            break contents;
        }
        assert!(
            Instant::now() < deadline,
            "the request event never appeared"
        );
        tokio::task::yield_now().await;
    };
    let line = contents
        .lines()
        .find(|line| line.contains("\"message\":\"request completed\"") && line.contains(&needle))
        .expect("the request event was captured");

    for field in [
        "\"request_id\"",
        "\"route_id\"",
        "\"upstream_id\"",
        "\"method\"",
        "\"status\"",
        "\"duration_ms\"",
        "\"upstream_ttfb_ms\"",
        "\"bytes_in\"",
        "\"bytes_out\"",
        "\"outcome\"",
    ] {
        assert!(line.contains(field), "missing {field} in: {line}");
    }
    assert!(
        line.contains(&format!("\"request_id\":\"{id}\"")),
        "got: {line}"
    );
}

#[tokio::test]
async fn secrets_never_appear_in_a_log_line() {
    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    // Credentials, a session cookie, and sensitive query values.
    client()
        .get(format!(
            "http://{address}/api/users?token=QUERYSECRET&password=QUERYSECRET"
        ))
        .header("authorization", "Bearer TOPSECRET")
        .header("cookie", "session=TOPSECRET")
        .header("proxy-authorization", "Basic TOPSECRET")
        .send()
        .await
        .expect("the gateway answers");

    let contents = capture.contents();

    assert!(
        !contents.contains("TOPSECRET"),
        "a credential or cookie value reached the log"
    );
    assert!(
        !contents.contains("QUERYSECRET"),
        "a query value reached the log"
    );
}

#[tokio::test]
async fn the_startup_event_has_the_operator_fields() {
    let capture = capture();

    let path = std::env::temp_dir().join(format!("connduit-log-{}.toml", std::process::id()));
    std::fs::write(&path, config_toml()).expect("write the temporary config");

    let run_path = path.clone();
    let server = tokio::spawn(async move { connduit::run(&run_path).await });

    // The startup line is synchronous; poll the capture rather than guess.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture
        .contents()
        .lines()
        .any(|line| line.contains("\"message\":\"listening\""))
    {
        assert!(
            Instant::now() < deadline,
            "the startup event never appeared"
        );
        tokio::task::yield_now().await;
    }

    server.abort();
    let _ = std::fs::remove_file(&path);

    let contents = capture.contents();
    let line = contents
        .lines()
        .find(|line| line.contains("\"message\":\"listening\""))
        .expect("the startup event was captured");

    for field in ["\"address\"", "\"config_path\"", "\"max_connections\""] {
        assert!(line.contains(field), "missing {field} in: {line}");
    }
}

/// Minimal TOML for `run`, so the startup event is produced by the real path.
fn config_toml() -> String {
    r#"version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:18081"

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
address = "127.0.0.1:18082"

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
path = "/api"
"#
    .to_owned()
}
