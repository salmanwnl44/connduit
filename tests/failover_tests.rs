//! Cross-target fail-over on connect failures (ADR-0022).
//!
//! The ADR permits exactly one extra attempt, on a different target, for a
//! request that ADR-0012 and ADR-0017 already allow to be retried. Every test
//! here pins one edge of that permission, because the mistake the ADR was
//! written to prevent is widening fail-over to failures that happened *after*
//! the upstream received the request head.
//!
//! Both halves of "the connection was never established" fail over: a refusal
//! and a connect timeout. The timeout half is the commoner outage — a dead host
//! or a firewall dropping `SYN`s — so it has tests of its own.
//!
//! The boundary case is [`a_target_that_accepts_then_stalls_is_not_failed_over`]:
//! a target that accepts the connection and never answers consumes
//! `timeouts.upstream_ttfb` and returns `504`. It is not failed over, because a
//! target that accepted the connection may already have acted on the request.
//!
//! Nothing here touches the public internet, and nothing here sleeps. The tests
//! that need a deadline to expire inject a short one — `upstream_ttfb` for the
//! stall, `upstream_connect` for the connect timeouts — and the unreachable
//! target is a loopback listener whose accept queue is full, not an address
//! somewhere off this machine.

mod support;

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::serve;
use http::Method;
use support::MockUpstream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Two addresses nothing in this suite can answer on.
///
/// Both are in the privileged range, so no test can bind them and no test can
/// be handed one by the operating system. Binding an ephemeral port and
/// dropping the listener does not reserve the port -- another test may be given
/// the same one and answer on it -- which is why `tests/retry_tests.rs` uses
/// this form too.
const REFUSED: &str = "http://127.0.0.1:1/";
const ALSO_REFUSED: &str = "http://127.0.0.1:2/";

/// The connect deadline injected for the connect-timeout tests.
///
/// Three orders of magnitude above a loopback connect that succeeds, so the
/// healthy target in [`a_connect_timeout_moves_the_request_to_the_next_target`]
/// is never at risk of tripping it, and short enough that two of them do not
/// make the suite slow.
const CONNECT_DEADLINE: Duration = Duration::from_millis(250);

/// The most pending connections [`unreachable_target`] will open before giving
/// up on saturating the accept queue.
///
/// `std` listens with a backlog of 128, so saturation is reached well inside
/// this. The cap exists so a platform that never saturates fails the test
/// loudly instead of quietly testing a target that answers.
const FILL_LIMIT: usize = 1024;

/// How long [`unreachable_target`] waits for one filling connection before
/// deciding the accept queue is full. A loopback connect that is going to
/// complete does so in well under a millisecond.
const FILL_PATIENCE: Duration = Duration::from_millis(250);

/// A loopback target whose connects hang rather than being refused or answered.
///
/// This is the shape of the outage ADR-0022 cares most about: a host that says
/// nothing at all, so the connect runs out of time. It is produced without
/// leaving the machine, by filling the accept queue of a listener that never
/// calls `accept`. Once the queue is full the kernel drops further `SYN`s, and
/// a connect to the port neither completes nor fails — which is exactly a
/// firewalled or dead host as the client sees it.
///
/// The alternative — pointing a target at a reserved address such as
/// `192.0.2.1` and relying on a router to drop the packets — was measured and
/// rejected: it depends on the machine having a default route (`240.0.0.1`
/// returned "network unreachable" immediately here, in 0.2 ms) so it would be
/// an environment-dependent test, and it sends packets off the box.
///
/// The listener and the pending connections are held in the returned value and
/// must stay alive for as long as the target must stay unreachable.
struct Unreachable {
    address: SocketAddr,
    _listener: TcpListener,
    _pending: Vec<tokio::net::TcpStream>,
}

impl Unreachable {
    fn url(&self) -> String {
        format!("http://{}/", self.address)
    }
}

async fn unreachable_target() -> Unreachable {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");
    let mut pending = Vec::new();

    // Connect until one no longer completes promptly: that is the point the
    // queue is full. Adaptive rather than hard-coded, because the effective
    // backlog is the platform's business, not this test's.
    while pending.len() < FILL_LIMIT {
        match tokio::time::timeout(FILL_PATIENCE, tokio::net::TcpStream::connect(address)).await {
            Ok(Ok(socket)) => pending.push(socket),
            _ => break,
        }
    }

    assert!(
        pending.len() < FILL_LIMIT,
        "the accept queue never saturated after {FILL_LIMIT} connections, so \
         this target would answer instead of hanging and every assertion \
         about a connect timeout below would be meaningless"
    );

    Unreachable {
        address,
        _listener: listener,
        _pending: pending,
    }
}

/// A client built the way the gateway builds its own.
///
/// `reqwest::Client::new()` panics here: the crate pulls reqwest in with manual
/// roots and no crypto provider (ADR-0019), so the provider has to come from
/// the gateway's builder.
fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

