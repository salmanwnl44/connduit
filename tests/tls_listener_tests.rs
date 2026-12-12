//! TLS on the public listener, end to end (`TLS.md`).
//!
//! The certificate and key are generated for each run and written to a
//! temporary directory. None is committed.

mod support;

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use rustls::pki_types::CertificateDer;
use support::MockUpstream;
use tokio::net::TcpListener;

/// A generated identity on disk, plus the certificate a client must trust.
struct Identity {
    directory: PathBuf,
    certificate: CertificateDer<'static>,
    tls: connduit::tls::ServerTls,
}

impl Identity {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "connduit-tls-listener-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create the temporary directory");

        let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .expect("generate a throwaway certificate");
        let certificate_path = directory.join("server.crt");
        let key_path = directory.join("server.key");
        std::fs::write(&certificate_path, generated.cert.pem()).expect("write the certificate");
        std::fs::write(&key_path, generated.signing_key.serialize_pem()).expect("write the key");

        let tls = connduit::tls::load_server(&certificate_path, &key_path)
            .expect("the generated pair loads");

        Self {
            directory,
            certificate: generated.cert.der().clone(),
            tls,
        }
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn config(upstream: &str, identity: &Identity, client_header: Duration) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: Some(identity.tls.clone()),
        timeouts: Timeouts {
            client_header,
            ..Timeouts::default()
        },
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the upstream URL parses"),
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
            methods: vec![Method::GET],
            upstream: "users".to_owned(),
        }],
    }
}

/// Starts a TLS gateway and returns its address.
async fn start(config: ValidatedConfig) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let client = connduit::forwarding::build_client().expect("the upstream client builds");
    tokio::spawn(connduit::serve(listener, AppState::new(config, client)));
    address
}

