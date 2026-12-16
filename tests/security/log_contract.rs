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
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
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
        "\"upstream_target\"",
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

/// `bytes_in` is produced in one place only: the body limiter adds every byte
/// it passes on to the upstream. The field's presence is already asserted
/// above, but nothing asserts the count, so a limiter that forwarded the body
/// and counted none of it would still look correct to an operator reading the
/// event.
#[tokio::test]
async fn the_request_event_counts_the_body_bytes_that_were_forwarded() {
    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let mut config = config(&upstream.url());
    config.routes[0].methods.push(Method::POST);
    let address = start(config).await;

    let body = "0123456789abc";
    let response = client()
        .post(format!("http://{address}/api/users"))
        .body(body)
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);

    let line = event_for(&capture, &response).await;
    assert!(
        line.contains(&format!("\"bytes_in\":{}", body.len())),
        "the event must report bytes_in={}, the body the gateway forwarded, got: {line}",
        body.len()
    );
}

/// The `request completed` line for the response's request ID.
async fn event_for(capture: &Capture, response: &reqwest::Response) -> String {
    event_for_id(capture, &request_id_of(response)).await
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

/// A failed forward is the line an operator reads to find the broken
/// upstream, so it must name it -- and, with more than one target behind that
/// upstream, which target broke. The target is recorded when selection makes
/// it, before the request is dispatched, which is what makes it present on a
/// forward that never reached its target at all.
#[tokio::test]
async fn a_refused_connection_names_its_upstream() {
    let capture = capture();
    // Bound and released: nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind a probe port")
        .local_addr()
        .expect("read the address");
    let address = start(config(&format!("http://{closed}"))).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert!(
        matches!(response.status().as_u16(), 502 | 504),
        "got {}",
        response.status()
    );
    let line = event_for(&capture, &response).await;
    assert!(line.contains("\"upstream_id\":\"users\""), "got: {line}");
    assert!(line.contains("\"route_id\":\"users-api\""), "got: {line}");
    assert!(
        line.contains(&format!("\"upstream_target\":\"http://{closed}/\"")),
        "got: {line}"
    );
}

#[tokio::test]
async fn a_response_header_timeout_names_its_upstream() {
    let capture = capture();
    let upstream = MockUpstream::builder()
        .body("late")
        .delay_headers(Duration::from_secs(3))
        .start();
    let mut config = config(&upstream.url());
    config.timeouts.upstream_ttfb = Duration::from_millis(200);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(connduit::serve(listener, AppState::new(config, client())));

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 504);
    let line = event_for(&capture, &response).await;
    assert!(
        line.contains("\"outcome\":\"upstream_timeout\""),
        "got: {line}"
    );
    assert!(line.contains("\"upstream_id\":\"users\""), "got: {line}");
}

#[tokio::test]
async fn a_capacity_rejection_names_its_upstream() {
    let capture = capture();
    let upstream = MockUpstream::builder()
        .body("slow")
        .delay_headers(Duration::from_millis(600))
        .connections(2)
        .start();
    let mut config = config(&upstream.url());
    config.upstreams[0].max_in_flight = Some(1);
    let address = start(config).await;

    let first = tokio::spawn(client().get(format!("http://{address}/api/users")).send());
    // The second request arrives while the first holds the only permit.
    let deadline = Instant::now() + Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(Instant::now() < deadline, "the first request never arrived");
        tokio::task::yield_now().await;
    }
    let second = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(second.status(), 503);
    let line = event_for(&capture, &second).await;
    assert!(
        line.contains("\"outcome\":\"capacity_exceeded\""),
        "got: {line}"
    );
    assert!(line.contains("\"upstream_id\":\"users\""), "got: {line}");
    let _ = first.await;
}

/// No route, no upstream: the field stays `-`.
/// Regression for #311: a client that leaves while the gateway waits for the
/// upstream used to leave no line at all, although the request was counted.
#[tokio::test]
async fn a_client_that_leaves_before_the_answer_is_logged_as_499() {
    use tokio::io::AsyncWriteExt;

    let capture = capture();
    let upstream = MockUpstream::builder()
        .body("late")
        .delay_headers(Duration::from_secs(5))
        .start();
    let address = start(config(&upstream.url())).await;

    let mut socket = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to the gateway");
    socket
        .write_all(b"GET /api/users HTTP/1.1\r\nHost: gateway\r\n\r\n")
        .await
        .expect("send the request");

    // Leave once the gateway is waiting on the upstream.
    let deadline = Instant::now() + Duration::from_secs(5);
    while upstream.connections() == 0 {
        assert!(Instant::now() < deadline, "the request never went upstream");
        tokio::task::yield_now().await;
    }
    drop(socket);

    let needle = "\"status\":499";
    let line = loop {
        if let Some(line) = capture
            .contents()
            .lines()
            .find(|line| line.contains(needle))
        {
            break line.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "an unanswered request must still be logged"
        );
        tokio::task::yield_now().await;
    };

    assert!(line.contains("\"outcome\":\"client_abort\""), "got: {line}");
    assert!(line.contains("\"route_id\":\"users-api\""), "got: {line}");
    assert!(line.contains("\"upstream_id\":\"users\""), "got: {line}");
    assert!(line.contains("\"bytes_out\":0"), "got: {line}");
}

