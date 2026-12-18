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
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

mod support;

/// A throwaway certificate and the key that signed it.
///
/// Held apart from the listener so a second listener can present the same
/// certificate. Two backends presenting one certificate are trusted by one
/// `ca_file`, which is what the asymmetric-trust test needs: without it the
/// second backend's certificate would be rejected for its own reasons and the
/// test would pass whether trust leaked between targets or not.
#[derive(Clone)]
struct Identity {
    /// The certificate as PEM, which is also the bundle that trusts it.
    pem: String,
    der: CertificateDer<'static>,
    key_der: Vec<u8>,
}

/// A TLS upstream that answers every request with a fixed body.
struct TlsUpstream {
    address: SocketAddr,
    /// The PEM file a gateway must trust to reach this upstream.
    ca_file: PathBuf,
    /// Requests that completed a handshake and were read.
    served: Arc<AtomicUsize>,
    directory: PathBuf,
    /// Kept so [`TlsUpstream::sibling`] can present the same certificate.
    identity: Identity,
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

        Self::serve(
            label,
            body,
            Identity {
                pem: certificate.pem(),
                der: certificate.der().clone(),
                key_der: key.serialize_der(),
            },
        )
        .await
    }

    /// Starts a second listener presenting this upstream's certificate.
    ///
    /// The sibling is therefore trusted by this upstream's `ca_file` as well as
    /// its own. A client carrying the first target's roots would reach it, so a
    /// test that expects the sibling to be refused fails the moment a target
    /// without a `ca_file` inherits a sibling's roots.
    async fn sibling(&self, label: &str, body: &'static str) -> Self {
        Self::serve(label, body, self.identity.clone()).await
    }

    /// Binds a listener that presents `identity` and answers with `body`.
    async fn serve(label: &str, body: &'static str, identity: Identity) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "connduit-tls-upstream-{}-{label}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create the temporary directory");
        let ca_file = directory.join("ca.pem");
        std::fs::write(&ca_file, &identity.pem).expect("write the CA file");

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![identity.der.clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone())),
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
            identity,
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
    upstream_with_targets(id, &[(url, ca_file)])
}

/// An upstream with several targets, each with its own optional `ca_file`.
///
/// The targets keep the order given, which is the order rotation visits them.
fn upstream_with_targets(id: &str, targets: &[(&str, Option<&PathBuf>)]) -> ValidatedUpstream {
    ValidatedUpstream {
        id: id.to_owned(),
        targets: targets
            .iter()
            .map(|(url, ca_file)| ValidatedTarget {
                url: url::Url::parse(url).expect("the upstream URL parses"),
                ca: ca_file.map(|path| connduit::tls::load_roots(path).expect("the CA file loads")),
            })
            .collect(),
        preserve_host: false,
        max_in_flight: None,
        queue_wait: Duration::ZERO,
    }
}

/// Starts a plaintext backend that answers every request with `body`.
async fn plaintext_backend(body: &'static str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a plaintext upstream");
    let address = listener.local_addr().expect("read the address");

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 2048];
                let _ = socket.read(&mut buffer).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });

    address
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
    let clients = connduit::forwarding::clients_for_targets(
        &config.upstreams,
        config.timeouts.upstream_connect,
    )
    .expect("the per-target clients build");
    let default = connduit::forwarding::build_client().expect("the default client builds");
    let state = AppState::new(config, default).with_target_clients(clients);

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
    let plain_address = plaintext_backend("plain").await;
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

