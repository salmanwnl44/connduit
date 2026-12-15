//! The access event's measured fields: the timings, and the chosen target.
//!
//! What these fields have in common is that they are only as good as their
//! values. A field whose value never changes is emitted, covered, and useless,
//! so every assertion here reads the value out of the line as an operator's
//! log pipeline would.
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

/// Two addresses nothing can answer on, for the fail-over tests.
///
/// Both are in the privileged range, so no test can bind them and none can be
/// handed one by the operating system. Binding an ephemeral port and dropping
/// the listener does not reserve it, which is why `tests/failover_tests.rs` and
/// `tests/retry_tests.rs` use this form too.
const REFUSED: &str = "http://127.0.0.1:1/";
const ALSO_REFUSED: &str = "http://127.0.0.1:2/";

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
    config_with(&[upstream.to_owned()])
}

/// One upstream with every URL in `targets`, behind the `/api` route.
fn config_with(targets: &[String]) -> ValidatedConfig {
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
            targets: targets
                .iter()
                .map(|target| ValidatedTarget {
                    url: url::Url::parse(target).expect("the test URL parses"),
                    ca: None,
                })
                .collect(),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET, Method::HEAD],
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

/// One string field of an event, as the operator's log pipeline would read it.
fn text_field(line: &str, field: &str) -> String {
    let value: serde_json::Value =
        serde_json::from_str(line).unwrap_or_else(|error| panic!("line is not JSON ({error})"));

    value
        .get("fields")
        .and_then(|fields| fields.get(field))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("{field} must be a string in: {line}"))
        .to_owned()
}

/// Sends one `GET /api/users`, reads its body, and returns its access event.
async fn forwarded_event(capture: &Capture, address: SocketAddr) -> String {
    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let id = request_id_of(&response);
    // A forwarded exchange is final when its body ends.
    let _ = response.bytes().await.expect("the body arrives");

    event_for_id(capture, &id).await
}

/// With two targets in rotation, two requests must name *different* targets.
///
/// Presence is not the property. A field hardcoded to the first target, or one
/// that reported the upstream's whole target list, would satisfy "the event
/// carries the chosen target" and would answer none of the questions rotation
/// creates -- the first of which is whether errors come from one target or all
/// of them. So this asserts the sequence, in the order rotation hands the
/// targets out, which is the same standard `tests/selection_tests.rs` applies
/// to selection itself.
#[tokio::test]
async fn consecutive_requests_name_the_target_that_served_each_one() {
    let capture = capture();
    let first = MockUpstream::builder().body("first").start();
    let second = MockUpstream::builder().body("second").start();
    let targets = [first.url(), second.url()];
    let address = start(config_with(&targets)).await;

    let first_line = forwarded_event(&capture, address).await;
    let second_line = forwarded_event(&capture, address).await;
    let logged = [
        text_field(&first_line, "upstream_target"),
        text_field(&second_line, "upstream_target"),
    ];

    assert_ne!(
        logged[0], logged[1],
        "two requests over two targets must name two targets, got {logged:?}"
    );
    // The URLs are compared as the gateway holds them: parsing normalizes an
    // origin to a trailing slash, which the mock's address does not carry.
    let expected: Vec<String> = targets
        .iter()
        .map(|target| {
            url::Url::parse(target)
                .expect("the test URL parses")
                .to_string()
        })
        .collect();
    assert_eq!(
        logged.to_vec(),
        expected,
        "the events must name the targets in rotation order"
    );
    // Both backends served exactly one request, so the log is not just
    // internally consistent -- it matches which backend actually answered.
    assert_eq!(first.requests().len(), 1, "the first target served one");
    assert_eq!(second.requests().len(), 1, "the second target served one");
}

/// A request that failed over names the target that **served** it.
///
/// The field is recorded before each attempt and overwritten, not once before
/// the first. #411 recorded it before dispatch so a forward that fails still
/// names the target it failed on; under fail-over (ADR-0022) keeping that
/// intent means re-recording per attempt. Recorded once, this line would name
/// the target that refused the connection while a different target answered
/// `200` -- an operator reading it would chase a backend that never saw the
/// request.
#[tokio::test]
async fn a_request_that_failed_over_names_the_target_that_served_it() {
    let capture = capture();
    let healthy = MockUpstream::builder().body("second").start();
    let healthy_url = url::Url::parse(&healthy.url())
        .expect("the mock URL parses")
        .to_string();
    // Target 1 is refused outright, so the request moves to target 2. Port 1 is
    // privileged: no test can bind it, and none can be handed it, which is the
    // convention `tests/failover_tests.rs` and `tests/retry_tests.rs` use for
    // an address nothing answers on.
    let address = start(config_with(&[REFUSED.to_owned(), healthy_url.clone()])).await;

    let line = forwarded_event(&capture, address).await;

    assert_eq!(
        text_field(&line, "upstream_target"),
        healthy_url,
        "the event must name the target that answered, not the one that refused"
    );
    assert_eq!(
        text_field(&line, "outcome"),
        "forwarded_after_retry",
        "the fail-over spends the one retry, so the outcome records it"
    );
    assert_eq!(healthy.requests().len(), 1, "the second target served one");
}

