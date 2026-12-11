//! The single stale-connection retry, and every case that must not retry.

mod support;

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use tokio::net::TcpListener;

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
            methods: vec![Method::GET, Method::POST, Method::DELETE],
            upstream: "users".to_owned(),
        }],
    }
}

fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

async fn start(config: ValidatedConfig) -> (SocketAddr, AppState) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let state = AppState::new(config, client());
    let observer = state.clone();
    tokio::spawn(async move {
        let _ = connduit::serve(listener, state).await;
    });
    (address, observer)
}

/// A backend whose first connection is closed before reading anything.
///
/// This is the observable shape of a stale pooled connection: the request
/// reaches a socket the peer has already abandoned. Later connections answer
/// normally.
fn flaky_then_healthy(connections: usize) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");

    let handle = std::thread::spawn(move || {
        for index in 0..connections {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };

            if index == 0 {
                // Close without reading: the request is written into a reset.
                continue;
            }

            let mut buffer = [0u8; 4096];
            let _ = socket.read(&mut buffer);
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
            let _ = socket.flush();
        }
    });

    (format!("http://{address}/"), handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_retry_recovers_a_bodyless_request() {
    let (upstream, backend) = flaky_then_healthy(2);
    let (address, state) = start(config(&upstream)).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    assert_eq!(state.upstream().retries(), 1, "exactly one retry");
    assert_eq!(state.counters().snapshot().retries_total, 1);

    let _ = backend.join();
}

/// A backend that receives the whole request, then drops the connection
/// without answering. This is the case that makes a replay unsafe: the
/// upstream has the request and may already have acted on it.
fn receives_then_drops(connections: usize) -> (String, std::thread::JoinHandle<usize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a backend port");
    let address = listener.local_addr().expect("read the backend address");
    listener
        .set_nonblocking(false)
        .expect("the listener stays blocking");

    let handle = std::thread::spawn(move || {
        let mut received = 0;

        for index in 0..connections {
            let Ok((mut socket, _)) = listener.accept() else {
                return received;
            };

            let mut buffer = [0u8; 4096];
            if socket.read(&mut buffer).is_ok_and(|read| read > 0) {
                received += 1;
            }

            if index > 0 {
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
                let _ = socket.flush();
            }
        }

        received
    });

    (format!("http://{address}/"), handle)
}

/// A `POST` without a body must not be replayed: the upstream may already
/// have acted on the first attempt (ADR-0017).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bodyless_post_is_not_replayed() {
    let (upstream, backend) = receives_then_drops(1);
    let (address, state) = start(config(&upstream)).await;

    let response = client()
        .post(format!("http://{address}/api/charge"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.status(),
        502,
        "the failure is reported, not hidden"
    );
    assert_eq!(state.upstream().retries(), 0);
    assert_eq!(
        backend.join().expect("the backend thread ends"),
        1,
        "the upstream must receive the request exactly once"
    );
}

/// An idempotent write is still recovered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bodyless_delete_is_retried_once() {
    let (upstream, backend) = receives_then_drops(2);
    let (address, state) = start(config(&upstream)).await;

    let response = client()
        .delete(format!("http://{address}/api/users/7"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    assert_eq!(state.upstream().retries(), 1);
    assert_eq!(backend.join().expect("the backend thread ends"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_with_a_body_is_not_retried() {
    let (upstream, backend) = flaky_then_healthy(1);
    let (address, state) = start(config(&upstream)).await;

    let response = client()
        .post(format!("http://{address}/api/users"))
        .body("payload=42")
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 502, "an upload must not be replayed");
    assert_eq!(state.upstream().retries(), 0);

    let _ = backend.join();
}

#[tokio::test]
async fn a_refused_connection_is_not_retried() {
    // Port 1 is privileged, so no test can bind it and a connection to it is
    // refused. Binding an ephemeral port and dropping the listener does not
    // reserve the port: another test can be handed the same one and answer.
    let (address, state) = start(config("http://127.0.0.1:1/")).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 502);
    assert_eq!(
        state.upstream().retries(),
        0,
        "a connect failure is not a stale connection"
    );
}
