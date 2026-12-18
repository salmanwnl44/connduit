//! Deterministic mock upstreams for integration tests.
//!
//! Every fault mode the contract cares about is reachable here without sleeps in
//! the test itself: delayed headers, delayed chunks, a stalled peer, and a reset
//! mid-stream. Each upstream records the raw request it received, so a test can
//! assert what the gateway actually sent rather than what it returned.
//!
//! This module is compiled into test binaries only. It is not part of the library.

// This module is compiled into every test binary that needs it, and each binary
// uses a different subset of the builder. Dead-code warnings would fire for
// methods another test does use, so the allow is scoped to this test-only module.
#![allow(dead_code)]
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// An address the operating system had free a moment ago.
///
/// # Why not configure port `0`
///
/// Letting the gateway bind port `0` would have no race at all, and it is not
/// available: validation rejects port `0` for both the listener and the admin
/// address (`src/config/validation.rs`, `PORT_ZERO` — "port 0 is not allowed;
/// choose a fixed port"), because a gateway on a port nothing announces cannot
/// be reached by an operator. A test must therefore name a port, and the only
/// question is how it picks one.
///
/// # The window this leaves
///
/// The probe binds, reads the address back, and drops the listener, so the
/// port is free — and anything on the machine may take it before the gateway
/// binds. That window is real and was observed during #417's verification.
///
/// It is accepted, because the alternative is worse rather than safer: a
/// hardcoded port collides *certainly* under contention, which is what #420
/// recorded twice in one day, while this collides only on a coincidence of
/// timing. What makes it tolerable is that the caller must make the failure
/// legible — see [`Listening`], which keeps a child's output for exactly this,
/// and `StartupError::Bind`, which formats as "cannot bind to {address}". A
/// test that reports only "it never listened" turns this window into the
/// hardest kind of flake to act on.
pub fn free_address() -> SocketAddr {
    let probe = TcpListener::bind("127.0.0.1:0").expect("bind a probe port");
    probe.local_addr().expect("read the local address")
}

/// Awaits a `run` that must fail before it starts serving.
///
/// # Why this is not a bare `await`
///
/// `run` binds its listeners and then serves until shutdown, so a start-up
/// that unexpectedly *succeeds* never returns and the test parks instead of
/// failing. #436's sweep hit exactly that shape in the crate's own tests: a
/// mutant that made validation accept an invalid document left
/// `reports_invalid_configuration` serving for ever, and `cargo mutants`
/// reported `Timeout` for a mutant another test had already caught -- the
/// hang hid the kill.
///
/// A test that holds a port looks safe, because `run` then fails at `Bind`
/// whatever validation decided. That protection is incidental: it depends on
/// which error comes first, which is the thing under test.
///
/// This is #428's fix applied to `run`. Callers keep their own assertions.
pub async fn must_fail_before_serving(
    run: impl std::future::Future<Output = Result<(), connduit::StartupError>>,
) -> connduit::StartupError {
    tokio::time::timeout(Duration::from_secs(30), run)
        .await
        .expect(
            "start-up did not fail: `run` was still serving after 30s, \
             so this would have hung instead of failing",
        )
        .expect_err("start-up must fail")
}

/// What the upstream does once it has read a request.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Behaviour {
    /// One response with a declared length.
    Respond,
    /// `Transfer-Encoding: chunked`, one frame per chunk.
    Chunked,
    /// Accept the connection and never answer.
    Stall,
    /// Send headers and one chunk, then close without the terminator.
    ResetMidStream,
}

/// Builder for a mock upstream.
pub struct MockUpstreamBuilder {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    chunks: Vec<Vec<u8>>,
    chunk_delay: Option<Duration>,
    header_delay: Option<Duration>,
    behaviour: Behaviour,
    connections: usize,
}

impl Default for MockUpstreamBuilder {
    fn default() -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: b"ok".to_vec(),
            chunks: Vec::new(),
            chunk_delay: None,
            header_delay: None,
            behaviour: Behaviour::Respond,
            connections: 1,
        }
    }
}

impl MockUpstreamBuilder {
    /// Sets the response status code.
    pub fn status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    /// Adds a response header.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Sets the response body for a declared-length response.
    pub fn body(mut self, body: &str) -> Self {
        self.body = body.as_bytes().to_vec();
        self
    }

    /// Switches to chunked framing with the given chunks.
    pub fn chunked(mut self, chunks: &[&str]) -> Self {
        self.behaviour = Behaviour::Chunked;
        self.chunks = chunks.iter().map(|c| c.as_bytes().to_vec()).collect();
        self
    }

    /// Waits before sending response headers.
    pub fn delay_headers(mut self, delay: Duration) -> Self {
        self.header_delay = Some(delay);
        self
    }

