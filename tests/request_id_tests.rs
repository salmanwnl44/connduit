//! Request IDs: every response and log line carries the same identifier.
//!
//! The subscriber writes synchronously to a captured sink, so once a response
//! arrives its log line has already been written. That makes the comparison
//! deterministic without sleeping or draining a queue.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};

use connduit::config::{Limits, Timeouts, ValidatedConfig, units::parse_cidr};
use connduit::{AppState, serve};
use tokio::net::TcpListener;

/// A sink the test can read after the response completes.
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

/// Installs a synchronous JSON subscriber once for the whole test binary.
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

fn config(trusted: &[&str]) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        tls: None,
        trusted_proxies: trusted
            .iter()
            .map(|cidr| parse_cidr(cidr).expect("the test CIDR parses"))
            .collect(),
        upstreams: Vec::new(),
        routes: Vec::new(),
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

fn response_id(response: &reqwest::Response) -> String {
    response
        .headers()
        .get("x-request-id")
        .expect("every response carries the header")
        .to_str()
        .expect("the header is visible ASCII")
        .to_owned()
}

fn logged(capture: &Capture, id: &str) -> bool {
    capture
        .contents()
        .lines()
        .any(|line| line.contains(&format!("\"request_id\":\"{id}\"")))
}

#[tokio::test]
async fn every_response_carries_a_generated_request_id_that_the_log_repeats() {
    let capture = capture();
    let address = start(config(&[])).await;

    let response = client()
        .get(format!("http://{address}/anything"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 404, "no routes are configured");
    let id = response_id(&response);
    assert!(!id.is_empty());
    assert!(
        logged(&capture, &id),
        "the log must repeat the response ID {id}"
    );
}

#[tokio::test]
async fn an_untrusted_inbound_id_is_replaced() {
    let address = start(config(&[])).await;

    let response = client()
        .get(format!("http://{address}/"))
        .header("x-request-id", "attacker")
        .send()
        .await
        .expect("the gateway answers");

    let id = response_id(&response);
    assert_ne!(id, "attacker", "an untrusted client must not choose its ID");
    assert!(!id.is_empty());
}

#[tokio::test]
async fn a_trusted_inbound_id_is_preserved_and_logged() {
    let capture = capture();
    let address = start(config(&["127.0.0.1/32"])).await;

    let response = client()
        .get(format!("http://{address}/"))
        .header("x-request-id", "client-42")
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response_id(&response), "client-42");
    assert!(logged(&capture, "client-42"));
}

#[tokio::test]
async fn an_invalid_trusted_id_is_replaced() {
    let address = start(config(&["127.0.0.1/32"])).await;

    let long = "a".repeat(129);

    for value in ["bad id", "semi;colon", long.as_str()] {
        let response = client()
            .get(format!("http://{address}/"))
            .header("x-request-id", value)
            .send()
            .await
            .expect("the gateway answers");

        assert_ne!(
            response_id(&response),
            value,
            "a malformed ID must not be reused"
        );
    }
}
