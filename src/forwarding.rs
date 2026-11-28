//! Upstream HTTP client and forwarding.
//!
//! Only the client exists so far. Request construction, header filtering, body
//! streaming, and the response-header deadline arrive in the following M04
//! issues.

use reqwest::Client;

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

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::http::header::LOCATION;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use super::build_client;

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

        // Two sequential requests on one client; both succeed, which is what the
        // shared client in `AppState` relies on.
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
}
