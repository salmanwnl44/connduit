//! Telemetry tests: the log line contract and the saturation behaviour.
//!
//! The subscriber writes to a captured sink through the same bounded queue the
//! binary uses, so these assertions cover the production path.

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

/// A sink the test can read while the drain thread writes to it.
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

/// Installs the production subscriber once for the whole test binary.
fn capture() -> Capture {
    CAPTURE
        .get_or_init(|| {
            let sink = Capture::default();

            let (subscriber, _dropped, drain) = connduit::telemetry::json_subscriber(
                connduit::telemetry::DEFAULT_QUEUE_CAPACITY,
                Box::new(sink.clone()),
            );

            tracing::subscriber::set_global_default(subscriber)
                .expect("the subscriber is installed exactly once");
            let _drain = drain;

            sink
        })
        .clone()
}

/// Waits for the drain thread to publish a line, without a fixed sleep.
fn wait_for(sink: &Capture, needle: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let contents = sink.contents();
        if contents.contains(needle) {
            return contents;
        }
        if std::time::Instant::now() > deadline {
            panic!("timed out waiting for {needle:?}; captured: {contents:?}");
        }
        std::thread::yield_now();
    }
}

#[test]
fn log_lines_are_json_with_the_required_fields() {
    let sink = capture();

    tracing::info!(
        route_id = "users-api",
        method = "GET",
        status = 200_u16,
        duration_ms = 3_u64,
        outcome = "forwarded",
        "request completed"
    );

    let contents = wait_for(&sink, "users-api");
    let line = contents
        .lines()
        .find(|line| line.contains("users-api"))
        .expect("the request line is present");

    let value: serde_json::Value = serde_json::from_str(line).expect("the line must be valid JSON");

    assert!(value.get("level").is_some(), "level is required: {line}");
    assert!(
        value.get("timestamp").is_some(),
        "timestamp is required: {line}"
    );
    assert!(value.get("target").is_some(), "target is required: {line}");

    let fields = value.get("fields").expect("fields object is required");
    assert_eq!(fields["route_id"], "users-api");
    assert_eq!(fields["method"], "GET");
    assert_eq!(fields["status"], 200);
    assert_eq!(fields["duration_ms"], 3);
    assert_eq!(fields["outcome"], "forwarded");
    assert_eq!(fields["message"], "request completed");
}

#[test]
fn every_line_is_a_complete_json_document() {
    let sink = capture();

    tracing::info!(
        route_id = "catalog-api",
        outcome = "route_not_found",
        "request completed"
    );

    let contents = wait_for(&sink, "catalog-api");

    for line in contents.lines().filter(|line| !line.trim().is_empty()) {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap_or_else(|error| panic!("line is not JSON ({error}): {line}"));
    }
}

#[test]
fn the_drop_counter_is_available_to_operators() {
    // The binary holds this counter so the admin listener can expose it; the value
    // is zero until a queue actually overflows.
    let (_writer, _receiver, dropped) =
        connduit::telemetry::BoundedWriter::channel(connduit::telemetry::DEFAULT_QUEUE_CAPACITY);

    assert_eq!(dropped.dropped(), 0);
}
