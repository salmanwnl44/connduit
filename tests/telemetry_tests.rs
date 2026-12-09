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

/// `spawn_drain` is the plain drain an embedder gets: one thread, one sink, no
/// progress reporting. It owns the only receiver, so a line it fails to write
/// is a line nobody else can recover, and a thread that outlived its senders
/// would keep the process from exiting.
///
/// This writer is its own channel and sink, so the test shares nothing with the
/// global capture above.
#[test]
fn spawn_drain_writes_every_queued_line_and_then_ends() {
    let sink = Capture::default();
    let (mut writer, receiver, dropped) =
        connduit::telemetry::BoundedWriter::channel(connduit::telemetry::DEFAULT_QUEUE_CAPACITY);
    let drain = connduit::telemetry::spawn_drain(receiver, Box::new(sink.clone()));

    for line in ["alpha\n", "beta\n", "gamma\n"] {
        writer
            .write_all(line.as_bytes())
            .expect("the queue accepts the line");
    }

    // The drain stops when the last sender goes, which is how the thread is
    // joined without a timer.
    drop(writer);
    drain.join().expect("the drain thread does not panic");

    assert_eq!(dropped.dropped(), 0, "the queue had room for every line");
    assert_eq!(
        sink.contents(),
        "alpha\nbeta\ngamma\n",
        "every queued line reaches the sink, in order"
    );
}

/// Flushing the writer must not wait for the sink. The drain thread owns the
/// sink, so there is nothing here to push; a flush that blocked or failed would
/// put log I/O back on the caller's thread, which is the one thing the bounded
/// writer exists to prevent.
#[test]
fn flushing_the_bounded_writer_does_not_wait_for_a_drain() {
    // Capacity one and no drain at all: the queue is stuck full on purpose.
    let (mut writer, _receiver, dropped) = connduit::telemetry::BoundedWriter::channel(1);
    writer.write_all(b"queued\n").expect("the queue takes one");
    writer.write_all(b"lost\n").expect("a drop is not an error");
    assert_eq!(dropped.dropped(), 1, "the second line was dropped");

    let started = std::time::Instant::now();
    writer.flush().expect("flushing the queue cannot fail");
    let elapsed = started.elapsed();

    assert!(
        elapsed < std::time::Duration::from_millis(100),
        "a flush must not wait on the sink, took {elapsed:?}"
    );
}

#[test]
fn the_drop_counter_is_available_to_operators() {
    // The binary holds this counter so the admin listener can expose it; the value
    // is zero until a queue actually overflows.
    let (_writer, _receiver, dropped) =
        connduit::telemetry::BoundedWriter::channel(connduit::telemetry::DEFAULT_QUEUE_CAPACITY);

    assert_eq!(dropped.dropped(), 0);
}
