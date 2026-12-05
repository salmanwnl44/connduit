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

/// The drain thread of the process subscriber, for [`flush`].
static PROCESS_FLUSHER: std::sync::OnceLock<Flusher> = std::sync::OnceLock::new();

/// Waits until the process subscriber has written every queued log line.
///
/// Call it once, as the process exits: the drain thread is detached, so lines
/// still queued when `main` returns would otherwise be lost, including the
/// last request events of a drain. Returns `false` when the queue did not
/// empty within `timeout`, and `true` when there is no process subscriber.
pub fn flush(timeout: std::time::Duration) -> bool {
    PROCESS_FLUSHER
        .get()
        .is_none_or(|flusher| flusher.flush(timeout))
}

/// How far a queue's drain thread has got.
#[derive(Debug, Default)]
struct Progress {
    queued: AtomicU64,
    written: AtomicU64,
}

/// Waits for a queue to be written out.
#[derive(Debug, Clone)]
pub struct Flusher(Arc<Progress>);

impl Flusher {
    /// Waits until every line queued so far has reached the sink.
    ///
    /// Returns `false` when that did not happen within `timeout`, for example
    /// because the sink is blocked.
    #[must_use]
    pub fn flush(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;

        loop {
            if self.0.written.load(Ordering::Acquire) >= self.0.queued.load(Ordering::Acquire) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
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
    progress: Arc<Progress>,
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
                progress: Arc::new(Progress::default()),
            },
            receiver,
            dropped,
        )
    }
}

impl BoundedWriter {
    /// A handle that waits for this writer's queue to be written out.
    ///
    /// It only makes progress when the queue is drained by the subscriber
    /// built in [`json_subscriber`]; [`spawn_drain`] does not report progress.
    #[must_use]
    pub fn flusher(&self) -> Flusher {
        Flusher(Arc::clone(&self.progress))
    }
}

impl Write for BoundedWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        // The event has already been formatted; copying is the cost of handing it
        // to another thread, and it is bounded by the queue depth.
        // Counted before the send, so a flush never sees a line that is queued
        // but not yet counted. A dropped line is uncounted again.
        self.progress.queued.fetch_add(1, Ordering::AcqRel);

        match self.sender.try_send(buffer.to_vec()) {
            Ok(()) => Ok(buffer.len()),
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.progress.queued.fetch_sub(1, Ordering::AcqRel);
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
    spawn_tracked_drain(receiver, sink, None)
}

/// Drains the queue and, when asked, reports each written line to `progress`.
fn spawn_tracked_drain(
    receiver: Receiver<Vec<u8>>,
    sink: Box<dyn Write + Send>,
    progress: Option<Arc<Progress>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut sink = sink;
        while let Ok(line) = receiver.recv() {
            let written = sink.write_all(&line).and_then(|()| sink.flush());

            // Counted whether or not the write succeeded: the line has left
            // the queue either way, and a flush must not wait for it.
            if let Some(progress) = &progress {
                progress.written.fetch_add(1, Ordering::AcqRel);
            }

            if written.is_err() {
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
    let drain = spawn_tracked_drain(receiver, sink, Some(Arc::clone(&writer.progress)));

    // The first subscriber built is the process one; tests build their own and
    // flush through their writer instead.
    let _ = PROCESS_FLUSHER.set(writer.flusher());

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

    /// A sink other threads can read, for asserting what was written.
    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("the sink is not poisoned")
                .extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Regression for #216: the drain thread was leaked, so lines still queued
    /// at exit were lost.
    #[test]
    fn a_flush_waits_until_every_queued_line_is_written() {
        let (mut writer, receiver, _dropped) = BoundedWriter::channel(64);
        let sink = Shared::default();
        let _drain = super::spawn_tracked_drain(
            receiver,
            Box::new(sink.clone()),
            Some(std::sync::Arc::clone(&writer.progress)),
        );

        for _ in 0..50 {
            writer.write_all(b"line\n").expect("the queue accepts it");
        }

        assert!(
            writer.flusher().flush(std::time::Duration::from_secs(5)),
            "the queue must empty"
        );
        let written = sink.0.lock().expect("the sink is not poisoned").len();
        assert_eq!(written, 50 * 5, "every line reached the sink");
    }

    #[test]
    fn a_flush_gives_up_when_nothing_drains_the_queue() {
        let (mut writer, _receiver, _dropped) = BoundedWriter::channel(4);
        writer.write_all(b"stuck\n").expect("the queue accepts it");

        assert!(!writer.flusher().flush(std::time::Duration::from_millis(20)));
    }

    #[test]
    fn a_dropped_line_does_not_hold_up_a_flush() {
        let (mut writer, receiver, dropped) = BoundedWriter::channel(1);
        writer.write_all(b"kept\n").expect("the queue accepts it");
        writer.write_all(b"lost\n").expect("a drop is not an error");
        assert_eq!(dropped.dropped(), 1);

        let _drain = super::spawn_tracked_drain(
            receiver,
            Box::new(Shared::default()),
            Some(std::sync::Arc::clone(&writer.progress)),
        );
        assert!(writer.flusher().flush(std::time::Duration::from_secs(5)));
    }

    #[test]
    fn the_drop_counter_starts_at_zero() {
        let (_writer, _receiver, dropped) = BoundedWriter::channel(4);
        assert_eq!(dropped.dropped(), 0);
    }
}
