//! Upstream HTTP client, target construction, header policy, and body streaming.
//!
//! The client is built once and shared. Target construction takes the normalized
//! path, header filtering enforces the hop-by-hop and forwarding contract, and
//! bodies are wrapped as streams in both directions.

use http::Uri;
use reqwest::Client;
use std::net::IpAddr;
use url::Url;

use http::header::{
    CONNECTION, CONTENT_LENGTH, HOST, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER,
    TRANSFER_ENCODING, UPGRADE, VIA,
};
use http::{HeaderMap, HeaderName, HeaderValue};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The response-header deadline [`Upstream::new`] uses when the caller has no
/// configuration. The binary takes the deadline from `timeouts.upstream_ttfb`.
pub const UPSTREAM_HEADER_TIMEOUT: Duration = Duration::from_secs(10);

/// The connect deadline used when no configuration is supplied.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// A failure while executing a request against an upstream.
#[derive(Debug, thiserror::Error)]
pub enum UpstreamError {
    /// The upstream did not produce response headers before the deadline.
    #[error("upstream did not return response headers within {0:?}")]
    Timeout(Duration),
    /// The TLS handshake with the upstream failed: its certificate was not
    /// trusted, was expired, was for another name, or the handshake broke.
    #[error("the TLS handshake with the upstream failed: {0}")]
    Tls(#[source] reqwest::Error),
    /// The connection was not established within `upstream_connect`.
    #[error("connecting to the upstream timed out: {0}")]
    ConnectTimeout(#[source] reqwest::Error),
    /// The connection could not be established: refused, unresolved, or reset
    /// before any request could be sent.
    #[error("could not connect to the upstream: {0}")]
    Connect(#[source] reqwest::Error),
    /// The request failed after connect but before response headers arrived.
    #[error("upstream request failed: {0}")]
    Transport(#[from] reqwest::Error),
}

/// Executes upstream requests with a response-header deadline.
///
/// The deadline covers connection setup, request transmission, and reception of
/// the response headers. It deliberately does **not** cover body consumption:
/// wrapping the whole exchange would cut a slow stream that is behaving
/// correctly.
#[derive(Debug, Clone)]
pub struct Upstream {
    client: Client,
    header_timeout: Duration,
    retries: Arc<AtomicU64>,
}

impl Upstream {
    /// Uses [`UPSTREAM_HEADER_TIMEOUT`], for callers without a configuration.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self {
            client,
            header_timeout: UPSTREAM_HEADER_TIMEOUT,
            retries: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Uses the given deadline; the gateway passes `timeouts.upstream_ttfb`.
    #[must_use]
    pub fn with_header_timeout(client: Client, header_timeout: Duration) -> Self {
        Self {
            client,
            header_timeout,
            retries: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The same executor with another client: the deadline and the retry
    /// counter are shared, the trust configuration is the client's own.
    #[must_use]
    pub fn with_client(&self, client: Client) -> Self {
        Self {
            client,
            header_timeout: self.header_timeout,
            retries: Arc::clone(&self.retries),
        }
    }

    /// Records that the one retry a request is allowed was attempted.
    ///
    /// Either kind: the stale-connection retry against the same target
    /// (ADR-0012) or the cross-target fail-over after a connect failure
    /// (ADR-0022). They share one budget, so this cannot be incremented twice
    /// for one request, and the count is therefore also the number of requests
    /// that needed a second attempt.
    pub fn record_retry(&self) {
        self.retries.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns how many retries this process has attempted.
    ///
    /// This is how `tests/retry_tests.rs` proves ADR-0012's contract: that a
    /// replayable request retries exactly once and that a request with a body,
    /// or a non-idempotent method, retries not at all. Those assertions need a
    /// count rather than a status, because both a retried success and an
    /// un-retried success answer `200`.
    ///
    /// It is deliberately not the operator-visible number. That one is
    /// `retries_total` in [`crate::telemetry::counters`], which is what
    /// `/stats` reports; this counter exists so a test can read the decision
    /// directly instead of inferring it (#358).
    #[must_use]
    pub fn retries(&self) -> u64 {
        self.retries.load(Ordering::Relaxed)
    }

    /// Returns the shared client.
    ///
    /// Public for one caller: [`crate::AppState::with_header_timeout`] rebuilds
    /// the executor around this client. That constructor is test-only, so this
    /// accessor is the whole of its production use -- which is why a mutation
    /// that replaces it with a default `reqwest::Client` survives the suite
    /// (#358). A default client has no redirect policy, no proxy exclusion and
    /// no configured trust, so the mutant is alarming and unkillable; it is
    /// recorded here rather than re-triaged on every run.
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Executes the request and returns the response once its headers arrive.
    ///
    /// The body is left unread, so the caller streams it outside the deadline.
    ///
    /// # Errors
    ///
    /// Returns [`UpstreamError::Timeout`] when headers do not arrive in time and
    /// [`UpstreamError::Transport`] for any other transport failure.
    pub async fn execute(
        &self,
        request: reqwest::Request,
    ) -> Result<reqwest::Response, UpstreamError> {
        match tokio::time::timeout(self.header_timeout, self.client.execute(request)).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => Err(
                match FailureClass::of(
                    error.is_connect(),
                    error.is_timeout(),
                    crate::tls::is_tls_failure(&error),
                ) {
                    FailureClass::ConnectTimeout => UpstreamError::ConnectTimeout(error),
                    FailureClass::Tls => UpstreamError::Tls(error),
                    FailureClass::Connect => UpstreamError::Connect(error),
                    FailureClass::Transport => UpstreamError::Transport(error),
                },
            ),
            Err(_) => Err(UpstreamError::Timeout(self.header_timeout)),
        }
    }
}

/// How a client error before response headers is classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureClass {
    /// The connect deadline expired: a timeout, answered `504`.
    ConnectTimeout,
    /// The TLS handshake failed: answered `502`, never retried.
    Tls,
    /// Refused, unresolved, or reset before send: answered `502`.
    Connect,
    /// Any other failure before response headers: answered `502`.
    Transport,
}

impl FailureClass {
    /// A connect timeout is both a connect error and a timeout. The timeout
    /// must win: the error model maps every timeout before response headers,
    /// "including connect timeout", to `504`.
    ///
    /// A TLS failure is its own class, so a bad certificate is not mistaken
    /// for an unreachable upstream. A handshake that runs out of time is still
    /// a timeout.
    fn of(is_connect: bool, is_timeout: bool, is_tls: bool) -> Self {
        match (is_connect, is_timeout, is_tls) {
            (true, true, _) => Self::ConnectTimeout,
            (_, _, true) => Self::Tls,
            (true, false, false) => Self::Connect,
            (false, _, false) => Self::Transport,
        }
    }
}

use axum::body::Body;

/// A failure while preparing a request for the upstream.
#[derive(Debug, thiserror::Error)]
pub enum ForwardError {
    /// The request target was not origin-form.
    ///
    /// Only a leading `/` is accepted. Absolute-form (`http://host/path`),
    /// authority-form, and asterisk-form are rejected: letting the client supply
    /// a host would let it choose the upstream.
    #[error("request target must be origin-form and begin with '/', got {0:?}")]
    NotOriginForm(String),
    /// The combined target is not a valid URI.
    #[error("invalid upstream URI: {0}")]
    InvalidUri(#[from] http::uri::InvalidUri),
}

/// A failure while building the upstream client.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The TLS configuration could not be prepared.
    #[error(transparent)]
    Tls(#[from] crate::tls::TlsError),
    /// The HTTP client rejected its configuration.
    #[error(transparent)]
    Http(#[from] reqwest::Error),
}

/// Builds the one client used for every upstream request.
///
/// # Configuration
///
/// - **Redirects disabled.** A gateway must not silently rewrite a request; a
///   `3xx` from the upstream is a response, not an instruction.
/// - **No total timeout.** Reqwest's total timeout covers body consumption and
///   would truncate a long stream. The response-header deadline is applied
///   around the request dispatch instead.
/// - **No proxy.** Proxy environment variables are ignored: an upstream
///   request goes to the configured target and nowhere else.
/// - **Pooling left at its defaults**, which keep idle connections alive and
///   reuse them. Creating a client per request would discard that.
/// - **TLS from [`crate::tls`].** The client receives a complete TLS
///   configuration with an explicit provider and the operating system's
///   roots, so it depends on no process-wide TLS state (ADR-0019).
///
/// # Errors
///
/// Returns [`ClientError`] when the TLS configuration or the client cannot be
/// built.
pub fn build_client() -> Result<Client, ClientError> {
    build_client_with_connect_timeout(DEFAULT_CONNECT_TIMEOUT)
}

/// Builds the client with an explicit connect deadline from configuration.
///
/// # Errors
///
/// Returns [`ClientError`] when the TLS configuration or the client cannot be
/// built.
pub fn build_client_with_connect_timeout(connect_timeout: Duration) -> Result<Client, ClientError> {
    build_client_with_roots(connect_timeout, None)
}

/// Builds a client that also trusts `roots`, for an upstream with a `ca_file`.
///
/// # Errors
///
/// Returns [`ClientError`] when the TLS configuration or the client cannot be
/// built.
pub fn build_client_with_roots(
    connect_timeout: Duration,
    roots: Option<&crate::tls::TrustRoots>,
) -> Result<Client, ClientError> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        // The target is the one in the configuration file. Without this the
        // client would read `HTTP_PROXY`, `HTTPS_PROXY`, and `ALL_PROXY` from
        // the environment and send every upstream request there instead.
        .no_proxy()
        .connect_timeout(connect_timeout)
        .use_preconfigured_tls(crate::tls::client_config_with(roots)?)
        .build()?)
}

/// Clients for the targets that carry their own trust roots, keyed by upstream
/// id and then by target URL.
pub type TargetClients =
    std::collections::HashMap<String, std::collections::HashMap<String, Client>>;

/// Builds one client for every target that has its own trust roots.
///
/// A target's `ca_file` must be trusted when dialling that target and nowhere
/// else, so the key is the target and not its upstream. The inner key is the
/// target URL, which is the target's identity within its upstream: validation
/// refuses two targets of one upstream naming the same origin, and the reload
/// fingerprint is keyed on the same value.
///
/// # Why a target without a `ca_file` is absent from the map
///
/// Such a target must use the *shared* client.
/// [`crate::tls::client_config_with`] **adds** a `ca_file`'s roots to the
/// platform set rather than replacing it, so dialling a target with a sibling
/// target's client would verify it against roots its operator never configured.
/// Absence from this map is what makes the fallback the shared client, and it
/// also means no second connection pool is built for a target that needs
/// nothing beyond the platform roots.
///
/// # Errors
///
/// Returns [`ClientError`] when a client cannot be built.
pub fn clients_for_targets(
    upstreams: &[crate::config::ValidatedUpstream],
    connect_timeout: Duration,
) -> Result<TargetClients, ClientError> {
    let mut clients = TargetClients::new();

    for upstream in upstreams {
        for target in &upstream.targets {
            let Some(roots) = target.ca.as_ref() else {
                continue;
            };

            clients.entry(upstream.id.clone()).or_default().insert(
                target.url.as_str().to_owned(),
                build_client_with_roots(connect_timeout, Some(roots))?,
            );
        }
    }

    Ok(clients)
}

/// Combines a configured origin with a normalized request path and query.
///
/// # Why this does not use `Url::join`
///
/// `Url::join` resolves the target as a relative reference and applies its own
/// rewriting. The path has already been normalized exactly once, so the scheme
/// and authority are prepended as text and the result is parsed as an [`Uri`],
/// which preserves the path and query byte for byte.
///
/// # Errors
///
/// Returns [`ForwardError::NotOriginForm`] when the path does not start with
/// `/` (impossible for a [`NormalizedPath`](crate::routing::NormalizedPath), kept as a guard), and
/// [`ForwardError::InvalidUri`] when the combined value cannot be parsed.
pub fn build_upstream_uri(
    origin: &Url,
    path: &crate::routing::NormalizedPath,
    query: Option<&str>,
) -> Result<Uri, ForwardError> {
    let path = path.as_str();

    if !path.starts_with('/') {
        return Err(ForwardError::NotOriginForm(path.to_owned()));
    }

    let authority = origin.authority();
    let query_length = query.map_or(0, |query| query.len() + 1);
    let mut target = String::with_capacity(
        origin.scheme().len() + 3 + authority.len() + path.len() + query_length,
    );
    target.push_str(origin.scheme());
    target.push_str("://");
    target.push_str(authority);
    target.push_str(path);

    if let Some(query) = query {
        target.push('?');
        target.push_str(query);
    }

    Ok(target.parse::<Uri>()?)
}

/// The `Via` entry this gateway appends.
const VIA_ENTRY: &str = "1.1 connduit";

/// `Proxy-Connection` is not a standard header, so it has no constant.
fn proxy_connection() -> HeaderName {
    HeaderName::from_static("proxy-connection")
}

/// `Keep-Alive` is hop-by-hop and has no dedicated constant in `http`.
fn keep_alive() -> HeaderName {
    HeaderName::from_static("keep-alive")
}

/// Returns `true` for headers that apply to a single connection only.
///
/// `Content-Length` is end-to-end and is handled by [`declared_length`].
fn is_hop_by_hop(name: &HeaderName) -> bool {
    name == CONNECTION
        || name == keep_alive()
        || name == PROXY_AUTHENTICATE
        || name == PROXY_AUTHORIZATION
        || name == proxy_connection()
        || name == TE
        || name == TRAILER
        || name == TRANSFER_ENCODING
        || name == UPGRADE
}

/// The message's declared length, when it may be forwarded as it is.
///
/// The gateway relays bodies unchanged, so a declared length still describes
/// the bytes that follow, and the HTTP library on the far side enforces it: a
/// body that ends early aborts the exchange instead of looking complete
/// (ADR-0015). The length is kept only when it is unambiguous: one decimal
/// value, and no `Transfer-Encoding`, which would mean the body was chunked.
fn declared_length(headers: &HeaderMap) -> Option<HeaderValue> {
    if headers.contains_key(TRANSFER_ENCODING) {
        return None;
    }

    let mut values = headers.get_all(CONTENT_LENGTH).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }

    let text = value.to_str().ok()?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok()?;

    Some(value.clone())
}

/// Parses every `Connection` value as a comma-separated list of header names.
///
/// Comparing the whole value against a string would miss `Connection:
/// keep-alive, X-Custom`, which must also drop `X-Custom`.
fn connection_tokens(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|token| HeaderName::from_bytes(token.trim().as_bytes()).ok())
        .collect()
}

/// Appends this gateway's `Via` entry, keeping any existing value.
fn with_via(headers: &mut HeaderMap, incoming: &HeaderMap) {
    let inherited: Vec<String> = incoming
        .get_all(VIA)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .map(str::to_owned)
        .collect();

    let value = if inherited.is_empty() {
        VIA_ENTRY.to_owned()
    } else {
        format!("{}, {VIA_ENTRY}", inherited.join(", "))
    };

    // The value is assembled from validated ASCII and a constant, so this
    // cannot fail; guard anyway rather than unwrapping on header input.
    if let Ok(value) = HeaderValue::from_str(&value) {
        headers.insert(VIA, value);
    }
}

/// What the request-header filter needs to know about its origin and target.
#[derive(Debug, Clone, Copy)]
pub struct ForwardContext<'a> {
    /// Configured upstream origin. Its authority becomes the `Host` unless the
    /// inbound value is preserved.
    pub target: &'a Url,
    /// Address of the client that connected.
    pub peer: IpAddr,
    /// Whether `peer` is a configured trusted proxy.
    pub trusted: bool,
    /// Whether the inbound `Host` is kept instead of rewritten.
    pub preserve_host: bool,
    /// How the client reached the gateway: plaintext or TLS.
    pub scheme: crate::listener::Scheme,
}

/// `X-Forwarded-For`, which has no constant in `http`.
fn x_forwarded_for() -> HeaderName {
    HeaderName::from_static("x-forwarded-for")
}

fn x_forwarded_proto() -> HeaderName {
    HeaderName::from_static("x-forwarded-proto")
}

fn x_forwarded_host() -> HeaderName {
    HeaderName::from_static("x-forwarded-host")
}

fn forwarded() -> HeaderName {
    HeaderName::from_static("forwarded")
}

/// Filters inbound request headers before forwarding.
///
/// Drops hop-by-hop headers, every header nominated by `Connection`, and the
/// inbound `Host`; then sets the upstream `Host`, generates forwarding
/// metadata, and appends `Via`.
///
/// Inbound `Forwarded` and `X-Forwarded-*` values are overwritten or removed
/// unless the peer is a trusted proxy, because an untrusted client must not be
/// able to claim an identity or a protocol it did not use. The same applies to
/// the conventional address headers in `CONVENTIONAL_ADDRESS_HEADERS`.
///
/// `Via` is appended to rather than replaced, whatever the peer: see
/// `with_forwarded` for why, and note that an untrusted client's `Via` entries
/// are unverified.
#[must_use]
pub fn filter_request_headers(headers: &HeaderMap, context: &ForwardContext<'_>) -> HeaderMap {
    let mut filtered = filter(headers, true);

    // Host policy: the configured target wins unless preservation is explicit.
    let host = if context.preserve_host {
        headers.get(HOST).cloned()
    } else {
        None
    };
    let host = host.or_else(|| authority_value(context.target));

    if let Some(host) = host {
        filtered.insert(HOST, host);
    }

    with_forwarded(&mut filtered, headers, context);
    with_via(&mut filtered, headers);
    filtered
}

/// Client-address headers that are conventions rather than standards.
///
/// A backend may read any of these as the client address, so an untrusted
/// client that sets one can claim an address it does not have. They are not a
/// complete list of such conventions and cannot be: that is why
/// `HTTP_CONTRACT.md` also states that a backend must not trust an address
/// header the gateway does not set itself.
const CONVENTIONAL_ADDRESS_HEADERS: [&str; 3] = ["x-real-ip", "true-client-ip", "x-client-ip"];

/// True for a header name that carries forwarding metadata a client supplied.
///
/// Underscores are folded to hyphens before matching, because the two
/// spellings are the same claim to some upstreams. CGI and FastCGI map a
/// header name to an environment variable by upper-casing it and replacing
/// `-` with `_`, so `X-Forwarded-For` and `X_Forwarded_For` both arrive as
/// `HTTP_X_FORWARDED_FOR` -- a PHP or CGI backend cannot tell them apart.
/// Matching only the hyphenated spelling would leave the underscore one to
/// pass through and be read as the real thing.
fn is_supplied_forwarding_metadata(name: &str) -> bool {
    let normalised = name.replace('_', "-");

    normalised.starts_with("x-forwarded-")
        || normalised == "forwarded"
        || CONVENTIONAL_ADDRESS_HEADERS
            .iter()
            .any(|known| *known == normalised)
}

/// Rewrites the forwarding metadata from what this hop actually observed.
fn with_forwarded(filtered: &mut HeaderMap, incoming: &HeaderMap, context: &ForwardContext<'_>) {
    // An untrusted client must not be able to supply forwarding metadata the
    // gateway does not set itself (GHSA-rjmc-4vp8-37w5). The whole
    // `x-forwarded-` prefix goes rather than a list of names, so
    // `X-Forwarded-Port`, `X-Forwarded-Server` and any convention nobody
    // enumerated are covered by the shape instead of by enumeration. The three
    // the gateway does set are re-inserted below from what this hop observed.
    //
    // `Via` is deliberately not removed here: RFC 9110 defines it, an
    // intermediary is expected to append its own entry, and a client that is
    // itself a proxy may legitimately send one. An untrusted client's entries
    // are therefore unverified, which `HTTP_CONTRACT.md` records.
    if !context.trusted {
        let supplied: Vec<_> = filtered
            .keys()
            .filter(|name| is_supplied_forwarding_metadata(name.as_str()))
            .cloned()
            .collect();
        for name in supplied {
            filtered.remove(&name);
        }
    }

    // A trusted proxy's existing list is extended; anything else starts fresh.
    let inherited = if context.trusted {
        incoming
            .get_all(x_forwarded_for())
            .iter()
            .filter_map(|value| value.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        String::new()
    };
    let forwarded_for = if inherited.is_empty() {
        context.peer.to_string()
    } else {
        format!("{inherited}, {}", context.peer)
    };
    if let Ok(value) = HeaderValue::from_str(&forwarded_for) {
        filtered.insert(x_forwarded_for(), value);
    }

    // The scheme the gateway observed on this connection is the truth,
    // whatever an untrusted client claimed. A trusted proxy may have terminated
    // TLS itself, so its value is kept.
    let observed = HeaderValue::from_static(context.scheme.as_str());
    let proto = if context.trusted {
        incoming
            .get(x_forwarded_proto())
            .cloned()
            .unwrap_or(observed)
    } else {
        observed
    };
    filtered.insert(x_forwarded_proto(), proto);

    // The host the client addressed, which is what a backend needs to build
    // absolute links. Trusted proxies may already have set it.
    let forwarded_host = if context.trusted {
        incoming
            .get(x_forwarded_host())
            .cloned()
            .or_else(|| incoming.get(HOST).cloned())
    } else {
        incoming.get(HOST).cloned()
    };
    if let Some(value) = forwarded_host {
        filtered.insert(x_forwarded_host(), value);
    }

    // RFC 7239 `Forwarded` is only meaningful from a proxy we trust.
    if !context.trusted {
        filtered.remove(forwarded());
    }
}

/// The configured target's authority as a header value.
fn authority_value(target: &Url) -> Option<HeaderValue> {
    HeaderValue::from_str(target.authority()).ok()
}

/// Filters upstream response headers before relaying them downstream.
#[must_use]
pub fn filter_response_headers(headers: &HeaderMap) -> HeaderMap {
    let mut filtered = filter(headers, false);
    with_via(&mut filtered, headers);
    filtered
}

/// Copies every header that may cross the proxy, preserving duplicates.
fn filter(headers: &HeaderMap, drop_host: bool) -> HeaderMap {
    let nominated = connection_tokens(headers);
    let mut filtered = HeaderMap::with_capacity(headers.len());

    for (name, value) in headers {
        if is_hop_by_hop(name) || name == CONTENT_LENGTH {
            continue;
        }
        if nominated.iter().any(|token| token == name) {
            continue;
        }
        if drop_host && name == HOST {
            continue;
        }
        filtered.append(name.clone(), value.clone());
    }

    let nominated_length = nominated.contains(&CONTENT_LENGTH);
    if let Some(length) = declared_length(headers).filter(|_| !nominated_length) {
        filtered.insert(CONTENT_LENGTH, length);
    }

    filtered
}

/// Wraps an inbound body as a streaming upstream body.
///
/// The body is never collected: [`reqwest::Body::wrap_stream`] forwards each
/// chunk as it arrives, so memory use is bounded by the chunk size rather than
/// the request size. The stream has no known size, so the outbound framing is
/// decided by the headers: a forwarded `Content-Length` is used as declared, and
/// without one the request is chunked.
pub fn stream_body(body: Body) -> reqwest::Body {
    reqwest::Body::wrap_stream(body.into_data_stream())
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::http::header::LOCATION;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use super::{
        FailureClass, ForwardContext, Upstream, UpstreamError, build_client, build_upstream_uri,
        filter_response_headers, stream_body,
    };
    use http::{
        HeaderMap, HeaderValue,
        header::{CONTENT_TYPE, HOST, VIA},
    };

    use crate::routing::NormalizedPath;

    fn path(raw: &str) -> NormalizedPath {
        NormalizedPath::parse(raw).expect("the test path is valid")
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                http::HeaderName::from_bytes(name.as_bytes()).expect("valid header name"),
                HeaderValue::from_str(value).expect("valid header value"),
            );
        }
        map
    }
    fn origin() -> url::Url {
        url::Url::parse("http://127.0.0.1:3001").expect("the test origin parses")
    }

    /// Calls the real filter with a default context, so existing cases stay
    /// focused on one header rule each.
    fn filter_request_headers(headers: &HeaderMap) -> HeaderMap {
        super::filter_request_headers(headers, &context())
    }

    fn context() -> ForwardContext<'static> {
        context_with(false, false)
    }