/// Target 2's own `ca_file` is the one used when target 2 is dialled.
///
/// Target 1 is plaintext and names no bundle, so a client keyed by upstream was
/// built from `targets.first()` -- no extra roots at all -- and target 2's
/// certificate was rejected however its own `ca_file` read. Keyed by target,
/// the request that dials target 2 carries target 2's roots.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_targets_own_ca_file_is_used_when_that_target_is_dialled() {
    let plain = plaintext_backend("plain").await;
    let secure = TlsUpstream::start("second-target", "localhost", "over tls").await;
    let (plain_url, secure_url) = (format!("http://{plain}"), secure.url());

    let (gateway, state) = start(config(
        vec![upstream_with_targets(
            "mixed",
            &[(&plain_url, None), (&secure_url, Some(&secure.ca_file))],
        )],
        vec![route("mixed-api", "/api", "mixed")],
    ))
    .await;

    // Rotation starts at target 1 and these requests are sequential, so the
    // second one is the request that dials target 2.
    let first = get(gateway, "/api/users").await;
    assert_eq!(first.status(), 200);
    assert_eq!(first.text().await.expect("the body arrives"), "plain");

    let second = get(gateway, "/api/users").await;
    assert_eq!(
        second.status(),
        200,
        "target 2 must be dialled with its own ca_file, not with target 1's"
    );
    assert_eq!(second.text().await.expect("the body arrives"), "over tls");
    assert_eq!(secure.served(), 1);
    assert_eq!(counted(&state, "upstream_tls"), 0);
}

/// Two targets of one upstream naming **different** `ca_file` values each get
/// their own trust.
///
/// Each backend's certificate is its own trust anchor, so neither bundle
/// verifies the other's certificate: both requests succeed only if each target
/// was dialled with a client built from that target's roots. This is the
/// configuration validation refused until per-target keying existed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_targets_with_different_ca_files_each_get_their_own_trust() {
    let first = TlsUpstream::start("different-first", "localhost", "first").await;
    let second = TlsUpstream::start("different-second", "localhost", "second").await;
    let (first_url, second_url) = (first.url(), second.url());

    let (gateway, state) = start(config(
        vec![upstream_with_targets(
            "pair",
            &[
                (&first_url, Some(&first.ca_file)),
                (&second_url, Some(&second.ca_file)),
            ],
        )],
        vec![route("pair-api", "/api", "pair")],
    ))
    .await;

    let one = get(gateway, "/api/users").await;
    assert_eq!(one.status(), 200);
    assert_eq!(one.text().await.expect("the body arrives"), "first");

    let two = get(gateway, "/api/users").await;
    assert_eq!(two.status(), 200);
    assert_eq!(two.text().await.expect("the body arrives"), "second");

    assert_eq!(first.served(), 1);
    assert_eq!(second.served(), 1);
    assert_eq!(counted(&state, "upstream_tls"), 0);
}

/// The asymmetric case: target 1 names a `ca_file`, target 2 names none.
///
/// Both backends present the **same** certificate, so target 1's bundle would
/// verify target 2 as well. Target 2 must still be refused: it asked for no
/// extra roots, so it is dialled with the shared client and the platform trust
/// store alone. Falling back to the upstream's override client instead -- the
/// trust-scope hole the validation guard stood in for -- answers `200` here,
/// which is why this test is the one that proves the fix.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_without_a_ca_file_does_not_inherit_a_siblings_roots() {
    let trusted = TlsUpstream::start("asymmetric-trusted", "localhost", "trusted").await;
    let bare = trusted.sibling("asymmetric-bare", "bare").await;
    let (trusted_url, bare_url) = (trusted.url(), bare.url());

    let (gateway, state) = start(config(
        vec![upstream_with_targets(
            "asymmetric",
            &[(&trusted_url, Some(&trusted.ca_file)), (&bare_url, None)],
        )],
        vec![route("asymmetric-api", "/api", "asymmetric")],
    ))
    .await;

    let allowed = get(gateway, "/api/users").await;
    assert_eq!(allowed.status(), 200);
    assert_eq!(allowed.text().await.expect("the body arrives"), "trusted");

    let refused = get(gateway, "/api/users").await;
    assert_eq!(
        refused.status(),
        502,
        "a target naming no ca_file must not be verified against a sibling's roots"
    );
    assert_eq!(bare.served(), 0, "no request may cross a failed handshake");
    assert_eq!(counted(&state, "upstream_tls"), 1);
}

