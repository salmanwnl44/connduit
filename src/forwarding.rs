//! Upstream HTTP client and request construction.
//!
//! The client and the target-URI builder exist so far. Header filtering, body
//! streaming, and the response-header deadline arrive in the following M04
//! issues.

use http::Uri;
use reqwest::Client;
use url::Url;

use http::header::{
    CONNECTION, CONTENT_LENGTH, HOST, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER,
    TRANSFER_ENCODING, UPGRADE, VIA,
};
use http::{HeaderMap, HeaderName, HeaderValue};
use std::time::Duration;

/// The production deadline: from dispatch until upstream response headers.
pub const UPSTREAM_HEADER_TIMEOUT: Duration = Duration::from_secs(10);

/// A failure while executing a request against an upstream.
#[derive(Debug, thiserror::Error)]
pub enum UpstreamError {
    /// The upstream did not produce response headers before the deadline.
    #[error("upstream did not return response headers within {0:?}")]
    Timeout(Duration),
    /// The request failed before response headers were received.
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
}

impl Upstream {
    /// Uses the production deadline.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self {
            client,
            header_timeout: UPSTREAM_HEADER_TIMEOUT,
        }
    }

    /// Uses a custom deadline, for tests that must not wait ten seconds.
    #[must_use]
    pub fn with_header_timeout(client: Client, header_timeout: Duration) -> Self {
        Self {
            client,
            header_timeout,
        }
    }

    /// Returns the shared client.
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
            Ok(Err(error)) => Err(UpstreamError::Transport(error)),
            Err(_) => Err(UpstreamError::Timeout(self.header_timeout)),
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