    fn context_with(trusted: bool, preserve_host: bool) -> ForwardContext<'static> {
        static TARGET: std::sync::OnceLock<url::Url> = std::sync::OnceLock::new();
        ForwardContext {
            target: TARGET.get_or_init(origin),
            peer: "127.0.0.1".parse().expect("the test peer parses"),
            trusted,
            preserve_host,
            scheme: crate::listener::Scheme::Http,
        }
    }

    async fn redirect_once() -> (String, tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route(
                "/from",
                get(|| async { (StatusCode::FOUND, [(LOCATION, "/to")]) }),
            )
            .route("/to", get(|| async { "reached" }));

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral port");
        let address = listener.local_addr().expect("read the local address");

        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (format!("http://{address}"), handle)
    }

    // ---------- client ----------

    #[test]
    fn builds_a_client() {
        assert!(build_client().is_ok());
    }

    #[tokio::test]
    async fn does_not_follow_redirects() {
        let (base, server) = redirect_once().await;

        let response = build_client()
            .expect("the client builds")
            .get(format!("{base}/from"))
            .send()
            .await
            .expect("the request completes");

        // With redirects enabled reqwest would follow to `/to` and report 200.
        assert_eq!(
            response.status(),
            StatusCode::FOUND,
            "a redirect must be surfaced to the caller, not followed"
        );

        server.abort();
    }

    #[tokio::test]
    async fn reuses_the_same_client_across_requests() {
        let (base, server) = redirect_once().await;
        let client = build_client().expect("the client builds");

        for _ in 0..2 {
            let response = client
                .get(format!("{base}/to"))
                .send()
                .await
                .expect("the request completes");
            assert_eq!(response.status(), StatusCode::OK);
        }

        server.abort();
    }

    #[tokio::test]
    async fn a_refused_connection_is_classified_as_connect() {
        let upstream = Upstream::new(build_client().expect("the client builds"));
        let request = reqwest::Request::new(
            http::Method::GET,
            "http://127.0.0.1:1/".parse().expect("the test URI parses"),
        );

        match upstream.execute(request).await {
            Err(UpstreamError::Connect(_)) => {}
            other => panic!("expected a connect error, got {other:?}"),
        }
    }

    /// Regression for #201: a connect timeout was classified as a connect
    /// failure and answered `502`.
    #[test]
    fn a_connect_timeout_is_a_timeout_not_a_connect_failure() {
        assert_eq!(
            FailureClass::of(true, true, false),
            FailureClass::ConnectTimeout
        );
        assert_eq!(FailureClass::of(true, false, false), FailureClass::Connect);
        assert_eq!(
            FailureClass::of(false, true, false),
            FailureClass::Transport
        );
        assert_eq!(
            FailureClass::of(false, false, false),
            FailureClass::Transport
        );

        // A TLS failure is its own class; a handshake that timed out is still
        // a timeout.
        assert_eq!(FailureClass::of(true, false, true), FailureClass::Tls);
        assert_eq!(FailureClass::of(false, false, true), FailureClass::Tls);
        assert_eq!(
            FailureClass::of(true, true, true),
            FailureClass::ConnectTimeout
        );
    }

    // ---------- target construction ----------

    #[test]
    fn maps_the_root_path() {
        let uri = build_upstream_uri(&origin(), &path("/"), None).expect("the root target builds");

        assert_eq!(uri.to_string(), "http://127.0.0.1:3001/");
    }

    #[test]
    fn maps_a_non_root_path() {
        let uri =
            build_upstream_uri(&origin(), &path("/api/users/7"), None).expect("the target builds");

        assert_eq!(uri.path(), "/api/users/7");
        assert_eq!(uri.host(), Some("127.0.0.1"));
        assert_eq!(uri.port_u16(), Some(3001));
    }

    #[test]
    fn preserves_the_query_string() {
        let uri = build_upstream_uri(&origin(), &path("/api/users"), Some("x=1&y=two"))
            .expect("the target builds");

        assert_eq!(uri.path(), "/api/users");
        assert_eq!(uri.query(), Some("x=1&y=two"));
    }

    #[test]
    fn preserves_encoded_characters_without_decoding() {
        let uri = build_upstream_uri(&origin(), &path("/api/us%65rs"), Some("q=%2F"))
            .expect("the target builds");

        assert_eq!(uri.path(), "/api/us%65rs");
        assert_eq!(uri.query(), Some("q=%2F"));
    }

    #[test]
    fn resolves_dot_segments_before_building() {
        // Normalization runs once, before this function: matching and forwarding
        // therefore agree on the target.
        let uri =
            build_upstream_uri(&origin(), &path("/api/../admin"), None).expect("the target builds");

        assert_eq!(uri.path(), "/admin");
    }

    #[test]
    fn preserves_empty_segments() {
        let uri =
            build_upstream_uri(&origin(), &path("/api//users"), None).expect("the target builds");

        assert_eq!(uri.path(), "/api//users");
    }

    #[test]
    fn the_client_cannot_choose_the_host() {
        // Even a path that looks like an authority keeps the configured host.
        let uri = build_upstream_uri(&origin(), &path("//evil.example/steal"), None)
            .expect("the target builds");

        assert_eq!(uri.host(), Some("127.0.0.1"));
        assert_eq!(uri.authority().map(|a| a.as_str()), Some("127.0.0.1:3001"));
        assert_eq!(uri.path(), "//evil.example/steal");
    }

    // ---------- header filtering ----------

    #[test]
    fn removes_every_hop_by_hop_header() {
        let filtered = filter_request_headers(&headers(&[
            ("connection", "keep-alive"),
            ("keep-alive", "timeout=5"),
            ("proxy-authenticate", "Basic"),
            ("proxy-authorization", "Basic abc"),
            ("proxy-connection", "keep-alive"),
            ("te", "trailers"),
            ("trailer", "Expires"),
            ("transfer-encoding", "chunked"),
            ("content-length", "42"),
            ("upgrade", "websocket"),
        ]));

        let remaining: Vec<&str> = filtered.keys().map(http::HeaderName::as_str).collect();
        let hop_by_hop = [
            "connection",
            "keep-alive",
            "proxy-authenticate",
            "proxy-authorization",
            "proxy-connection",
            "te",
            "trailer",
            "transfer-encoding",
            "content-length",
            "upgrade",
        ];

        assert!(
            remaining.iter().all(|name| !hop_by_hop.contains(name)),
            "a hop-by-hop header survived, got {filtered:?}"
        );
        assert_eq!(
            remaining.iter().filter(|name| **name == "via").count(),
            1,
            "exactly one Via entry is appended"
        );
        assert!(
            filtered.contains_key(HOST),
            "Host is rewritten, not simply dropped"
        );
    }

    #[test]
    fn removes_headers_nominated_by_connection() {
        let filtered = filter_request_headers(&headers(&[
            ("connection", "x-custom"),
            ("x-custom", "drop me"),
            ("accept", "application/json"),
        ]));

        assert!(!filtered.contains_key("x-custom"));
        assert_eq!(
            filtered.get("accept").expect("accept survives"),
            "application/json"
        );
    }

    #[test]
    fn parses_connection_as_a_token_list() {
        // The whole value is not "one token"; each name in the list is nominated.
        let filtered = filter_request_headers(&headers(&[
            ("connection", "keep-alive, X-First , x-second"),
            ("x-first", "1"),
            ("x-second", "2"),
            ("x-third", "3"),
        ]));

        assert!(!filtered.contains_key("x-first"));
        assert!(!filtered.contains_key("x-second"));
        assert!(filtered.contains_key("x-third"), "unnominated headers stay");
    }

    #[test]
    fn rewrites_the_inbound_host_to_the_target_authority() {
        let filtered = filter_request_headers(&headers(&[("host", "evil.example")]));

        assert_eq!(
            filtered.get(HOST).expect("Host is set"),
            "127.0.0.1:3001",
            "the configured target must win"
        );
    }

    #[test]
    fn preserves_the_inbound_host_when_configured() {
        let filtered = super::filter_request_headers(
            &headers(&[("host", "client.example")]),
            &context_with(false, true),
        );

        assert_eq!(filtered.get(HOST).expect("Host is set"), "client.example");
    }

    #[test]
    fn overwrites_forwarded_metadata_from_an_untrusted_peer() {
        let filtered = filter_request_headers(&headers(&[
            ("host", "client.example"),
            ("x-forwarded-for", "1.2.3.4"),
            ("x-forwarded-proto", "https"),
            ("forwarded", "for=1.2.3.4"),
        ]));

        assert_eq!(filtered.get("x-forwarded-for").expect("XFF"), "127.0.0.1");
        assert_eq!(filtered.get("x-forwarded-proto").expect("XFP"), "http");
        assert_eq!(
            filtered.get("x-forwarded-host").expect("XFH"),
            "client.example"
        );
        assert!(
            !filtered.contains_key("forwarded"),
            "an untrusted Forwarded header must not survive"
        );
    }

    #[test]
    fn the_observed_scheme_is_reported_for_a_tls_connection() {
        let mut context = context_with(false, false);
        context.scheme = crate::listener::Scheme::Https;

        // The client claims plaintext; the gateway saw TLS.
        let filtered = super::filter_request_headers(
            &headers(&[("host", "client.example"), ("x-forwarded-proto", "http")]),
            &context,
        );

        assert_eq!(filtered.get("x-forwarded-proto").expect("XFP"), "https");
    }

    #[test]
    fn extends_forwarded_metadata_from_a_trusted_peer() {
        let filtered = super::filter_request_headers(
            &headers(&[
                ("host", "client.example"),
                ("x-forwarded-for", "1.2.3.4"),
                ("x-forwarded-proto", "https"),
                ("forwarded", "for=1.2.3.4"),
            ]),
            &context_with(true, false),
        );

        assert_eq!(
            filtered.get("x-forwarded-for").expect("XFF"),
            "1.2.3.4, 127.0.0.1"
        );
        assert_eq!(filtered.get("x-forwarded-proto").expect("XFP"), "https");
        assert_eq!(filtered.get("forwarded").expect("Forwarded"), "for=1.2.3.4");
    }

    #[test]
    fn preserves_end_to_end_headers() {
        let filtered = filter_request_headers(&headers(&[
            ("accept", "text/plain"),
            ("authorization", "Bearer t"),
            ("content-type", "application/json"),
            ("x-request-id", "abc"),
        ]));

        for name in ["accept", "authorization", "content-type", "x-request-id"] {
            assert!(filtered.contains_key(name), "{name} must survive");
        }
    }

    #[test]
    fn appends_via_when_absent() {
        let filtered = filter_request_headers(&headers(&[("accept", "*/*")]));

        assert_eq!(filtered.get(VIA).expect("Via is added"), "1.1 connduit");
    }

    #[test]
    fn appends_via_to_an_existing_value() {
        let filtered = filter_request_headers(&headers(&[("via", "1.1 upstream-proxy")]));

        assert_eq!(
            filtered.get(VIA).expect("Via is present"),
            "1.1 upstream-proxy, 1.1 connduit"
        );
    }

    #[test]
    fn adds_exactly_one_via_entry_per_filter() {
        let filtered = filter_response_headers(&headers(&[("content-type", "text/plain")]));

        assert_eq!(filtered.get_all(VIA).iter().count(), 1);
    }

    #[test]
    fn the_response_filter_removes_hop_by_hop_headers() {
        let filtered = filter_response_headers(&headers(&[
            ("connection", "close"),
            ("content-length", "99"),
            ("transfer-encoding", "chunked"),
            ("content-type", "application/json"),
        ]));

        assert!(!filtered.contains_key("content-length"));
        assert!(!filtered.contains_key("transfer-encoding"));
        assert!(!filtered.contains_key("connection"));
        assert_eq!(
            filtered.get(CONTENT_TYPE).expect("content type survives"),
            "application/json"
        );
    }

    #[test]
    fn a_declared_length_survives_both_filters() {
        let request = filter_request_headers(&headers(&[("content-length", "42")]));
        let response = filter_response_headers(&headers(&[("content-length", "42")]));

        assert_eq!(request.get("content-length").expect("kept"), "42");
        assert_eq!(response.get("content-length").expect("kept"), "42");
    }

    #[test]
    fn an_ambiguous_or_malformed_length_is_dropped() {
        for case in [
            &[("content-length", "42"), ("transfer-encoding", "chunked")][..],
            &[("content-length", "42"), ("content-length", "42")][..],
            &[("content-length", "4 2")][..],
            &[("content-length", "+42")][..],
            &[("content-length", "")][..],
            &[("content-length", "99999999999999999999999")][..],
            &[("content-length", "42"), ("connection", "content-length")][..],
        ] {
            let filtered = filter_response_headers(&headers(case));
            assert!(
                !filtered.contains_key("content-length"),
                "{case:?} must not forward a length"
            );
        }
    }

    #[test]
    fn the_response_filter_keeps_set_cookie() {
        // `Set-Cookie` is end-to-end; dropping it would break the upstream.
        let filtered = filter_response_headers(&headers(&[("set-cookie", "a=1")]));

        assert!(filtered.contains_key("set-cookie"));
    }

    #[tokio::test]
    async fn streams_the_body_without_a_content_length() {
        use std::sync::{Arc, Mutex};

        use axum::body::{Body, Bytes};
        use axum::routing::post;
        use http::HeaderMap;

        type Captured = Arc<Mutex<Option<(HeaderMap, Bytes)>>>;

        let captured: Captured = Arc::new(Mutex::new(None));
        let store = Arc::clone(&captured);

        let app = Router::new().route(
            "/upload",
            post(move |headers: HeaderMap, body: Bytes| {
                let store = Arc::clone(&store);
                async move {
                    *store.lock().expect("the capture lock is not poisoned") =
                        Some((headers, body));
                    StatusCode::OK
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral port");
        let address = listener.local_addr().expect("read the local address");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let response = build_client()
            .expect("the client builds")
            .post(format!("http://{address}/upload"))
            .body(stream_body(Body::from("hello streaming world")))
            .send()
            .await
            .expect("the request completes");

        assert_eq!(response.status(), StatusCode::OK);

        let (headers, body) = captured
            .lock()
            .expect("the capture lock is not poisoned")
            .take()
            .expect("the upstream received the request");

        assert_eq!(body.as_ref(), b"hello streaming world");
        assert!(
            !headers.contains_key("content-length"),
            "a streamed body must not carry a content length"
        );
        assert_eq!(
            headers
                .get("transfer-encoding")
                .and_then(|value| value.to_str().ok()),
            Some("chunked"),
            "a streamed body must use chunked framing"
        );

        server.abort();
    }
}