/// A client that trusts exactly the given roots and reaches the gateway as
/// `localhost`, the name in the generated certificate.
fn tls_client(roots: &[CertificateDer<'static>], gateway: SocketAddr) -> reqwest::Client {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let mut store = rustls::RootCertStore::empty();
    for root in roots {
        store.add(root.clone()).expect("the certificate is a root");
    }

    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default protocol versions")
        .with_root_certificates(store)
        .with_no_client_auth();

    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .resolve("localhost", gateway)
        .build()
        .expect("the TLS test client builds")
}

/// Opens a raw TCP connection, optionally sends bytes, and reads to the end.
///
/// Returns what the gateway sent and how long it took to close.
async fn raw(address: SocketAddr, send: &'static [u8]) -> (Vec<u8>, Duration) {
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let mut socket = std::net::TcpStream::connect(address).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read timeout");
        if !send.is_empty() {
            let _ = socket.write_all(send);
            // The client is done sending: the gateway sees the end of input
            // at once instead of waiting for the rest of a handshake.
            let _ = socket.shutdown(std::net::Shutdown::Write);
        }

        let mut received = Vec::new();
        let _ = socket.read_to_end(&mut received);
        (received, started.elapsed())
    })
    .await
    .expect("the blocking client completes")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tls_client_completes_proxied_requests_on_one_connection() {
    let upstream = MockUpstream::builder()
        .body("over tls")
        .connections(2)
        .start();
    let identity = Identity::new("happy");
    let address = start(config(&upstream.url(), &identity, Duration::from_secs(10))).await;
    let client = tls_client(std::slice::from_ref(&identity.certificate), address);

    for _ in 0..2 {
        let response = client
            .get(format!("https://localhost:{}/api/users", address.port()))
            .send()
            .await
            .expect("the TLS request completes");

        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.expect("the body arrives"), "over tls");
    }

    // The upstream is told the scheme the gateway observed.
    let forwarded = upstream.requests()[0].to_ascii_lowercase();
    assert!(
        forwarded.contains("x-forwarded-proto: https"),
        "got: {forwarded}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_does_not_trust_the_certificate_fails_the_handshake() {
    let upstream = MockUpstream::builder().body("ok").start();
    let identity = Identity::new("untrusted");
    let address = start(config(&upstream.url(), &identity, Duration::from_secs(10))).await;

    // No roots at all: verification must fail on the client's side.
    let distrusting = tls_client(&[], address);
    let result = distrusting
        .get(format!("https://localhost:{}/api/users", address.port()))
        .send()
        .await;
    assert!(result.is_err(), "an untrusted certificate is refused");
    assert!(upstream.requests().is_empty(), "nothing was forwarded");

    // The failed handshake left the listener serving.
    let trusting = tls_client(std::slice::from_ref(&identity.certificate), address);
    let response = trusting
        .get(format!("https://localhost:{}/api/users", address.port()))
        .send()
        .await
        .expect("a later client is served");
    assert_eq!(response.status(), 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plaintext_on_a_tls_listener_gets_no_http_response() {
    let upstream = MockUpstream::builder().body("ok").start();
    let identity = Identity::new("plaintext");
    let address = start(config(&upstream.url(), &identity, Duration::from_secs(10))).await;

    let (received, _) = raw(
        address,
        b"GET /api/users HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;

    assert!(
        !received.starts_with(b"HTTP/"),
        "a TLS listener must not answer plaintext with HTTP: {:?}",
        String::from_utf8_lossy(&received)
    );
    assert!(upstream.requests().is_empty(), "nothing was forwarded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_truncated_handshake_does_not_break_the_listener() {
    let upstream = MockUpstream::builder().body("ok").start();
    let identity = Identity::new("truncated");
    let address = start(config(&upstream.url(), &identity, Duration::from_secs(10))).await;

    // The first bytes of a TLS record header, then the client goes away.
    let (received, _) = raw(address, &[0x16, 0x03, 0x01, 0x02, 0x00]).await;
    assert!(!received.starts_with(b"HTTP/"));

    let client = tls_client(std::slice::from_ref(&identity.certificate), address);
    let response = client
        .get(format!("https://localhost:{}/api/users", address.port()))
        .send()
        .await
        .expect("a later client is served");
    assert_eq!(response.status(), 200);
}

/// A client that connects and never starts the handshake is closed at the
/// client-header deadline, and its connection permit is released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_handshake_is_closed_at_the_deadline_and_releases_its_permit() {
    let deadline = Duration::from_millis(400);
    let upstream = MockUpstream::builder().body("ok").start();
    let identity = Identity::new("stalled");
    let config = config(&upstream.url(), &identity, deadline);

    // One connection permit: if the stalled connection kept it, nothing else
    // could ever be accepted.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    let limited = connduit::listener::LimitedListener::new(listener, 1);
    let client = connduit::forwarding::build_client().expect("the upstream client builds");
    tokio::spawn(connduit::serve_limited_with_drain_timeout(
        limited,
        AppState::new(config, client),
        std::future::pending(),
        Duration::from_secs(10),
    ));

    // Connect and send nothing.
    let (received, elapsed) = raw(address, b"").await;
    assert!(received.is_empty(), "there is no request to answer");
    assert!(
        elapsed >= deadline - Duration::from_millis(50),
        "the connection must be held until the deadline, closed after {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(8),
        "the stalled handshake must be closed by the gateway, took {elapsed:?}"
    );

    let tls = tls_client(std::slice::from_ref(&identity.certificate), address);
    let response = tls
        .get(format!("https://localhost:{}/api/users", address.port()))
        .send()
        .await
        .expect("the only permit was released");
    assert_eq!(response.status(), 200);
}

/// A `413` sent while the body is still arriving must reach a TLS client.
///
/// The gateway answers as soon as the cap is passed and closes. Without a
/// lingering close the rest of the body is unread at that moment, the
/// operating system resets the connection, and the client loses the response
/// it had not read yet. The client here writes the whole body first and reads
/// afterwards, which is the order that loses it. Repeated, because the loss is
/// a race.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_413_reaches_a_tls_client_that_is_still_sending() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let identity = Identity::new("linger");
    let upstream = MockUpstream::builder().body("ok").connections(64).start();
    let mut config = config(&upstream.url(), &identity, Duration::from_secs(10));
    config.limits.max_request_body = 1024;
    config.routes[0].methods.push(Method::POST);
    let address = start(config).await;

    let mut store = rustls::RootCertStore::empty();
    store
        .add(identity.certificate.clone())
        .expect("the certificate is a root");
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("the provider supports the default protocol versions")
    .with_root_certificates(store)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls));

    // 2 MiB in 64 KiB chunks against a 1 KiB cap.
    let chunk = format!("10000\r\n{}\r\n", "x".repeat(0x1_0000));
    let mut request =
        b"POST /api/users HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n"
            .to_vec();
    for _ in 0..32 {
        request.extend_from_slice(chunk.as_bytes());
    }
    request.extend_from_slice(b"0\r\n\r\n");

    for attempt in 0..20 {
        let socket = tokio::net::TcpStream::connect(address)
            .await
            .expect("connect");
        let name = rustls::pki_types::ServerName::try_from("localhost").expect("a valid name");
        let mut stream = connector
            .connect(name, socket)
            .await
            .expect("the handshake completes");

        // The gateway may close while this is in progress; what matters is
        // what can be read afterwards.
        let _ = stream.write_all(&request).await;
        let _ = stream.flush().await;

        let mut response = Vec::new();
        let _ =
            tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await;
        let response = String::from_utf8_lossy(&response);

        assert!(
            response.starts_with("HTTP/1.1 413"),
            "attempt {attempt}: the 413 was lost, got: {:?}",
            response.chars().take(120).collect::<String>()
        );
    }
}