/// Builds the one client used for every upstream request.
///
/// # Configuration
///
/// - **Redirects disabled.** A gateway must not silently rewrite a request; a
///   `3xx` from the upstream is a response, not an instruction.
/// - **No total timeout.** Reqwest's total timeout covers body consumption and
///   would truncate a long stream. The response-header deadline is applied
///   around the request dispatch instead (M04-05).
/// - **Pooling left at its defaults**, which keep idle connections alive and
///   reuse them. Creating a client per request would discard that.
///
/// # Errors
///
/// Returns the builder error when the client cannot be constructed, for example
/// when the platform TLS backend fails to initialise.
pub fn build_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Combines a configured origin with an incoming origin-form target.
///
/// # Why this does not use `Url::join`
///
/// `Url::join` resolves the target as a relative reference, which rewrites dot
/// segments: `/a/../b` becomes `/b`. A proxy must forward exactly the path it was
/// given, so the scheme and authority are prepended as text and the result is
/// parsed as an [`Uri`], which preserves the path and query byte for byte.
///
/// # Errors
///
/// Returns [`ForwardError::NotOriginForm`] when the target does not start with
/// `/`, and [`ForwardError::InvalidUri`] when the combined value cannot be
/// parsed.
pub fn build_upstream_uri(origin: &Url, path_and_query: &str) -> Result<Uri, ForwardError> {
    // `//host/path` is authority-form and would move the host if concatenated.
    if !path_and_query.starts_with('/') || path_and_query.starts_with("//") {
        return Err(ForwardError::NotOriginForm(path_and_query.to_owned()));
    }

    let authority = origin.authority();
    let mut target =
        String::with_capacity(origin.scheme().len() + 3 + authority.len() + path_and_query.len());
    target.push_str(origin.scheme());
    target.push_str("://");
    target.push_str(authority);
    target.push_str(path_and_query);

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
/// `Content-Length` is included even though it is technically end-to-end: the
/// body adapters re-frame the stream, so a copied length would describe the
/// wrong bytes.
fn is_hop_by_hop(name: &HeaderName) -> bool {
    name == CONNECTION
        || name == keep_alive()
        || name == PROXY_AUTHENTICATE
        || name == PROXY_AUTHORIZATION
        || name == proxy_connection()
        || name == TE
        || name == TRAILER
        || name == TRANSFER_ENCODING
        || name == CONTENT_LENGTH
        || name == UPGRADE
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

/// Filters inbound request headers before forwarding.
///
/// Drops hop-by-hop headers, every header nominated by `Connection`, and the
/// inbound `Host`, then appends `Via`. The upstream authority comes from
/// configuration, never from the client.
#[must_use]
pub fn filter_request_headers(headers: &HeaderMap) -> HeaderMap {
    let mut filtered = filter(headers, true);
    with_via(&mut filtered, headers);
    filtered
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
        if is_hop_by_hop(name) {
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

    filtered
}

/// Wraps an inbound body as a streaming upstream body.
///
/// The body is never collected: [`reqwest::Body::wrap_stream`] forwards each
/// chunk as it arrives, so memory use is bounded by the chunk size rather than
/// the request size. The outbound request therefore has no `Content-Length` and
/// uses chunked framing.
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
        ForwardError, build_client, build_upstream_uri, filter_request_headers,
        filter_response_headers, stream_body,
    };
    use http::{
        HeaderMap, HeaderValue,
        header::{CONTENT_TYPE, HOST, VIA},
    };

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

    // ---------- target construction ----------

    #[test]
    fn maps_the_root_path() {
        let uri = build_upstream_uri(&origin(), "/").expect("the root target builds");

        assert_eq!(uri.to_string(), "http://127.0.0.1:3001/");
    }

    #[test]
    fn maps_a_non_root_path() {
        let uri = build_upstream_uri(&origin(), "/api/users/7").expect("the target builds");

        assert_eq!(uri.path(), "/api/users/7");
        assert_eq!(uri.host(), Some("127.0.0.1"));
        assert_eq!(uri.port_u16(), Some(3001));
    }

    #[test]
    fn preserves_the_query_string() {
        let uri = build_upstream_uri(&origin(), "/api/users?x=1&y=two").expect("the target builds");

        assert_eq!(uri.path(), "/api/users");
        assert_eq!(uri.query(), Some("x=1&y=two"));
    }

    #[test]
    fn preserves_encoded_characters_without_decoding() {
        let uri = build_upstream_uri(&origin(), "/api/us%65rs?q=%2F").expect("the target builds");

        assert_eq!(uri.path(), "/api/us%65rs");
        assert_eq!(uri.query(), Some("q=%2F"));
    }

    #[test]
    fn preserves_dot_segments_instead_of_resolving_them() {
        // `Url::join` would collapse this to `/admin`; a proxy must not.
        let uri = build_upstream_uri(&origin(), "/api/../admin").expect("the target builds");

        assert_eq!(uri.path(), "/api/../admin");
    }

    #[test]
    fn preserves_empty_segments() {
        let uri = build_upstream_uri(&origin(), "/api//users").expect("the target builds");

        assert_eq!(uri.path(), "/api//users");
    }

    #[test]
    fn rejects_an_absolute_form_target() {
        let error = build_upstream_uri(&origin(), "http://evil.example/steal")
            .expect_err("absolute-form must be rejected");

        assert!(
            matches!(error, ForwardError::NotOriginForm(_)),
            "got {error}"
        );
    }

    #[test]
    fn rejects_an_authority_form_target() {
        let error = build_upstream_uri(&origin(), "//evil.example/steal")
            .expect_err("authority-form must be rejected");

        assert!(
            matches!(error, ForwardError::NotOriginForm(_)),
            "got {error}"
        );
    }

    #[test]
    fn rejects_a_relative_target() {
        let error = build_upstream_uri(&origin(), "api/users")
            .expect_err("a relative target must be rejected");

        assert!(
            matches!(error, ForwardError::NotOriginForm(_)),
            "got {error}"
        );
    }

    #[test]
    fn the_client_cannot_choose_the_host() {
        // Even a path that looks like an authority keeps the configured host.
        let uri = build_upstream_uri(&origin(), "/@evil.example/steal").expect("the target builds");

        assert_eq!(uri.host(), Some("127.0.0.1"));
        assert_eq!(uri.authority().map(|a| a.as_str()), Some("127.0.0.1:3001"));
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
        assert_eq!(
            remaining,
            ["via"],
            "only the appended Via entry should survive, got {filtered:?}"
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
    fn does_not_forward_the_inbound_host() {
        let filtered = filter_request_headers(&headers(&[("host", "evil.example")]));

        assert!(!filtered.contains_key(HOST));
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