/// The gateway's client with an injected connect deadline, the way the binary
/// builds it from `timeouts.upstream_connect`.
fn client_connecting_within(deadline: Duration) -> reqwest::Client {
    connduit::forwarding::build_client_with_connect_timeout(deadline)
        .expect("the test client builds")
}

/// The order in which backends served requests, shared by every backend in a
/// test so one log carries the whole sequence.
type ServedBy = Arc<Mutex<Vec<&'static str>>>;

fn log_of(served: &ServedBy) -> Vec<&'static str> {
    served.lock().expect("the log is not poisoned").clone()
}

/// Reads one request head from `socket`, or returns `false` if the peer went
/// away first.
async fn read_head(socket: &mut tokio::net::TcpStream, raw: &mut Vec<u8>) -> bool {
    let mut buffer = [0u8; 1024];

    loop {
        let Ok(read) = socket.read(&mut buffer).await else {
            return false;
        };
        if read == 0 {
            return false;
        }
        raw.extend_from_slice(&buffer[..read]);

        // Only bodyless requests and small bodies are sent here, so the end of
        // the head is close enough to the end of the request.
        if raw.windows(4).any(|window| window == b"\r\n\r\n") {
            return true;
        }
    }
}

/// Starts a backend that logs its own name for every request and answers `200`
/// with its name as the body.
async fn backend(name: &'static str, served: ServedBy) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let served = Arc::clone(&served);

            // One task per connection: the proxy keeps connections alive and
            // may send a second request on one it already holds.
            tokio::spawn(async move {
                let mut raw = Vec::new();

                while read_head(&mut socket, &mut raw).await {
                    served.lock().expect("the log is not poisoned").push(name);

                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{name}",
                        name.len()
                    );
                    if socket.write_all(response.as_bytes()).await.is_err() {
                        return;
                    }
                    raw.clear();
                }
            });
        }
    });

    address
}

/// Starts a backend whose first connection is closed before it reads anything,
/// and which answers normally on every connection after that.
///
/// This is the observable shape of a stale pooled connection, and the one case
/// ADR-0012 retries. It is here to pin that ADR-0022 did not absorb it: the
/// stale retry goes back to the *same* target.
async fn flaky_then_healthy(name: &'static str, served: ServedBy) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    tokio::spawn(async move {
        let mut accepted = 0usize;

        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            accepted += 1;

            if accepted == 1 {
                // Close without reading: the request is written into a reset.
                drop(socket);
                continue;
            }

            let served = Arc::clone(&served);
            tokio::spawn(async move {
                let mut raw = Vec::new();

                while read_head(&mut socket, &mut raw).await {
                    served.lock().expect("the log is not poisoned").push(name);

                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{name}",
                        name.len()
                    );
                    if socket.write_all(response.as_bytes()).await.is_err() {
                        return;
                    }
                    raw.clear();
                }
            });
        }
    });

    address
}

/// One upstream whose targets are `urls`, behind a route at `/api`.
fn config_with(urls: &[String]) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        // `AppState` takes the connect deadline from the client it is given,
        // not from here, but a configuration that named a different one would
        // misdescribe the tests that inject `CONNECT_DEADLINE`.
        timeouts: Timeouts {
            upstream_connect: CONNECT_DEADLINE,
            ..Timeouts::default()
        },
        admin_address: "127.0.0.1:9903"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        trusted_proxies: Vec::new(),
        tls: None,
        upstreams: vec![ValidatedUpstream {
            id: "pool".to_owned(),
            targets: urls
                .iter()
                .map(|url| ValidatedTarget {
                    url: url::Url::parse(url).expect("a target URL"),
                    ca: None,
                })
                .collect(),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "pool-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET, Method::POST, Method::PUT],
            upstream: "pool".to_owned(),
        }],
    }
}

/// A target URL for a live backend.
fn url_of(address: SocketAddr) -> String {
    format!("http://{address}/")
}

/// Starts the proxy over `urls` and returns its address and a handle on its
/// state, so a test can read the retry counter the gateway actually bumped.
async fn start(state: AppState) -> (SocketAddr, AppState) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the proxy address");
    let observer = state.clone();
    tokio::spawn(serve(listener, state));

    (address, observer)
}

async fn start_over(urls: &[String]) -> (SocketAddr, AppState) {
    start(AppState::new(config_with(urls), client())).await
}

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
///
/// Synchronous, so the access event is already in the sink when the exchange
/// that produced it has ended.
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