/// A fail-over dials the second target with the **second** target's roots.
///
/// This is the trust claim the cross-target fail-over of ADR-0022 rests on.
/// Fail-over switches the target in the middle of one request, so the executor
/// has to be resolved again for the attempt that actually dials -- `#412` keyed
/// the clients per target, and resolving once before the retry loop would undo
/// that for exactly this path.
///
/// The two targets carry *different* trust: target 1 names its own bundle,
/// target 2 names another, and neither bundle verifies the other's certificate.
/// Target 1 refuses the connection, so nothing is sent there and the request
/// moves to target 2. Dialled with target 1's client -- whose roots were added
/// to the platform trust store rather than replacing it -- target 2's
/// certificate is unknown and the answer is `502 upstream_tls`. The `200` here
/// is therefore only reachable if the second attempt used the second target's
/// own roots.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failover_dials_the_second_target_with_its_own_roots() {
    // Started only for its bundle: this backend is never dialled, because the
    // first target's address is one nothing answers on. Its `ca_file` is a
    // trust anchor unrelated to the second target's, which is the whole point.
    let other_roots = TlsUpstream::start("failover-roots", "localhost", "never").await;
    let second = TlsUpstream::start("failover-second", "localhost", "second").await;
    let second_url = second.url();
    // Port 1 is privileged: no test can bind it and none can be handed it, so
    // the connection is refused rather than answered by something else. This is
    // the convention `tests/failover_tests.rs` uses for the same purpose.
    let refused = "https://localhost:1/".to_owned();

    let (gateway, state) = start(config(
        vec![upstream_with_targets(
            "failover",
            &[
                (&refused, Some(&other_roots.ca_file)),
                (&second_url, Some(&second.ca_file)),
            ],
        )],
        vec![route("failover-api", "/api", "failover")],
    ))
    .await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(
        response.status(),
        200,
        "the fail-over must dial target 2 with target 2's roots, not target 1's"
    );
    assert_eq!(response.text().await.expect("the body arrives"), "second");
    assert_eq!(second.served(), 1);
    assert_eq!(
        counted(&state, "upstream_tls"),
        0,
        "a handshake refused here means the second target was dialled with the \
         first target's trust configuration"
    );
    assert_eq!(
        state.upstream().retries(),
        1,
        "the fail-over spends exactly the one attempt ADR-0022 allows"
    );
    assert_eq!(
        other_roots.served(),
        0,
        "the backend that lent its bundle must never be reached"
    );
}

/// A target that names no `ca_file` gets no client, and so no pool, of its own.
///
/// It needs nothing beyond the platform roots, so a second connection pool
/// would be pure cost; absence from the map is also what makes its fallback the
/// shared client rather than a sibling's.
#[tokio::test]
async fn a_target_without_a_ca_file_builds_no_client_of_its_own() {
    let secure = TlsUpstream::start("pools", "localhost", "over tls").await;
    let secure_url = secure.url();

    // No request is sent here: this asserts which clients exist.
    let upstreams = vec![
        upstream_with_targets(
            "mixed",
            &[
                ("http://plain.internal", None),
                (&secure_url, Some(&secure.ca_file)),
            ],
        ),
        upstream_with_targets("bare", &[("http://other.internal", None)]),
    ];

    let clients = connduit::forwarding::clients_for_targets(&upstreams, Duration::from_secs(1))
        .expect("the per-target clients build");

    let keyed = |url: &str| {
        url::Url::parse(url)
            .expect("the target URL parses")
            .to_string()
    };

    assert!(
        !clients.contains_key("bare"),
        "an upstream whose targets all name no ca_file needs no entry"
    );
    let mixed = clients
        .get("mixed")
        .expect("the upstream with a ca_file is keyed");
    assert_eq!(
        mixed.len(),
        1,
        "only the target that named a ca_file gets a client"
    );
    assert!(mixed.contains_key(&keyed(&secure_url)));
    assert!(
        !mixed.contains_key(&keyed("http://plain.internal")),
        "a target with no ca_file must not build a redundant pool"
    );
}

