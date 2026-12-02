//! The administration listener: liveness, readiness, and read-only statistics.
//!
//! It is a separate listener on purpose. Readiness must stay observable while
//! the public listener drains, and an administration endpoint must never be
//! reachable through the proxy.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::telemetry::counters::{Counters, Snapshot};
use tokio::net::TcpListener;

/// Shared readiness flag.
///
/// It is set to draining **before** the shutdown signal reaches the public
/// listener, so `readyz` never reports ready while new work is being refused.
#[derive(Debug, Clone)]
pub struct Readiness(Arc<AtomicBool>);

impl Readiness {
    /// Starts ready: the process is accepting.
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }

    /// Marks the process as draining. Readiness is one-way.
    pub fn set_draining(&self) {
        self.0.store(false, Ordering::SeqCst);
    }

    /// Returns `true` while the process accepts new work.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Default for Readiness {
    fn default() -> Self {
        Self::new()
    }
}

/// State shared by the three admin routes.
#[derive(Debug, Clone)]
pub struct AdminState {
    readiness: Readiness,
    started: Instant,
    counters: Arc<Counters>,
}

impl AdminState {
    /// Builds the state around a readiness flag and the process counters.
    #[must_use]
    pub fn new(readiness: Readiness, counters: Arc<Counters>) -> Self {
        Self {
            readiness,
            started: Instant::now(),
            counters,
        }
    }
}

/// Builds the admin router.
pub fn router(state: AdminState) -> Router {
    Router::new()
        .route("/livez", get(livez))
        .route("/readyz", get(readyz))
        .route("/stats", get(stats))
        .with_state(state)
}

/// Serves the admin endpoints until `shutdown` completes.
///
/// # Errors
///
/// Returns the I/O error when the listener fails.
pub async fn serve<F>(listener: TcpListener, state: AdminState, shutdown: F) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
}

/// Liveness: the process is running, draining or not.
async fn livez() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

/// Readiness: the process accepts new work.
async fn readyz(State(state): State<AdminState>) -> Response {
    if state.readiness.is_ready() {
        (StatusCode::OK, "ready").into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "draining").into_response()
    }
}

#[derive(Serialize)]
struct Stats {
    ready: bool,
    uptime_seconds: u64,
    #[serde(flatten)]
    counters: Snapshot,
}

/// Read-only statistics: readiness, uptime, and the bounded counters.
async fn stats(State(state): State<AdminState>) -> impl IntoResponse {
    Json(Stats {
        ready: state.readiness.is_ready(),
        uptime_seconds: state.started.elapsed().as_secs(),
        counters: state.counters.snapshot(),
    })
}

#[cfg(test)]
mod tests {
    use super::Readiness;

    #[test]
    fn readiness_is_one_way() {
        let readiness = Readiness::new();
        assert!(readiness.is_ready());

        readiness.set_draining();
        assert!(!readiness.is_ready());

        readiness.set_draining();
        assert!(!readiness.is_ready());
    }
}
