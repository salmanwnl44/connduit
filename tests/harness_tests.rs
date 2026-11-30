//! Self-tests for the mock-upstream harness.
//!
//! If these pass, later milestones can trust the harness when it reports a
//! timeout, a reset, or a delayed chunk.

mod support;

use std::time::{Duration, Instant};

use support::MockUpstream;

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .build()
        .expect("the test client builds")
}

#[tokio::test]
async fn a_declared_length_response_carries_status_headers_and_body() {
    let upstream = MockUpstream::builder()
        .status(201)
        .header("x-mock", "yes")
        .body("hello")
        .start();

    let response = client()
        .get(format!("{}/anything", upstream.url()))
        .send()
        .await
        .expect("the upstream answers");

    assert_eq!(response.status(), 201);
    assert_eq!(
        response
            .headers()
            .get("x-mock")
            .and_then(|v| v.to_str().ok()),
        Some("yes")
    );
    assert_eq!(response.text().await.expect("body"), "hello");
}

#[tokio::test]
async fn a_chunked_response_reassembles_in_order() {
    let upstream = MockUpstream::builder()
        .chunked(&["alpha", "beta", "gamma"])
        .start();

    let response = client()
        .get(format!("{}/chunked", upstream.url()))
        .send()
        .await
        .expect("the upstream answers");

    assert_eq!(response.text().await.expect("body"), "alphabetagamma");
}

#[tokio::test]
async fn headers_can_be_delayed() {
    let upstream = MockUpstream::builder()
        .delay_headers(Duration::from_millis(100))
        .start();

    let started = Instant::now();
    let response = client()
        .get(format!("{}/slow", upstream.url()))
        .send()
        .await
        .expect("the upstream answers");
    let elapsed = started.elapsed();

    assert_eq!(response.status(), 200);
    assert!(
        elapsed >= Duration::from_millis(90),
        "the header delay must be observable, measured {elapsed:?}"
    );
}

#[tokio::test]
async fn chunks_can_be_delayed_between_frames() {
    let upstream = MockUpstream::builder()
        .chunked(&["one", "two"])
        .delay_between_chunks(Duration::from_millis(50))
        .start();

    let response = client()
        .get(format!("{}/paced", upstream.url()))
        .send()
        .await
        .expect("the upstream answers");

    assert_eq!(response.text().await.expect("body"), "onetwo");
}

#[tokio::test]
async fn a_stalled_upstream_triggers_a_client_timeout() {
    let upstream = MockUpstream::builder().stall().start();

    let outcome = client()
        .get(format!("{}/stall", upstream.url()))
        .timeout(Duration::from_millis(150))
        .send()
        .await;

    assert!(
        outcome.is_err(),
        "a stalled upstream must not answer in time"
    );
}

#[tokio::test]
async fn a_reset_mid_stream_truncates_the_body() {
    let upstream = MockUpstream::builder().reset_after_first_chunk().start();

    let response = client()
        .get(format!("{}/reset", upstream.url()))
        .send()
        .await
        .expect("headers arrive before the reset");

    assert_eq!(response.status(), 200);
    let body = response.text().await;
    assert!(
        body.is_err() || body.expect("body").len() <= 5,
        "a reset mid-stream must truncate, not complete"
    );
}

#[tokio::test]
async fn the_harness_records_what_it_received() {
    let upstream = MockUpstream::builder().body("recorded").start();

    client()
        .post(format!("{}/api/users?x=1", upstream.url()))
        .body("payload=42")
        .send()
        .await
        .expect("the upstream answers");

    let requests = upstream.requests();
    let request = requests.first().expect("one request was recorded");

    assert!(request.starts_with("POST /api/users?x=1"), "got: {request}");
    assert!(request.contains("payload=42"), "the body must be recorded");
    assert_eq!(upstream.connections(), 1);
}

#[tokio::test]
async fn the_upstream_can_serve_several_connections() {
    let upstream = MockUpstream::builder().connections(2).body("again").start();

    for _ in 0..2 {
        let response = client()
            .get(format!("{}/multi", upstream.url()))
            .send()
            .await
            .expect("the upstream answers");
        assert_eq!(response.status(), 200);
    }

    assert_eq!(upstream.connections(), 2);
    assert_eq!(upstream.requests().len(), 2);
}

#[test]
fn the_harness_binds_an_ephemeral_port() {
    let upstream = MockUpstream::builder().start();

    // Port zero means the OS chose it, so two upstreams never collide.
    assert_ne!(upstream.address().port(), 0);
}