/// A request that exhausts its attempts names the **last** target that failed.
///
/// The other half of recording per attempt: both targets refuse, nothing
/// serves the request, and the target the `502` belongs to is the second one --
/// the attempt whose failure became the answer. ADR-0022 fixes the reported
/// class as the second attempt's, so the reported target has to agree with it.
#[tokio::test]
async fn a_request_that_ran_out_of_targets_names_the_last_one_it_tried() {
    let capture = capture();
    let address = start(config_with(&[REFUSED.to_owned(), ALSO_REFUSED.to_owned()])).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 502);
    let id = request_id_of(&response);
    let _ = response.bytes().await.expect("the error body arrives");
    let line = event_for_id(&capture, &id).await;

    assert_eq!(
        text_field(&line, "outcome"),
        "upstream_connect",
        "both attempts failed to connect"
    );
    assert_eq!(
        text_field(&line, "upstream_target"),
        url::Url::parse(ALSO_REFUSED)
            .expect("the test URL parses")
            .to_string(),
        "the event must name the target the answered failure came from"
    );
}

/// The target is a log field and no counter's label.
///
/// The mistake this guards against is the natural one: the outcome counters
/// exist, a target looks like another dimension of them, and labelling by
/// target makes `/stats` grow with the configuration. `Outcome::ALL` is a
/// fixed array, so the only way to add a per-target series is to change the
/// shape of the snapshot -- which this asserts has not happened after requests
/// have gone to two different targets.
#[tokio::test]
async fn serving_two_targets_adds_no_counter_series() {
    let capture = capture();
    let first = MockUpstream::builder().body("first").start();
    let second = MockUpstream::builder().body("second").start();
    let targets = [first.url(), second.url()];
    let state = AppState::new(config_with(&targets), client());
    let observer = state.clone();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(connduit::serve(listener, state));

    let first_line = forwarded_event(&capture, address).await;
    let second_line = forwarded_event(&capture, address).await;
    assert_ne!(
        text_field(&first_line, "upstream_target"),
        text_field(&second_line, "upstream_target"),
        "the two requests must have gone to different targets for this to mean anything"
    );

    let snapshot = observer.counters().snapshot();
    assert_eq!(
        snapshot.outcomes.len(),
        connduit::telemetry::counters::Outcome::ALL.len(),
        "the outcome list is the whole of the counters' cardinality"
    );
    let serialized = serde_json::to_string(&snapshot).expect("the snapshot serializes");
    for target in &targets {
        assert!(
            !serialized.contains(target.as_str()),
            "a target reached the counters: {serialized}"
        );
    }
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

/// A `HEAD` response carries no body, so the exchange is complete without one:
/// the event must say `forwarded`, not `client_abort`.
///
/// `body_expected` is `false` for `HEAD` because the HTTP layer drops such a
/// body without reading it, and `RecordedStream`'s `complete` is what reads
/// that flag. Dropping the `HEAD` term from it passed all 550 tests: a request
/// answered exactly as RFC 9110 requires would be reported as a client that
/// left. `src/telemetry/access.rs` holds the rule itself, in
/// `a_body_that_is_never_read_for_head_is_complete`; nothing held the value
/// reaching the exchange from `forward`, because until this test the suite had
/// no end-to-end `HEAD` at all.
///
/// The upstream declares a length and sends a body. That is deliberate: a
/// `HEAD` whose upstream declared `content-length: 0` would be complete by
/// byte count as well, and would not distinguish the two.
#[tokio::test]
async fn a_head_request_is_logged_as_forwarded() {
    let capture = capture();
    let upstream = MockUpstream::builder()
        .body("a body no HEAD response may carry")
        .start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .head(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let id = request_id_of(&response);
    assert!(
        response
            .bytes()
            .await
            .expect("a HEAD response body resolves")
            .is_empty(),
        "a HEAD response carries no body"
    );

    let line = event_for_id(&capture, &id).await;

    assert_eq!(
        text_field(&line, "outcome"),
        "forwarded",
        "a HEAD answered in full is not a client that left"
    );
}