/// A request that never routed names neither an upstream nor a target.
///
/// `-` rather than an absent key or an empty string: the field is on every
/// line, so an operator's query does not have to treat "no target" as a
/// missing field, which is how `route_id` and `upstream_id` already behave.
#[tokio::test]
async fn an_unmatched_request_names_no_upstream() {
    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let response = client()
        .get(format!("http://{address}/elsewhere"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 404);
    let line = event_for(&capture, &response).await;
    assert!(line.contains("\"upstream_id\":\"-\""), "got: {line}");
    assert!(line.contains("\"upstream_target\":\"-\""), "got: {line}");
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

/// A path segment is as sensitive as a query value: it carries account numbers,
/// invoice identifiers, and single-use tokens. The access event names the route
/// instead, which is the bounded label, so no part of the path may appear.
#[tokio::test]
async fn the_request_event_never_carries_the_request_path() {
    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    // A segment that belongs to this test alone, so the absence assertion is
    // about this request and cannot be satisfied by another test's line.
    let response = client()
        .get(format!("http://{address}/api/users/PATHSECRET"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let id = request_id_of(&response);
    // A forwarded request is logged when its body ends, so the body is read
    // first: an absence proves nothing until the line exists.
    let _ = response.bytes().await.expect("the body arrives");
    let line = event_for_id(&capture, &id).await;

    assert!(line.contains("\"outcome\":\"forwarded\""), "got: {line}");
    assert!(line.contains("\"route_id\":\"users-api\""), "got: {line}");
    assert!(
        !capture.contents().contains("PATHSECRET"),
        "a request path reached the log"
    );
}

#[tokio::test]
async fn the_startup_event_has_the_operator_fields() {
    let capture = capture();

    let public = support::free_address();
    let admin = support::free_address();

    let path = std::env::temp_dir().join(format!("connduit-log-{}.toml", std::process::id()));
    std::fs::write(&path, config_toml(public, admin)).expect("write the temporary config");

    let run_path = path.clone();
    let mut server = tokio::spawn(async move { connduit::run(&run_path).await });

    // The startup line is synchronous; poll the capture rather than guess.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture
        .contents()
        .lines()
        .any(|line| line.contains("\"message\":\"listening\""))
    {
        // Before #420 this loop could only time out, so a port taken from
        // under the test -- certain when something held the hardcoded 18081 --
        // reported "the startup event never appeared" and sent the reader
        // port-hunting with `netstat`. `run` returning first means start-up
        // failed, and `StartupError::Bind` already names the address.
        if server.is_finished() {
            let outcome = (&mut server).await.expect("the gateway task did not panic");
            let _ = std::fs::remove_file(&path);
            match outcome {
                Err(error) => panic!("the gateway did not start: {error}"),
                Ok(()) => panic!("the gateway returned before it logged that it was listening"),
            }
        }

        assert!(
            Instant::now() < deadline,
            "the startup event never appeared within 5s; \
             the gateway was still running, on {public} and {admin}"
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
///
/// Both addresses are passed in rather than fixed: ports `18081` and `18082`
/// were hardcoded here, and a benchmark harness holding them failed this test
/// twice in one day with nothing but "the startup event never appeared"
/// (#420). `support::free_address` explains the window that replaces it.
fn config_toml(public: SocketAddr, admin: SocketAddr) -> String {
    format!(
        r#"version = 2

[[listeners]]
name = "public"
address = "{public}"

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
address = "{admin}"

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
    )
}

/// A refused transfer coding is the gateway's answer, not the HTTP layer's.
///
/// ADR-0020 separates two cases and this pins the second. A list that does not
/// end in `chunked` is refused by Hyper before the handler ever runs, and #372
/// pinned that one by its connection lifecycle. A list that *does* end in
/// `chunked` while carrying an unsupported coding is parsed by Hyper and
/// reaches the gateway, which refuses it at `src/lib.rs:824`.
///
/// The access-log record is the discriminator, because Hyper does not write
/// connduit's access log: a record at all means the gateway answered. That it
/// carries no route shows the refusal happens before routing, even though the
/// path would have matched `users-api`.
///
/// The record is found by the request id from the response rather than by
/// position, because every test in this binary shares one capture and they run
/// in parallel.
///
/// The ordering claim was checked by removing the gateway's check: the same
/// request then reaches routing and is answered `405`, because `users-api`
/// allows only `GET`. So the `400` and the absent route are the framing check
/// running first, not the path failing to match.
#[tokio::test]
async fn a_refused_transfer_coding_is_logged_by_the_gateway_without_a_route() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let capture = capture();
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url())).await;

    let mut socket = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to the gateway");
    socket
        .write_all(
            b"POST /api/users HTTP/1.1\r\nHost: probe.test\r\n\
              Transfer-Encoding: gzip, chunked\r\n\r\n",
        )
        .await
        .expect("write the request");

    let mut buffer = vec![0u8; 2048];
    let read = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut buffer))
        .await
        .expect("the gateway answers within the timeout")
        .expect("the response reads");
    let head = String::from_utf8_lossy(&buffer[..read]).to_string();

    assert!(
        head.starts_with("HTTP/1.1 400 "),
        "an unsupported coding is refused with 400; got: {head}"
    );

    let id = head
        .lines()
        .find_map(|line| line.strip_prefix("x-request-id: "))
        .expect("the refusal carries a request id")
        .trim()
        .to_owned();

    // The record is written as the exchange ends, so wait for it rather than
    // sleeping a fixed amount and hoping.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let record = loop {
        let contents = capture.contents();
        if let Some(line) = contents.lines().find(|line| line.contains(&id)) {
            break line.to_owned();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the gateway logged no access record for {id}, which would mean the \
             HTTP layer answered instead"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    assert!(
        record.contains(r#""outcome":"bad_request""#),
        "the refusal is recorded as bad_request; got: {record}"
    );
    assert!(
        record.contains(r#""status":400"#),
        "the recorded status is the one sent; got: {record}"
    );
    // `/api/users` matches the `users-api` prefix route, so an empty route here
    // is evidence the framing check runs before routing, not that the path
    // failed to match.
    assert!(
        record.contains(r#""route_id":"-""#),
        "a framing refusal is answered before routing, so it carries no route; got: {record}"
    );
}
