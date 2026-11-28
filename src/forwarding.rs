//! Upstream HTTP client and request construction.
//!
//! The client and the target-URI builder exist so far. Header filtering, body
//! streaming, and the response-header deadline arrive in the following M04
//! issues.

use http::Uri;
use reqwest::Client;
use url::Url;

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

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::http::header::LOCATION;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use super::{ForwardError, build_client, build_upstream_uri};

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
}