    /// Waits between chunk writes.
    pub fn delay_between_chunks(mut self, delay: Duration) -> Self {
        self.chunk_delay = Some(delay);
        self
    }

    /// Accepts and never answers.
    pub fn stall(mut self) -> Self {
        self.behaviour = Behaviour::Stall;
        self
    }

    /// Sends headers and one chunk, then closes mid-body.
    pub fn reset_after_first_chunk(mut self) -> Self {
        self.behaviour = Behaviour::ResetMidStream;
        self.chunks = vec![b"first".to_vec()];
        self
    }

    /// Accepts this many connections before the listener thread stops.
    pub fn connections(mut self, count: usize) -> Self {
        self.connections = count;
        self
    }

    /// Starts the upstream on an ephemeral loopback port.
    pub fn start(self) -> MockUpstream {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a mock upstream port");
        let address = listener.local_addr().expect("read the mock address");
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        let served = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&served);
        let arrived = Arc::new(tokio::sync::Notify::new());
        let signal = Arc::clone(&arrived);

        let behaviour = self.behaviour.clone();
        let status = self.status;
        let headers = self.headers.clone();
        let body = self.body.clone();
        let chunks = self.chunks.clone();
        let chunk_delay = self.chunk_delay;
        let header_delay = self.header_delay;
        let connections = self.connections;

        std::thread::spawn(move || {
            for _ in 0..connections {
                let Ok((mut socket, _)) = listener.accept() else {
                    return;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                // Wakes `wait_for_connection`. `notify_one` stores a
                // permit when nobody is waiting yet, so a connection
                // that arrives before the test awaits is not lost.
                signal.notify_one();

                let request = read_request(&mut socket);
                recorded
                    .lock()
                    .expect("the request log is not poisoned")
                    .push(request);

                if let Some(delay) = header_delay {
                    std::thread::sleep(delay);
                }

                match behaviour {
                    Behaviour::Stall => {
                        // Hold the connection open, then let it go.
                        std::thread::sleep(Duration::from_secs(2));
                    }
                    Behaviour::ResetMidStream => {
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
                        let _ = socket.write_all(b"5\r\nfirst\r\n");
                        let _ = socket.flush();
                    }
                    Behaviour::Chunked => {
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n");
                        for chunk in &chunks {
                            if let Some(delay) = chunk_delay {
                                std::thread::sleep(delay);
                            }
                            let header = format!("{:x}\r\n", chunk.len());
                            let _ = socket.write_all(header.as_bytes());
                            let _ = socket.write_all(chunk);
                            let _ = socket.write_all(b"\r\n");
                            let _ = socket.flush();
                        }
                        let _ = socket.write_all(b"0\r\n\r\n");
                        let _ = socket.flush();
                    }
                    Behaviour::Respond => {
                        let mut head = format!("HTTP/1.1 {status} OK\r\n");
                        for (name, value) in &headers {
                            head.push_str(&format!("{name}: {value}\r\n"));
                        }
                        head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
                        let _ = socket.write_all(head.as_bytes());
                        let _ = socket.write_all(&body);
                        let _ = socket.flush();
                    }
                }
            }
        });

        MockUpstream {
            address,
            requests,
            served,
            arrived,
        }
    }
}

/// A running mock upstream.
pub struct MockUpstream {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    served: Arc<AtomicUsize>,
    /// Raised by the accept thread for every connection it takes.
    arrived: Arc<tokio::sync::Notify>,
}

impl MockUpstream {
    /// Starts a builder.
    pub fn builder() -> MockUpstreamBuilder {
        MockUpstreamBuilder::default()
    }

    /// The bound address, which the gateway config points at.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The origin URL for a configuration file.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Raw requests received so far.
    pub fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("the request log is not poisoned")
            .clone()
    }

    /// How many connections have been accepted.
    pub fn connections(&self) -> usize {
        self.served.load(Ordering::SeqCst)
    }

    /// Resolves once at least one connection has been accepted.
    ///
    /// # Why not poll `connections`
    ///
    /// #389 records four waits that spun on a condition with
    /// `yield_now`, which starves what it is waiting for: on a two-core
    /// runner the spin occupies the cores the other side needs. Three of
    /// them waited on a subprocess and #417 replaced those with
    /// [`watch_for_listening`], which blocks on a pipe.
    ///
    /// This one waits on the mock's own accept thread, which is in this
    /// process -- so it can share a primitive, and #389's reason for
    /// leaving the spin in place ("there is no synchronisation primitive
    /// shared with one") does not apply. That makes this the explicit
    /// synchronization `AGENTS.md` asks for rather than an exception to
    /// it, and it needs no amendment to the no-sleep rule.
    ///
    /// Callers still bound the wait, so a connection that never arrives
    /// fails the test instead of hanging it (#428).
    pub async fn wait_for_connection(&self) {
        loop {
            if self.connections() > 0 {
                return;
            }
            self.arrived.notified().await;
        }
    }
}

