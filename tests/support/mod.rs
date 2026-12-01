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
        }
    }
}

/// A running mock upstream.
pub struct MockUpstream {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    served: Arc<AtomicUsize>,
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
