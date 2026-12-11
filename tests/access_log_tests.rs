//! The access event's timing fields.
//!
//! `duration_ms` and `upstream_ttfb_ms` are the only numbers in the event that
//! say how long anything took, and until this file nothing in the suite read
//! their values: emitting the field satisfies line coverage whatever it holds.
//! A conversion that returned a constant would therefore leave
//! `src/telemetry/access.rs` fully covered while the gateway-overhead SLO in
//! `docs/engineering/OBSERVABILITY.md` section 6 stayed permanently green and
//! question 4 of its section 10 — gateway or upstream? — became unanswerable.
//!
//! The subscriber writes synchronously to a captured sink, so a line is already
//! present when the exchange it describes has ended.

mod support;

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

/// The upstream holds its response headers for this long. It sleeps on its own
/// thread, which is the mock's documented fault mode rather than a sleep in the
/// test, and it is the only source of latency the assertions need.
const UPSTREAM_DELAY: Duration = Duration::from_millis(400);

/// The floor the timing fields must clear. Far below [`UPSTREAM_DELAY`], so a
/// loaded machine cannot fail the test, and far above the small constant a
/// broken conversion would report for every request.
const FLOOR_MS: u64 = 50;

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

fn config(upstream: &str) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9902"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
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

/// The correlation ID the gateway put on the response.
fn request_id_of(response: &reqwest::Response) -> String {
    response
        .headers()
        .get("x-request-id")
        .expect("the request id header is present")
        .to_str()
        .expect("the id is visible ASCII")
        .to_owned()
}

/// The `request completed` line for one request ID.
///
/// Every assertion here is scoped to an ID, because the capture is shared by
/// the whole binary and another test's line must never satisfy it.
async fn event_for_id(capture: &Capture, id: &str) -> String {
    let needle = format!("\"request_id\":\"{id}\"");
    let deadline = Instant::now() + Duration::from_secs(5);

    loop {
        if let Some(line) = capture
            .contents()
            .lines()
            .find(|line| line.contains(&needle))
        {
            return line.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "the request event never appeared"
        );
        tokio::task::yield_now().await;
    }
}

/// One numeric field of an event, as the operator's log pipeline would read it.
fn millis_field(line: &str, field: &str) -> u64 {
    let value: serde_json::Value =
        serde_json::from_str(line).unwrap_or_else(|error| panic!("line is not JSON ({error})"));

    value
        .get("fields")
        .and_then(|fields| fields.get(field))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| panic!("{field} must be a number in: {line}"))
}

/// The two timing fields must carry the real elapsed times, not a constant that
/// happens to be present. A slow upstream gives both of them a floor: the
/// gateway cannot have answered in less time than the upstream took to reply.
#[tokio::test]
async fn the_access_event_reports_how_long_the_request_and_the_upstream_took() {
    let capture = capture();
    let upstream = MockUpstream::builder()
        .body("ok")
        .delay_headers(UPSTREAM_DELAY)
        .start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let id = request_id_of(&response);
    // A forwarded exchange is final when its body ends, so the line does not
    // exist until the body has been read.
    let _ = response.bytes().await.expect("the body arrives");
    let line = event_for_id(&capture, &id).await;

    let duration_ms = millis_field(&line, "duration_ms");
    let upstream_ttfb_ms = millis_field(&line, "upstream_ttfb_ms");

    assert!(
        duration_ms >= FLOOR_MS,
        "duration_ms must measure the request, which waited at least \
         {UPSTREAM_DELAY:?} on the upstream, got {duration_ms} in: {line}"
    );
    assert!(
        upstream_ttfb_ms >= FLOOR_MS,
        "upstream_ttfb_ms must measure the wait for response headers, which the \
         upstream held for {UPSTREAM_DELAY:?}, got {upstream_ttfb_ms} in: {line}"
    );
    // The request began before it was dispatched and ended after the headers
    // arrived, so the two fields cannot be the other way round or swapped.
    assert!(
        duration_ms >= upstream_ttfb_ms,
        "the request cannot be shorter than its wait on the upstream, got \
         duration_ms={duration_ms} upstream_ttfb_ms={upstream_ttfb_ms} in: {line}"
    );
}
