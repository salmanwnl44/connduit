//! Structured logging with a bounded, non-blocking writer.
//!
//! The request path must never wait on log I/O. Each event is serialised by
//! `tracing-subscriber`, then handed to a bounded channel with `try_send`. When
//! the channel is full the line is **dropped and counted** rather than blocking,
//! which is the only behaviour that keeps a saturated logger from becoming a
//! request-latency problem.
//!
//! No new dependency: `std::sync::mpsc::sync_channel` is bounded and has
//! `try_send`, and a single drain thread owns the sink.

use std::io::Write;
use std::sync::Arc;

pub(crate) mod access;
pub mod counters;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

use tracing_subscriber::EnvFilter;

/// Queue depth used by the binary. Large enough for bursts, small enough to bound
/// memory at roughly a few hundred kilobytes.
pub const DEFAULT_QUEUE_CAPACITY: usize = 8192;

/// Process-wide count of log lines dropped by the bounded queue.
///
/// There is one subscriber per process, so a static is the honest home for it;
/// the per-subscriber [`DropCounter`] still exists for tests that install their
/// own sink.
static LOG_DROPS: AtomicU64 = AtomicU64::new(0);

/// Returns how many log lines the process has dropped.
#[must_use]
pub fn log_drops() -> u64 {
    LOG_DROPS.load(Ordering::Relaxed)
}

/// Counts lines dropped because the queue was full.
#[derive(Debug, Clone)]
pub struct DropCounter(Arc<AtomicU64>);

impl DropCounter {
    fn new() -> Self {
        Self(Arc::new(AtomicU64::new(0)))
    }

    fn record(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns how many lines have been dropped so far.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// A writer that never blocks: full queue means a counted drop.
#[derive(Debug, Clone)]
pub struct BoundedWriter {
    sender: SyncSender<Vec<u8>>,
    dropped: DropCounter,
}

impl BoundedWriter {
    /// Creates the writer plus the receiving end for a drain thread.
    #[must_use]
    pub fn channel(capacity: usize) -> (Self, Receiver<Vec<u8>>, DropCounter) {
        let (sender, receiver) = sync_channel(capacity);
        let dropped = DropCounter::new();
        (
            Self {
                sender,
                dropped: dropped.clone(),
            },
            receiver,
            dropped,
        )
    }
}

impl Write for BoundedWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        // The event has already been formatted; copying is the cost of handing it
        // to another thread, and it is bounded by the queue depth.
        match self.sender.try_send(buffer.to_vec()) {
            Ok(()) => Ok(buffer.len()),
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.record();
                LOG_DROPS.fetch_add(1, Ordering::Relaxed);
                // Reporting success keeps `tracing` from writing its own error to
                // stderr, which would itself be unbounded.
                Ok(buffer.len())
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Drains the queue into `sink` on its own thread until every sender is dropped.
pub fn spawn_drain(
    receiver: Receiver<Vec<u8>>,
    sink: Box<dyn Write + Send>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut sink = sink;
        while let Ok(line) = receiver.recv() {
            if sink.write_all(&line).and_then(|()| sink.flush()).is_err() {
                // A broken sink must not spin; stop draining and let writes drop.
                break;
            }
        }
    })
}

/// Builds the JSON subscriber around a bounded writer.
///
/// Returns the subscriber and a handle to the drain thread. The caller installs
/// the subscriber; tests install their own sink.
pub fn json_subscriber(
    capacity: usize,
    sink: Box<dyn Write + Send>,
) -> (
    impl tracing::Subscriber + Send + Sync,
    DropCounter,
    std::thread::JoinHandle<()>,
) {
    let (writer, receiver, dropped) = BoundedWriter::channel(capacity);
    let drain = spawn_drain(receiver, sink);

    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(move || writer.clone())
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .finish();

    (subscriber, dropped, drain)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::BoundedWriter;

    #[test]
    fn a_full_queue_drops_and_counts_instead_of_blocking() {
        // Capacity 1 and no drain thread: the second write must not block.
        let before = super::log_drops();
        let (mut writer, _receiver, dropped) = BoundedWriter::channel(1);

        let first = writer
            .write(b"first\n")
            .expect("the queue accepts one line");
        assert_eq!(first, 6, "a written line reports its length");

        let started = std::time::Instant::now();
        let second = writer
            .write(b"second\n")
            .expect("a dropped line is not an error");
        let elapsed = started.elapsed();

        assert_eq!(second, 7, "the caller must see success, not an error");
        assert_eq!(dropped.dropped(), 1, "the drop must be counted");
        assert!(
            super::log_drops() > before,
            "the process-wide drop count must move"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(100),
            "a full queue must not block the writer, took {elapsed:?}"
        );
    }

    #[test]
    fn the_drop_counter_starts_at_zero() {
        let (_writer, _receiver, dropped) = BoundedWriter::channel(4);
        assert_eq!(dropped.dropped(), 0);
    }
}