/// The `outcome` of the access event for one request ID.
///
/// Scoped to an ID because the capture is shared by the whole binary, and
/// another test's line must never satisfy an assertion here.
async fn outcome_for(capture: &Capture, id: &str) -> String {
    let needle = format!("\"request_id\":\"{id}\"");
    let deadline = Instant::now() + Duration::from_secs(5);

    loop {
        if let Some(line) = capture
            .contents()
            .lines()
            .find(|line| line.contains(&needle))
        {
            let value: serde_json::Value = serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("line is not JSON ({error}): {line}"));

            return value
                .get("fields")
                .and_then(|fields| fields.get("outcome"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("outcome must be a string in: {line}"))
                .to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "the request event for {id} never appeared"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_connect_failure_moves_the_request_to_the_next_target() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let healthy = backend("healthy", Arc::clone(&served)).await;
    // The refusing target is first, so rotation hands it to the first request.
    let (address, state) = start_over(&[REFUSED.to_owned(), url_of(healthy)]).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200, "the second target answered");
    assert_eq!(
        response.text().await.expect("a body"),
        "healthy",
        "the body must come from the target that accepted the connection"
    );
    assert_eq!(
        log_of(&served),
        vec!["healthy"],
        "the surviving target served the request exactly once"
    );
    assert_eq!(
        state.upstream().retries(),
        1,
        "the fail-over spends exactly one attempt"
    );
    assert_eq!(state.counters().snapshot().retries_total, 1);
}

/// A target that says nothing at all is the commonest form of "down": a dead
/// host, or a firewall dropping `SYN`s. The connect runs out of time rather than
/// being refused, and ADR-0022 fails that over too.
#[tokio::test]
async fn a_connect_timeout_moves_the_request_to_the_next_target() {
    let capture = capture();
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let unreachable = unreachable_target().await;
    let healthy = backend("healthy", Arc::clone(&served)).await;
    // The unreachable target is first, so rotation hands it to this request.
    let state = AppState::new(
        config_with(&[unreachable.url(), url_of(healthy)]),
        client_connecting_within(CONNECT_DEADLINE),
    );
    let (address, state) = start(state).await;

    let before = Instant::now();
    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    let id = request_id_of(&response);

    assert_eq!(response.status(), 200, "the second target answered");
    assert_eq!(
        response.text().await.expect("a body"),
        "healthy",
        "the body must come from the reachable target"
    );
    // The distinguishing assertion. A refusal would have failed over too, and
    // would have answered in microseconds; only a connect that ran out of time
    // can have taken the whole deadline. Without this the test would pass on
    // the pre-widening code if the target were merely refusing.
    assert!(
        before.elapsed() >= CONNECT_DEADLINE,
        "the first attempt must have spent the whole connect deadline, which \
         is what makes this a connect timeout rather than a refusal; took {:?}",
        before.elapsed()
    );
    assert_eq!(
        outcome_for(&capture, &id).await,
        "forwarded_after_retry",
        "the fail-over is the one retry the request is allowed"
    );
    assert_eq!(
        log_of(&served),
        vec!["healthy"],
        "the reachable target served the request exactly once"
    );
    assert_eq!(
        state.upstream().retries(),
        1,
        "the fail-over spends exactly one attempt"
    );
    assert_eq!(state.counters().snapshot().retries_total, 1);
}

/// Two silent targets do not buy two retries. The budget is one attempt,
/// whichever connect failure spends it, so the second timeout is answered
/// rather than tried a third time.
#[tokio::test]
async fn both_targets_timing_out_on_connect_spend_one_retry() {
    let capture = capture();
    let first = unreachable_target().await;
    let second = unreachable_target().await;
    let state = AppState::new(
        config_with(&[first.url(), second.url()]),
        client_connecting_within(CONNECT_DEADLINE),
    );
    let (address, state) = start(state).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    let id = request_id_of(&response);

    assert_eq!(
        response.status(),
        504,
        "a connect timeout is a timeout, so the answer is 504 and not 502"
    );
    assert_eq!(outcome_for(&capture, &id).await, "upstream_connect_timeout");
    assert_eq!(
        state.upstream().retries(),
        1,
        "one fail-over, not one per target: the status alone would be 504 \
         either way, so the budget is only observable here"
    );
    assert_eq!(state.counters().snapshot().retries_total, 1);
}

/// The boundary ADR-0022 draws.
///
/// A target that accepts the connection and then never answers is **not**
/// failed over. It consumes the response-header deadline and answers `504`,
/// because it has the request head and may already have acted on it. Widening
/// fail-over to this case is the mistake the ADR exists to prevent, and it
/// would reintroduce the hazard ADR-0017 was written to avoid.
#[tokio::test]
async fn a_target_that_accepts_then_stalls_is_not_failed_over() {
    let capture = capture();
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    // The mock's `stall` accepts the connection, reads the request, and never
    // answers. It sleeps on its own thread, which is its documented fault mode
    // rather than a sleep in the test.
    let stalling = MockUpstream::builder().stall().start();
    let healthy = backend("healthy", Arc::clone(&served)).await;
    let state = AppState::with_header_timeout(
        config_with(&[stalling.url(), url_of(healthy)]),
        client(),
        Duration::from_millis(100),
    );
    let (address, state) = start(state).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    let id = request_id_of(&response);

    assert_eq!(
        response.status(),
        504,
        "a stalled target answers 504, it does not move the request"
    );
    assert_eq!(
        outcome_for(&capture, &id).await,
        "upstream_timeout",
        "the outcome names the response-header deadline, not a connect failure"
    );
    assert_eq!(
        stalling.requests().len(),
        1,
        "the stalled target received the request head -- which is precisely \
         why it may have acted on it"
    );
    assert_eq!(
        log_of(&served),
        Vec::<&str>::new(),
        "the healthy target must never see a request the stalled one received"
    );
    assert_eq!(
        state.upstream().retries(),
        0,
        "a response-header timeout is not a retryable failure"
    );
}

/// Bodyless, but not idempotent: the upstream may have acted on the head.
#[tokio::test]
async fn a_bodyless_post_is_not_failed_over() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let healthy = backend("healthy", Arc::clone(&served)).await;
    let (address, state) = start_over(&[REFUSED.to_owned(), url_of(healthy)]).await;

    let response = client()
        .post(format!("http://{address}/api/charge"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.status(),
        502,
        "a POST is answered, not moved to another target"
    );
    assert_eq!(
        log_of(&served),
        Vec::<&str>::new(),
        "the second target must not receive a request that cannot be replayed"
    );
    assert_eq!(state.upstream().retries(), 0);
}

/// Idempotent, but carries a body: ADR-0017 and DESIGN section 6.2 forbid
/// replaying it, and a fail-over is a replay.
#[tokio::test]
async fn a_put_with_a_body_is_not_failed_over() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let healthy = backend("healthy", Arc::clone(&served)).await;
    let (address, state) = start_over(&[REFUSED.to_owned(), url_of(healthy)]).await;

    let response = client()
        .put(format!("http://{address}/api/users/7"))
        .body("name=ada")
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.status(),
        502,
        "an upload is answered, not moved to another target"
    );
    assert_eq!(
        log_of(&served),
        Vec::<&str>::new(),
        "the second target must not receive a body the gateway no longer holds"
    );
    assert_eq!(state.upstream().retries(), 0);
}

