//! `telemetry::flush`, the process-wide drain `main` runs as it exits.
//!
//! This is its own test binary because the process flusher is a one-shot
//! `OnceLock`: the first subscriber built in the process owns it for good, so
//! the two answers `flush` can give are only observable in order, in one
//! process, by one test. A second test here would race for that slot.

use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

/// A sink that accepts nothing until the test releases it, so the queue holds a
/// line that has provably not reached the sink.
struct BlockingSink(mpsc::Receiver<()>);

impl Write for BlockingSink {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        // Returns only once the test drops the sender.
        let _ = self.0.recv();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `main` turns this answer into an operator-visible warning, so both answers
/// have to be the true one: a `false` when nothing is queued would warn about
/// lost lines on every clean exit, and a `true` when the sink is stuck would
/// hide the loss that shutdown exists to report.
///
/// Line coverage does not reach this: `main` calls `flush` on every run, so the
/// line is executed, but nothing asserted what it returned. Both answers are
/// pinned in one test because the `OnceLock` only lets the "no subscriber"
/// state be seen before the first subscriber is built.
#[test]
fn flush_reports_whether_the_process_queue_reached_the_sink() {
    assert!(
        connduit::telemetry::flush(Duration::from_millis(0)),
        "with no process subscriber there is no queue to wait for"
    );

    let (release, blocked) = mpsc::channel();
    let (subscriber, _dropped, _drain) =
        connduit::telemetry::json_subscriber(16, Box::new(BlockingSink(blocked)));

    // One line the sink will not take while the test holds the sender.
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(outcome = "flush_probe", "request completed");
    });

    assert!(
        !connduit::telemetry::flush(Duration::from_millis(50)),
        "a queue the sink has not taken must not report success"
    );

    // Let the drain finish so the detached thread is not left parked.
    drop(release);
}
