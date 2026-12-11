//! TLS towards upstreams, end to end (`TLS.md`).
//!
//! Each test starts a local TLS upstream with a certificate generated for the
//! run. None is committed. The gateway reaches it as `https://localhost:<port>`
//! and trusts it only through that upstream's `ca_file`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use connduit::AppState;
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use http::Method;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A TLS upstream that answers every request with a fixed body.
struct TlsUpstream {
    address: SocketAddr,
    /// The PEM file a gateway must trust to reach this upstream.
    ca_file: PathBuf,
    /// Requests that completed a handshake and were read.
    served: Arc<AtomicUsize>,
    directory: PathBuf,
}

impl TlsUpstream {
    /// Starts an upstream whose certificate is valid for `name`.
    async fn start(label: &str, name: &str, body: &'static str) -> Self {
        Self::start_with(label, body, |parameters| {
            *parameters = rcgen::CertificateParams::new(vec![name.to_owned()])
                .expect("the certificate parameters are valid");
        })
        .await
    }

    /// Starts an upstream after letting the caller adjust its certificate.
    async fn start_with(
        label: &str,
        body: &'static str,
        adjust: impl FnOnce(&mut rcgen::CertificateParams),
    ) -> Self {
        let mut parameters = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .expect("the certificate parameters are valid");
        adjust(&mut parameters);

        let key = rcgen::KeyPair::generate().expect("generate a key");
        let certificate = parameters
            .self_signed(&key)
            .expect("sign a throwaway certificate");

        let directory = std::env::temp_dir().join(format!(
            "connduit-tls-upstream-{}-{label}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create the temporary directory");
        let ca_file = directory.join("ca.pem");
        std::fs::write(&ca_file, certificate.pem()).expect("write the CA file");

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .expect("the certificate and key match");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an upstream port");
        let address = listener.local_addr().expect("read the address");
        let served = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&served);

        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let counter = Arc::clone(&counter);

                tokio::spawn(async move {
                    // A failed handshake is the case several tests want.
                    let Ok(mut stream) = acceptor.accept(socket).await else {
                        return;
                    };

                    let mut request = Vec::new();
                    let mut buffer = [0u8; 2048];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    counter.fetch_add(1, Ordering::SeqCst);

                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        Self {
            address,
            ca_file,
            served,
            directory,
        }
    }

    fn url(&self) -> String {
        format!("https://localhost:{}", self.address.port())
    }

    fn served(&self) -> usize {
        self.served.load(Ordering::SeqCst)
    }
}

impl Drop for TlsUpstream {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// One upstream entry; `ca_file` is loaded the way validation loads it.
fn upstream(id: &str, url: &str, ca_file: Option<&PathBuf>) -> ValidatedUpstream {
    ValidatedUpstream {
        id: id.to_owned(),
        targets: vec![ValidatedTarget {
            url: url::Url::parse(url).expect("the upstream URL parses"),
            ca: ca_file.map(|path| connduit::tls::load_roots(path).expect("the CA file loads")),
        }],
        preserve_host: false,
        max_in_flight: None,
        queue_wait: Duration::ZERO,
    }
}

fn route(id: &str, path: &str, upstream: &str) -> ValidatedRoute {
    ValidatedRoute {
        id: id.to_owned(),
        path: path.to_owned(),
        path_type: PathType::Prefix,
        strip_prefix: false,
        methods: vec![Method::GET],
        upstream: upstream.to_owned(),
    }
}

fn config(upstreams: Vec<ValidatedUpstream>, routes: Vec<ValidatedRoute>) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        upstreams,
        routes,
    }
}

/// Starts a plaintext gateway wired the way `run` wires it.
async fn start(config: ValidatedConfig) -> (SocketAddr, AppState) {
    let clients = connduit::forwarding::clients_for_upstreams(
        &config.upstreams,
        config.timeouts.upstream_connect,
    )
    .expect("the per-upstream clients build");
    let default = connduit::forwarding::build_client().expect("the default client builds");
    let state = AppState::new(config, default).with_upstream_clients(clients);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(connduit::serve(listener, state.clone()));
    (address, state)
}

async fn get(gateway: SocketAddr, path: &str) -> reqwest::Response {
    connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{gateway}{path}"))
        .send()
        .await
        .expect("the gateway answers")
}

fn counted(state: &AppState, code: &str) -> u64 {
    state
        .counters()
        .snapshot()
        .outcomes
        .iter()
        .find(|entry| entry.outcome == code)
        .map_or(0, |entry| entry.count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_reaches_a_tls_upstream_trusted_through_its_ca_file() {
    let secure = TlsUpstream::start("trusted", "localhost", "over tls").await;
    let (gateway, _) = start(config(
        vec![upstream("secure", &secure.url(), Some(&secure.ca_file))],
        vec![route("secure-api", "/api", "secure")],
    ))
    .await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("the body arrives"), "over tls");
    assert_eq!(secure.served(), 1);
}

/// Verification is on by default: without the CA the upstream is not trusted,
/// and the failure is a TLS failure, not a refused connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_untrusted_upstream_certificate_is_a_502_with_its_own_outcome() {
    let secure = TlsUpstream::start("untrusted", "localhost", "never").await;
    let (gateway, state) = start(config(
        vec![upstream("secure", &secure.url(), None)],
        vec![route("secure-api", "/api", "secure")],
    ))
    .await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(response.status(), 502);
    let body = response.text().await.expect("the error body arrives");
    assert!(body.contains("upstream_error"), "got: {body}");
    assert_eq!(
        secure.served(),
        0,
        "no request may cross a failed handshake"
    );

    assert_eq!(counted(&state, "upstream_tls"), 1);
    assert_eq!(counted(&state, "upstream_connect"), 0);
    assert_eq!(
        state.upstream().retries(),
        0,
        "a TLS failure is never retried"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_for_another_name_is_refused() {
    // Trusted issuer, but the certificate is not for `localhost`.
    let secure = TlsUpstream::start("wrong-name", "other.example", "never").await;
    let (gateway, state) = start(config(
        vec![upstream("secure", &secure.url(), Some(&secure.ca_file))],
        vec![route("secure-api", "/api", "secure")],
    ))
    .await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(response.status(), 502);
    assert_eq!(secure.served(), 0);
    assert_eq!(counted(&state, "upstream_tls"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_certificate_is_refused() {
    let secure = TlsUpstream::start_with("expired", "never", |parameters| {
        parameters.not_before = rcgen::date_time_ymd(2000, 1, 1);
        parameters.not_after = rcgen::date_time_ymd(2001, 1, 1);
    })
    .await;
    let (gateway, state) = start(config(
        vec![upstream("secure", &secure.url(), Some(&secure.ca_file))],
        vec![route("secure-api", "/api", "secure")],
    ))
    .await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(response.status(), 502);
    assert_eq!(secure.served(), 0);
    assert_eq!(counted(&state, "upstream_tls"), 1);
}

/// A `ca_file` is trusted for the upstream that names it and for no other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ca_file_is_trusted_only_by_its_own_upstream() {
    let first = TlsUpstream::start("first", "localhost", "first").await;
    let second = TlsUpstream::start("second", "localhost", "second").await;

    let (gateway, state) = start(config(
        vec![
            // Trusts the first upstream's certificate, and reaches it.
            upstream("first", &first.url(), Some(&first.ca_file)),
            // Reaches the second upstream but was given the first one's CA.
            upstream("mismatched", &second.url(), Some(&first.ca_file)),
            // Reaches the first upstream with no CA of its own.
            upstream("bare", &first.url(), None),
        ],
        vec![
            route("first-api", "/first", "first"),
            route("mismatched-api", "/mismatched", "mismatched"),
            route("bare-api", "/bare", "bare"),
        ],
    ))
    .await;

    let trusted = get(gateway, "/first/x").await;
    assert_eq!(trusted.status(), 200);
    assert_eq!(trusted.text().await.expect("the body arrives"), "first");

    assert_eq!(get(gateway, "/mismatched/x").await.status(), 502);
    assert_eq!(
        get(gateway, "/bare/x").await.status(),
        502,
        "another upstream's CA must not leak into the default trust"
    );

    assert_eq!(second.served(), 0);
    assert_eq!(counted(&state, "upstream_tls"), 2);
}

/// A plaintext upstream next to a TLS one behaves exactly as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plaintext_upstream_is_unaffected() {
    let plain = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a plaintext upstream");
    let plain_address = plain.local_addr().expect("read the address");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = plain.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 2048];
                let _ = socket.read(&mut buffer).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nplain",
                    )
                    .await;
            });
        }
    });

    let secure = TlsUpstream::start("mixed", "localhost", "secure").await;
    let (gateway, _) = start(config(
        vec![
            upstream("plain", &format!("http://{plain_address}"), None),
            upstream("secure", &secure.url(), Some(&secure.ca_file)),
        ],
        vec![
            route("plain-api", "/plain", "plain"),
            route("secure-api", "/secure", "secure"),
        ],
    ))
    .await;

    let plain_response = get(gateway, "/plain/x").await;
    assert_eq!(plain_response.status(), 200);
    assert_eq!(plain_response.text().await.expect("the body"), "plain");

    let secure_response = get(gateway, "/secure/x").await;
    assert_eq!(secure_response.status(), 200);
    assert_eq!(secure_response.text().await.expect("the body"), "secure");
}