/// The configured response-header deadline reaches the executor a target's own
/// client is built into.
///
/// `Upstream::with_client` is what makes a per-target executor, and it carries
/// `header_timeout` across. Replacing that with the built-in default passed all
/// 550 tests, because every other test in this file takes `Timeouts::default()`
/// and so cannot tell the configured value from the default one. What it costs
/// is quiet: an operator who tightens `upstream_ttfb` gets it everywhere except
/// on the targets that carry their own `ca_file`, which are the ones reached
/// over a network they do not control.
///
/// The deadline is `Duration::ZERO` rather than a small value, so nothing here
/// depends on how fast the machine is: a deadline of zero has already expired
/// when the first poll returns `Pending`, and a real round trip always does.
/// With the fault in place the deadline is `UPSTREAM_HEADER_TIMEOUT` instead,
/// which is ten seconds, and the target answers inside it: the assertion reads
/// `200` where it wanted `504`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_targets_own_client_keeps_the_configured_header_deadline() {
    // The label names a temporary directory holding this fixture's CA file,
    // which its Drop removes: two fixtures sharing a label share a directory,
    // and the first to finish deletes the other's roots. Every label in this
    // file is therefore distinct.
    let secure = TlsUpstream::start("header-deadline", "localhost", "over tls").await;
    let mut settings = config(
        vec![upstream("secure", &secure.url(), Some(&secure.ca_file))],
        vec![route("secure-api", "/api", "secure")],
    );
    settings.timeouts.upstream_ttfb = Duration::ZERO;

    let (gateway, state) = start(settings).await;

    let response = get(gateway, "/api/users").await;

    assert_eq!(
        response.status(),
        504,
        "the configured deadline is zero, so this target cannot answer in time"
    );
    assert_eq!(
        counted(&state, "upstream_timeout"),
        1,
        "the outcome names the response-header deadline"
    );
}

/// A configuration file that removes itself when the test ends.
struct TempConfig(PathBuf);

impl TempConfig {
    fn new(name: &str, contents: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "connduit-tls-upstream-{}-{name}.toml",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write the temporary config");
        Self(path)
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A configuration naming one `https` target and the `ca_file` that trusts it.
///
/// TOML literal strings, because a Windows path is full of backslashes and a
/// basic string would read them as escapes.
fn config_toml(
    public: SocketAddr,
    admin: SocketAddr,
    url: &str,
    ca_file: &std::path::Path,
) -> String {
    format!(
        r#"version = 2

[[listeners]]
name = "public"
address = "{public}"

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "60s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "{admin}"

[[upstreams]]
id = "secure"
[[upstreams.targets]]
url = "{url}"
ca_file = '{ca}'

[[routes]]
id = "secure-api"
methods = ["GET"]
upstream = "secure"
[routes.match]
path_type = "prefix"
path = "/api"
"#,
        ca = ca_file.display()
    )
}

/// A target that carries its own trust roots is reached through `run`, not
/// only through a hand-built `AppState`.
///
/// Every other test here builds `AppState` directly, so none of them runs
/// `run`'s own line -- `.with_target_clients(target_clients)`. Dropping it
/// passed the whole suite (L28 in `docs/engineering/MUTATION_PASSES.md`):
/// `upstream_for` then falls back to the default client for every target, and
/// a target with its own `ca_file` silently loses its roots. That is a
/// configuration that works in a unit test and fails in production, which is
/// the worst shape a gap can have.
///
/// `run` binds its listeners and serves, so it is driven as a task and the
/// request is the signal that start-up finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_gives_a_target_with_its_own_ca_file_a_client_that_trusts_it() {
    let secure = TlsUpstream::start("run-targets", "localhost", "over tls").await;
    let public = support::free_address();
    let admin = support::free_address();
    let config = TempConfig::new(
        "run-targets",
        &config_toml(public, admin, &secure.url(), &secure.ca_file),
    );

    let path = config.0.clone();
    let mut gateway = tokio::spawn(async move { connduit::run(&path).await });

    // Retry until the listener is up. A failed connect means `run` has not
    // bound yet; `run` having returned means it never will, and
    // `StartupError` says why -- without this the failure would be a
    // connection refused with no reason attached (#428, #420).
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if gateway.is_finished() {
            match (&mut gateway)
                .await
                .expect("the gateway task did not panic")
            {
                Err(error) => panic!("the gateway did not start: {error}"),
                Ok(()) => panic!("the gateway returned before it served anything"),
            }
        }
        if tokio::net::TcpStream::connect(public).await.is_ok() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the gateway never listened on {public}"
        );
        tokio::task::yield_now().await;
    }

    let response = get(public, "/api/users").await;

    assert_eq!(
        response.status(),
        200,
        "a target with its own ca_file must be reached through run"
    );
    assert_eq!(response.text().await.expect("the body arrives"), "over tls");
    assert_eq!(secure.served(), 1);

    gateway.abort();
}