/// Two targets do not buy two retries. The budget stays at one attempt, so the
/// second refusal is answered rather than tried a third time.
#[tokio::test]
async fn both_targets_refusing_answers_502_upstream_connect() {
    let capture = capture();
    let (address, state) = start_over(&[REFUSED.to_owned(), ALSO_REFUSED.to_owned()]).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");
    let id = request_id_of(&response);

    assert_eq!(response.status(), 502);
    assert_eq!(
        outcome_for(&capture, &id).await,
        "upstream_connect",
        "502 upstream_connect is more specific than no_target, which 0.3.0 \
         cannot reach: nothing here makes a target ineligible"
    );
    assert_eq!(
        state.upstream().retries(),
        1,
        "one fail-over, not one per target"
    );
    assert_eq!(state.counters().snapshot().retries_total, 1);
}

/// ADR-0012's retry and ADR-0022's fail-over are different things, and this is
/// the line between them: a stale pooled connection is retried on the **same**
/// target, not handed to the next one.
///
/// It is also what makes the shared budget observable. The one attempt this
/// request spends is spent here, on the target it started with, so a connect
/// failure on that second attempt would be answered rather than failed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_connection_is_retried_on_the_same_target() {
    let served: ServedBy = Arc::new(Mutex::new(Vec::new()));
    let flaky = flaky_then_healthy("flaky", Arc::clone(&served)).await;
    let other = backend("other", Arc::clone(&served)).await;
    let (address, state) = start_over(&[url_of(flaky), url_of(other)]).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    assert_eq!(
        response.text().await.expect("a body"),
        "flaky",
        "the stale retry must reach the target the request started with"
    );
    assert_eq!(
        log_of(&served),
        vec!["flaky"],
        "the second target must not be drawn into a same-target retry"
    );
    assert_eq!(state.upstream().retries(), 1, "one attempt, not two");
}

/// One target has nowhere to fail over to, so the gateway answers exactly as it
/// did before ADR-0022. This is the regression guard for
/// `tests/retry_tests.rs::a_refused_connection_is_not_retried`, stated here as
/// the fail-over rule rather than the retry rule.
#[tokio::test]
async fn a_single_refusing_target_spends_no_retry() {
    let (address, state) = start_over(&[REFUSED.to_owned()]).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 502);
    assert_eq!(
        state.upstream().retries(),
        0,
        "there is no other target, so there is nothing to try"
    );
}