/// Reads one HTTP request: head plus a declared or chunked body when present.
fn read_request(socket: &mut TcpStream) -> String {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];

    while let Ok(read) = socket.read(&mut buffer) {
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);

        let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };

        let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
        let body = &raw[head_end + 4..];

        if head
            .lines()
            .any(|line| line.trim() == "transfer-encoding: chunked")
        {
            if chunked_body_is_complete(body) {
                break;
            }
            continue;
        }

        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);

        if body.len() >= length {
            break;
        }
    }

    String::from_utf8_lossy(&raw).to_string()
}

/// Returns `true` once a chunked body has delivered its terminating chunk.
fn chunked_body_is_complete(body: &[u8]) -> bool {
    let mut rest = body;

    loop {
        let Some(line_end) = rest.windows(2).position(|window| window == b"\r\n") else {
            return false;
        };

        let Ok(size_text) = std::str::from_utf8(&rest[..line_end]) else {
            return false;
        };
        let Ok(size) = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
        else {
            return false;
        };

        rest = &rest[line_end + 2..];

        if size == 0 {
            // No trailers are expected from the gateway; one empty line ends it.
            return rest.starts_with(b"\r\n") || rest.is_empty();
        }

        if rest.len() < size + 2 {
            return false;
        }

        rest = &rest[size + 2..];
    }
}

/// A signal that resolves once a spawned gateway has logged that it is
/// listening.
///
/// Returned by [`watch_for_listening`].
pub struct Listening {
    signal: tokio::sync::oneshot::Receiver<()>,
    /// Everything the child wrote, so a failure can say why.
    ///
    /// Without this a gateway that exits during start-up -- because the port
    /// `free_address` handed out was taken in between, say -- fails with
    /// nothing but "it did not listen", which is the hardest kind of CI flake
    /// to act on.
    output: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

/// Watches a child's piped stderr for the line the gateway logs once both of
/// its listeners are bound.
///
/// # Why not poll the port
///
/// The obvious wait is a loop that tries to connect and yields between
/// attempts. That starves the thing it is waiting for: the gateway is a
/// separate process, `yield_now` only reschedules within this runtime, and on a
/// two-core CI runner the spinning test competes with the child it needs to let
/// run. That is the cause of the intermittent "the gateway never listened"
/// failures recorded in #389.
///
/// Blocking on a pipe read instead parks this thread in the kernel until the
/// child writes, which hands the CPU over rather than contending for it. It is
/// also an exact signal rather than a proxy for one: the line is emitted after
/// both listeners are bound, where an accepted connection only shows that the
/// public one is.
///
/// The reader keeps draining after it signals, so a child that logs more than
/// the pipe buffer holds can never block on a writer nobody is reading.
///
/// Requires the child to have been spawned with `stderr(Stdio::piped())`. The
/// gateway's default filter is `info` and its sink is stderr, so the line is
/// there without setting `RUST_LOG`.
pub fn watch_for_listening(stderr: std::process::ChildStderr) -> Listening {
    let (ready, signal) = tokio::sync::oneshot::channel();
    let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let collected = std::sync::Arc::clone(&output);

    std::thread::spawn(move || {
        let mut ready = Some(ready);

        for line in std::io::BufRead::lines(std::io::BufReader::new(stderr)) {
            let Ok(line) = line else { return };
            collected
                .lock()
                .expect("the output buffer is not poisoned")
                .push(line.clone());

            // Matching the quoted word rather than a path into the JSON keeps
            // this independent of how the subscriber nests its fields. It is
            // unambiguous: the crate emits exactly two `info` lines, this one
            // and the access record, whose message is "request completed".
            if line.contains("\"listening\"") {
                if let Some(ready) = ready.take() {
                    let _ = ready.send(());
                }
            }
        }
    });

    Listening { signal, output }
}

impl Listening {
    /// Waits for the gateway to report that it is listening.
    ///
    /// # Panics
    ///
    /// Panics if the line does not arrive within fifteen seconds, or if the
    /// child exits first -- its stderr closes, which drops the sender.
    pub async fn wait(self) {
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(15), self.signal).await;

        if outcome.as_ref().map(Result::is_ok) == Ok(true) {
            return;
        }

        // Either the deadline passed or the child's stderr closed first. Both
        // mean it never reported listening; what it did say is the useful part.
        let said = self
            .output
            .lock()
            .expect("the output buffer is not poisoned")
            .join("\n");
        let why = if outcome.is_err() {
            "did not report listening within fifteen seconds"
        } else {
            "exited before it reported listening"
        };

        panic!(
            "the gateway {why}. Its output was:\n{}",
            if said.is_empty() { "(nothing)" } else { &said }
        );
    }
}
