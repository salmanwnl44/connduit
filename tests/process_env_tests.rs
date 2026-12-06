//! The built binary and its environment.
//!
//! Where a request goes is decided by the configuration file alone. These tests
//! start the real binary with proxy variables set, because the variables are
//! read by the HTTP client when it is built, inside the process.

mod support;

use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use support::MockUpstream;

/// Returns a loopback address that was free a moment ago.
fn free_address() -> SocketAddr {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a probe port");
    probe.local_addr().expect("read the local address")
}

/// A configuration file that removes itself when the test ends.
struct TempConfig(std::path::PathBuf);

impl TempConfig {
    fn new(name: &str, public: SocketAddr, admin: SocketAddr, upstream: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("connduit-env-{}-{name}.toml", std::process::id()));
        let contents = format!(
            r#"version = 2

[[listeners]]
name = "public"
address = "{public}"

[limits]
max_connections = 100
max_in_flight = 50
max_header_bytes = 16384
max_header_count = 100
max_request_body = "1MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "10s"
read_idle = "30s"
write_idle = "30s"

[admin]
address = "{admin}"

[[upstreams]]
id = "users"
[[upstreams.targets]]
url = "{upstream}"

[[routes]]
id = "users-api"
methods = ["GET"]
upstream = "users"
[routes.match]
path_type = "prefix"
path = "/api"
"#
        );
        std::fs::write(&path, contents).expect("write the temporary config");
        Self(path)
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Kills the child when the test ends.
struct Gateway(Child);

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Polls until the address accepts a connection.
async fn wait_until_listening(address: SocketAddr) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while std::net::TcpStream::connect(address).is_err() {
        assert!(Instant::now() < deadline, "the gateway never listened");
        tokio::task::yield_now().await;
    }
}

/// Proxy variables in the environment do not redirect upstream requests.
///
/// The variables point at a port nothing listens on. A client that honoured
/// them would fail every request; the gateway must reach the configured
/// upstream directly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_environment_variables_are_ignored() {
    let upstream = MockUpstream::builder().body("direct").start();
    let dead_proxy = format!("http://{}", free_address());

    let public = free_address();
    let admin = free_address();
    let config = TempConfig::new("proxy", public, admin, &upstream.url());

    let mut command = Command::new(env!("CARGO_BIN_EXE_connduit"));
    command
        .arg("--config")
        .arg(&config.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        command.env(name, &dead_proxy);
    }
    // A bypass list would hide the defect: make sure none is inherited.
    command.env_remove("NO_PROXY").env_remove("no_proxy");

    let _gateway = Gateway(command.spawn().expect("spawn the binary"));
    wait_until_listening(public).await;

    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{public}/api/users"))
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(
        response.status(),
        200,
        "the request must reach the configured upstream, not the proxy"
    );
    assert_eq!(response.text().await.expect("the body arrives"), "direct");
    assert_eq!(upstream.requests().len(), 1);
}
