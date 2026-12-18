//! Connduit — a small configurable HTTP reverse proxy.
//!
//! The crate has two entry points:
//!
//! - the `connduit` binary, which reads one TOML file (`--config`) and serves
//!   the proxy and its admin listener;
//! - this library, which composes configuration, routing, forwarding, capacity,
//!   and error handling so a program can serve the same proxy in-process.
//!
//! Configuration is validated at startup and never reloaded: the process reads
//! exactly the file it was given. Requests are forwarded with RFC 9110/9112
//! semantics, and every failure maps to a bounded error taxonomy that does not
//! leak internal detail.
//!
//! # Stability
//!
//! Before `1.0.0` the library API may change in a minor release, and every
//! breaking change is called out in `CHANGELOG.md`. Use the binary unless you
//! need in-process serving; the binary's configuration schema is the stable
//! contract.

pub mod admin;
mod body;
pub mod capacity;
pub mod config;
mod idle;

pub mod errors;
pub mod forwarding;
pub mod listener;
pub mod routing;
mod selection;
pub mod telemetry;
mod throughput;
pub mod tls;

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, header::ALLOW};
use axum::response::Response;
use http::Method;
use hyper::body::Incoming;
use tokio::net::TcpListener;
use tower::Service;

use errors::GatewayError;
use routing::RouteMatch;

/// Upstream executors for the targets that carry their own trust roots, keyed
/// by upstream id and then by target URL.
///
/// The shape mirrors [`forwarding::TargetClients`]; only the value differs,
/// because an executor also carries the response-header deadline.
type TargetExecutors =
    std::collections::HashMap<String, std::collections::HashMap<String, forwarding::Upstream>>;

/// The upstream a route points at, resolved when the state was built.
///
/// A configured route names its upstream by identifier. Turning that
/// identifier into the upstream itself is not request work: the route table
/// and the configuration are both built in [`AppState::new`] and neither
/// changes afterwards, so the upstream's position in `config.upstreams` is
/// settled there. Forwarding reads it; it does not search for it (#396).
#[derive(Debug, Clone)]
pub struct RouteUpstream {
    /// The identifier the route was configured with.
    ///
    /// Kept whether or not it resolved, because the access log, the counters
    /// and the capacity key all name the upstream the route asked for — a
    /// request that fails to resolve still has to say which upstream it
    /// wanted.
    id: String,
    /// Position of that upstream in `config.upstreams`.
    ///
    /// `None` when no upstream carries the identifier. Validation refuses such
    /// a configuration, so this is unreachable through the binary; it is
    /// reachable from a [`config::ValidatedConfig`] assembled by hand, and
    /// then the request is answered `500`, which is what the per-request
    /// search answered on a miss. Not a fallback to some other upstream: that
    /// would forward the request somewhere nobody configured.
    index: Option<usize>,
}

impl RouteUpstream {
    /// The identifier of the upstream this route was configured with.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// The route table, with every route's upstream already resolved.
type Routes = routing::RouteTable<RouteUpstream>;

/// Process-wide state shared by every request.
///
/// Built once at startup from a validated configuration and one HTTP client.
///
/// Cloning is cheap because every field is a shared handle: the configuration,
/// the route table, and the per-upstream executors are behind an [`Arc`],
/// [`reqwest::Client`] is itself a handle, and [`capacity::Capacity`] shares
/// its semaphores. This matters on the hot path — axum clones the state twice
/// per request, once in `Handler::call` and once in the `State` extractor — so
/// a field that owns a collection is copied twice for every request.
#[derive(Debug, Clone)]
pub struct AppState {
    config: Arc<config::ValidatedConfig>,
    routes: Arc<Routes>,
    upstream: forwarding::Upstream,
    /// Executors for targets with their own trust roots, by upstream ID and
    /// then by target URL.
    ///
    /// Keyed by target, not by upstream: `ca_file` is a per-target field, and a
    /// client built from one target's roots must never be used to dial another
    /// (see [`forwarding::clients_for_targets`]).
    target_overrides: Arc<TargetExecutors>,
    /// Round-robin cursors, one per upstream.
    ///
    /// Behind an [`Arc`] so every clone of the state shares the same cursors.
    /// Cursors held by value would restart at zero on each of the two clones
    /// axum makes per request, and every request would go to the first target.
    ///
    /// The compiler rules that out today rather than this comment: an atomic
    /// counter is not [`Clone`], so neither is [`selection::Rotation`], and
    /// deriving `Clone` for this struct fails without the `Arc`. Giving
    /// `Rotation` a hand-written `Clone` would reopen the hole, which is the
    /// reason the reasoning is written down.
    rotation: Arc<selection::Rotation>,
    capacity: capacity::Capacity,
    counters: Arc<telemetry::counters::Counters>,
}

impl AppState {
    /// Builds the state from a validated configuration and a shared client.
    ///
    /// The route table is derived here, once, so request handling never walks
    /// the configuration — including each route's upstream reference, which is
    /// resolved to a position in `config.upstreams` here rather than searched
    /// for on every request.
    #[must_use]
    pub fn new(config: config::ValidatedConfig, client: reqwest::Client) -> Self {
        let header_timeout = config.timeouts.upstream_ttfb;
        let capacity = capacity::Capacity::new(&config.limits, &config.upstreams);
        let counters = Arc::new(telemetry::counters::Counters::new());
        let rotation = Arc::new(selection::Rotation::for_upstreams(&config.upstreams));
        let routes = config
            .routes
            .iter()
            .map(|route| routing::Route {
                id: route.id.clone(),
                path: route.path.clone(),
                match_type: match route.path_type {
                    config::PathType::Exact => routing::MatchType::Exact,
                    config::PathType::Prefix => routing::MatchType::Prefix,
                },
                strip_prefix: route.strip_prefix,
                // The scan that used to run per request runs here instead,
                // once per configured route, over a list that never changes
                // again.
                upstream: RouteUpstream {
                    id: route.upstream.clone(),
                    index: config
                        .upstreams
                        .iter()
                        .position(|upstream| upstream.id == route.upstream),
                },
                methods: route.methods.clone(),
            })
            .collect();

        Self {
            config: Arc::new(config),
            routes: Arc::new(routing::RouteTable::with_upstreams(routes)),
            upstream: forwarding::Upstream::with_header_timeout(client, header_timeout),
            target_overrides: Arc::new(TargetExecutors::new()),
            capacity,
            counters,
            rotation,
        }
    }

    /// Builds the state with an upstream-header deadline other than the
    /// configured `timeouts.upstream_ttfb`.
    ///
    /// Tests use this so a 504 case does not wait for the configured value.
    ///
    /// Production does not: startup builds state with [`AppState::new`] and
    /// then [`AppState::with_target_clients`]. Anyone tracing the header
    /// deadline through here is reading a path no deployment takes (#358).
    #[must_use]
    pub fn with_header_timeout(
        config: config::ValidatedConfig,
        client: reqwest::Client,
        header_timeout: std::time::Duration,
    ) -> Self {
        let mut state = Self::new(config, client);
        state.upstream = forwarding::Upstream::with_header_timeout(
            state.upstream.client().clone(),
            header_timeout,
        );
        state
    }

    /// Gives the named targets their own clients.
    ///
    /// A target with a `ca_file` trusts extra roots that nothing else may
    /// trust, so it needs a client of its own
    /// ([`forwarding::clients_for_targets`]). The map is keyed by upstream id
    /// and then by target URL; the response-header deadline and the retry
    /// counter stay shared.
    #[must_use]
    pub fn with_target_clients(mut self, clients: forwarding::TargetClients) -> Self {
        self.target_overrides = Arc::new(
            clients
                .into_iter()
                .map(|(upstream_id, targets)| {
                    let executors = targets
                        .into_iter()
                        .map(|(url, client)| (url, self.upstream.with_client(client)))
                        .collect();
                    (upstream_id, executors)
                })
                .collect(),
        );
        self
    }

    /// The executor for one target: its own when it has one, else the shared
    /// one.
    ///
    /// A target with no `ca_file` falls back to the **shared** client, never to
    /// a sibling target's. A sibling's client trusts roots configured for that
    /// sibling, and [`tls::client_config_with`] adds them to the platform trust
    /// store rather than replacing it, so dialling this target with it would
    /// verify the target against roots its operator never configured. That is
    /// the trust-scope hole #395 closed, and this fallback is where it would
    /// reappear.
    fn upstream_for(
        &self,
        upstream_id: &str,
        target: &config::ValidatedTarget,
    ) -> &forwarding::Upstream {
        self.target_overrides
            .get(upstream_id)
            .and_then(|targets| targets.get(target.url.as_str()))
            .unwrap_or(&self.upstream)
    }

    /// Returns the immutable validated configuration.
    #[must_use]
    pub fn config(&self) -> &config::ValidatedConfig {
        &self.config
    }

    /// Returns the process counters.
    #[must_use]
    pub fn counters(&self) -> &telemetry::counters::Counters {
        &self.counters
    }

    /// Returns a shared handle to the process counters.
    #[must_use]
    pub fn counters_handle(&self) -> Arc<telemetry::counters::Counters> {
        Arc::clone(&self.counters)
    }

    /// Returns the capacity budgets, for observing permit counts.
    #[must_use]
    pub fn capacity(&self) -> &capacity::Capacity {
        &self.capacity
    }

    /// Returns the immutable route table.
    #[must_use]
    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    /// The upstream a matched route points at.
    ///
    /// A read at a position fixed when the state was built, not a search by
    /// identifier. `None` only for a route whose identifier names no upstream,
    /// which validation refuses and which the caller answers `500`.
    fn upstream_of(&self, route: &RouteUpstream) -> Option<&config::ValidatedUpstream> {
        self.config.upstreams.get(route.index?)
    }

    /// Returns the upstream executor, including its header deadline.
    #[must_use]
    pub fn upstream(&self) -> &forwarding::Upstream {
        &self.upstream
    }
}

/// A failure while starting the gateway.
///
/// Startup errors are reported once, in the binary, and always exit non-zero.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    /// The configuration file could not be read or parsed.
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    /// The configuration was read but failed validation.
    ///
    /// Every problem is listed, so the operator does not fix them one restart at
    /// a time.
    #[error(
        "configuration is invalid in `{}`:\n{}",
        path.display(),
        format_validation_errors(errors)
    )]
    Invalid {
        /// File that was validated.
        path: PathBuf,
        /// Every problem found, in document order.
        errors: Vec<config::ValidationError>,
    },
    /// The upstream HTTP client could not be built.
    #[error("failed to build the upstream HTTP client: {0}")]
    Client(#[from] forwarding::ClientError),
    /// The listener could not bind the configured address.
    ///
    /// The usual cause is another process holding the port.
    #[error("cannot bind to {address}: {source}")]
    Bind {
        /// Address the listener tried to use.
        address: SocketAddr,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// The server stopped because of an I/O failure.
    #[error("the HTTP server stopped: {0}")]
    Serve(#[from] std::io::Error),
    /// In-flight requests did not finish within the drain bound.
    #[error("graceful shutdown exceeded its {0:?} drain bound")]
    DrainTimeout(std::time::Duration),
}

/// Renders validation errors one per line, indented for readability.
fn format_validation_errors(errors: &[config::ValidationError]) -> String {
    config::format_validation_errors(errors)
}

impl From<config::ConfigFailure> for StartupError {
    fn from(failure: config::ConfigFailure) -> Self {
        match failure {
            config::ConfigFailure::Load(error) => Self::Config(error),
            config::ConfigFailure::Invalid { path, errors } => Self::Invalid { path, errors },
        }
    }
}

/// Loads and validates a configuration file without starting anything.
///
/// Used by `connduit validate`. It never binds a listener, never builds a client,
/// and never resolves a hostname.
///
/// # Errors
///
/// Returns [`StartupError::Config`] when the file is missing or malformed and
/// [`StartupError::Invalid`] when it fails a semantic rule.
pub fn validate_file(path: &Path) -> Result<(), StartupError> {
    config::load_and_validate(path)?;
    Ok(())
}
/// Loads and validates the configuration, then serves until the process stops.
///
/// # Errors
///
/// Returns [`StartupError::Config`] when the file is missing or malformed,
/// [`StartupError::Invalid`] when it fails a semantic rule,
/// [`StartupError::Client`] when the HTTP client cannot be built,
/// [`StartupError::Bind`] when the address is unavailable, and
/// [`StartupError::Serve`] when the server stops with an I/O failure.
pub async fn run(config_path: &Path) -> Result<(), StartupError> {
    let validated = config::load_and_validate(config_path)?;

    // One client for the process lifetime, shared through the application state.
    let client =
        forwarding::build_client_with_connect_timeout(validated.timeouts.upstream_connect)?;
    let admin_address = validated.admin_address;
    let target_clients =
        forwarding::clients_for_targets(&validated.upstreams, validated.timeouts.upstream_connect)?;
    let state = AppState::new(validated, client).with_target_clients(target_clients);

    let address = state.config().address;
    let bound = TcpListener::bind(address)
        .await
        .map_err(|source| StartupError::Bind { address, source })?;

    // The admin listener is separate: readiness must stay observable while the
    // public listener drains, and these endpoints must never be proxied.
    let admin_bound =
        TcpListener::bind(admin_address)
            .await
            .map_err(|source| StartupError::Bind {
                address: admin_address,
                source,
            })?;

    // The connection limit is enforced before accept, so the gateway never takes
    // ownership of a connection it cannot serve.
    let listener = listener::LimitedListener::new(bound, state.config().limits.max_connections);

    let readiness = admin::Readiness::new();

    // One signal for both listeners. Readiness flips first, so readyz never
    // reports ready while new work is being refused.
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let signal = tokio::spawn({
        let readiness = readiness.clone();
        async move {
            shutdown_signal().await;
            readiness.set_draining();
            let _ = shutdown_tx.send(true);
        }
    });

    let (admin_stop_tx, admin_stop_rx) = tokio::sync::watch::channel(false);
    let admin_task = tokio::spawn(admin::serve(
        admin_bound,
        admin::AdminState::new(readiness, state.counters_handle()),
        async move {
            let mut stop = admin_stop_rx;
            let _ = stop.changed().await;
        },
    ));

    tracing::info!(
        address = %address,
        admin_address = %admin_address,
        config_path = %config_path.display(),
        max_connections = listener.limit(),
        "listening"
    );

    let proxy_shutdown = async move {
        let mut shutdown = shutdown_rx;
        let _ = shutdown.changed().await;
    };

    let result =
        serve_limited_with_drain_timeout(listener, state, proxy_shutdown, DRAIN_TIMEOUT).await;

    // The admin listener stays up through the drain so readyz is observable;
    // it stops only after the public listener has finished.
    let _ = admin_stop_tx.send(true);
    let _ = admin_task.await;
    signal.abort();

    result
}

/// Serves on a limited listener and bounds the drain after `shutdown`.
///
/// # Errors
///
/// Returns [`StartupError::DrainTimeout`] when in-flight requests outlive the
/// bound, and [`StartupError::Serve`] for an I/O failure.
pub async fn serve_limited_with_drain_timeout<F>(
    listener: listener::LimitedListener,
    state: AppState,
    shutdown: F,
    drain: std::time::Duration,
) -> Result<(), StartupError>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    serve_connections(listener, state, shutdown, drain).await
}
/// Serves requests on an already-bound listener until the future is dropped.
///
/// Taking a listener rather than an address lets callers bind port `0` in tests
/// and read the assigned port.
///
/// # Errors
///
/// Returns [`StartupError::Serve`] when the server stops with an I/O failure.
pub async fn serve(listener: TcpListener, state: AppState) -> Result<(), StartupError> {
    serve_with_shutdown(listener, state, shutdown_signal()).await
}

/// How long in-flight requests may take after shutdown begins.
pub const DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Serves requests until `shutdown` completes, then stops accepting.
///
/// Taking the shutdown future as a parameter keeps the signal wiring out of
/// tests: a test can pass a channel instead of waiting for Ctrl+C.
///
/// # Errors
///
/// Returns [`StartupError::Serve`] when the server stops with an I/O failure.
pub async fn serve_with_shutdown<F>(
    listener: TcpListener,
    state: AppState,
    shutdown: F,
) -> Result<(), StartupError>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    serve_with_drain_timeout(listener, state, shutdown, DRAIN_TIMEOUT).await
}

/// Serves until `shutdown` resolves, then drains within `drain`.
///
/// # Errors
///
/// Returns [`StartupError::DrainTimeout`] when in-flight requests outlive the
/// bound, and [`StartupError::Serve`] for an I/O failure.
pub async fn serve_with_drain_timeout<F>(
    listener: TcpListener,
    state: AppState,
    shutdown: F,
    drain: std::time::Duration,
) -> Result<(), StartupError>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    serve_connections(listener, state, shutdown, drain).await
}

/// Owns the accept loop and each HTTP/1 connection.
///
/// The loop exists instead of `axum::serve` so `header_read_timeout` can be set
/// from configuration; `axum::serve` does not expose Hyper's builder. ADR-0010
/// records the decision and its consequences.
async fn serve_connections<L, F>(
    mut listener: L,
    state: AppState,
    shutdown: F,
    drain: std::time::Duration,
) -> Result<(), StartupError>
where
    L: axum::serve::Listener + Send + 'static,
    L::Io: Send + 'static,
    L::Addr: Into<SocketAddr> + Send + 'static,
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let tls = state.config().tls.clone();
    let header_timeout = state.config().timeouts.client_header;
    let read_idle = state.config().timeouts.read_idle;
    let write_idle = state.config().timeouts.write_idle;
    // Off by default, and off means absent: no floor is created, so nothing is
    // counted or timed per write (ADR-0023).
    let min_response_rate = state.config().limits.min_response_rate;
    // Validation enforces the minimum; the clamp only protects a configuration
    // built in code, because Hyper panics below it.
    let max_header_bytes = state
        .config()
        .limits
        .max_header_bytes
        .max(config::MIN_HEADER_BYTES);
    let max_header_count = state.config().limits.max_header_count;
    // Taken before the state moves into the router. The gauge is published from
    // the set's own `len`, so it cannot drift from the set it describes.
    let gauge = state.counters_handle();
    let router = Router::new().fallback(handle).with_state(state);

    let (close, _) = tokio::sync::watch::channel(false);
    let mut connections = tokio::task::JoinSet::new();
    let mut shutdown = std::pin::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            // A finished connection stays in the set, with its task's memory,
            // until it is joined. Join them as they end: otherwise the set
            // grows by one entry for every connection the process ever
            // accepted. An empty set disables this branch for the iteration.
            Some(_) = connections.join_next() => {
                gauge.set_connection_tasks(connections.len());
            }
            accepted = listener.accept() => {
                let (io, remote) = accepted;
                let remote: SocketAddr = remote.into();
                let router = router.clone();
                let mut close = close.subscribe();
                let gate = idle::ReadIdleGate::new();
                let stream_gate = gate.clone();
                let floor =
                    (min_response_rate > 0).then(throughput::ResponseFloor::new);
                let stream_floor = floor.clone();
                let tls = tls.clone();

                connections.spawn(async move {
                    // Counted below the TLS layer, because above it nothing
                    // tells the write deadline that bytes are still moving:
                    // see `idle::IdleTimeoutStream::watching_socket` and
                    // ADR-0024. The plaintext path is wrapped on the same
                    // terms, where the count is what the spike called progress
                    // all along.
                    let socket = idle::SocketProgress::new();
                    let io = idle::CountingStream::new(io, socket.clone());

                    // The handshake runs here, in the connection's own task, so
                    // a slow one never delays the accept loop. It has the same
                    // deadline as a request head: a client can stall either.
                    // On failure or expiry the connection is dropped, which
                    // releases its permit; there is no request to answer.
                    let (io, scheme) = match tls {
                        None => (tls::MaybeTls::Plain(io), listener::Scheme::Http),
                        Some(tls) => {
                            match tokio::time::timeout(header_timeout, tls.accept(io)).await {
                                Ok(Ok(io)) => (io, listener::Scheme::Https),
                                Ok(Err(_)) | Err(_) => return,
                            }
                        }
                    };

                    let service = tower::service_fn(move |mut request: Request<Incoming>| {
                        let mut router = router.clone();
                        let gate = gate.clone();
                        let floor = floor.clone();
                        // Trusted-proxy decisions need the peer, and Hyper does
                        // not insert ConnectInfo for a hand-built loop.
                        request
                            .extensions_mut()
                            .insert(ConnectInfo(listener::PeerAddr(remote)));
                        request.extensions_mut().insert(scheme);
                        // The access record needs it to tell a connection the
                        // floor cut from one the client abandoned.
                        if let Some(floor) = &floor {
                            request.extensions_mut().insert(floor.clone());
                        }

                        // Once the request body is in, the client owes nothing
                        // until the response body is done: the client-side
                        // `read_idle` must not run in between.
                        gate.request_started(hyper::body::Body::is_end_stream(request.body()));
                        let request = request
                            .map(|body| Body::new(idle::GatedBody::new(body, gate.clone())));

                        async move {
                            router.call(request).await.map(|response| {
                                let response = response
                                    .map(|body| Body::new(idle::GatedResponse::new(body, gate)));

                                // Arming the floor is the response body's job:
                                // it is in flight for exactly as long as the
                                // gateway owes this client bytes.
                                match floor {
                                    None => response,
                                    Some(floor) => response.map(|body| {
                                        Body::new(throughput::MeteredResponse::new(body, floor))
                                    }),
                                }
                            })
                        }
                    });

                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(header_timeout)
                        .max_buf_size(max_header_bytes)
                        .max_headers(max_header_count);

                    let io = idle::IdleTimeoutStream::new(io, read_idle, write_idle, stream_gate)
                        .watching_socket(socket.clone());
                    // The floor is measured at the stream, on the same socket
                    // counter the write deadline reads: it is the only signal
                    // that arrives mid-response over TLS (ADR-0024, ADR-0025).
                    let io = match stream_floor {
                        None => io,
                        Some(floor) => io.with_rate_floor(min_response_rate, floor, socket),
                    };
                    let connection = builder.serve_connection(
                        hyper_util::rt::TokioIo::new(io),
                        hyper_util::service::TowerToHyperService::new(service),
                    );
                    let mut connection = std::pin::pin!(connection);

                    tokio::select! {
                        _ = connection.as_mut() => {}
                        _ = close.changed() => {
                            connection.as_mut().graceful_shutdown();
                            let _ = connection.await;
                        }
                    }
                });
                gauge.set_connection_tasks(connections.len());
            }
        }
    }

    drop(listener);

    // Tell every live connection to finish its in-flight request, then bound
    // how long the whole set may take.
    let _ = close.send(true);
    let drained = tokio::time::timeout(drain, async {
        while connections.join_next().await.is_some() {
            gauge.set_connection_tasks(connections.len());
        }
    })
    .await;

    if drained.is_err() {
        connections.abort_all();
        return Err(StartupError::DrainTimeout(drain));
    }

    Ok(())
}

/// Resolves when the process is asked to stop.
///
/// | Platform | Events |
/// |---|---|
/// | Unix | `SIGINT` (Ctrl+C), `SIGTERM` |
/// | Windows | `CTRL_C`, `CTRL_BREAK`, `CTRL_CLOSE`, `CTRL_SHUTDOWN` |
///
/// Windows has no `SIGTERM`; `CTRL_BREAK` is what a supervisor sends to a
/// process group, so it plays that role (ADR-0018).
///
/// A handler that cannot be installed means the OS will never deliver that
/// event, so its branch waits forever instead of panicking or resolving.
async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    {
        let terminate = async {
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(mut stream) => {
                    stream.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            () = ctrl_c => {}
            () = terminate => {}
        }
    }

    #[cfg(windows)]
    {
        use tokio::signal::windows;

        // The three event types are distinct, so each gets its own branch.
        let ctrl_break = async {
            match windows::ctrl_break() {
                Ok(mut events) => {
                    events.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };
        let ctrl_close = async {
            match windows::ctrl_close() {
                Ok(mut events) => {
                    events.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };
        let ctrl_shutdown = async {
            match windows::ctrl_shutdown() {
                Ok(mut events) => {
                    events.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            () = ctrl_c => {}
            () = ctrl_break => {}
            () = ctrl_close => {}
            () = ctrl_shutdown => {}
        }
    }

    #[cfg(not(any(unix, windows)))]
    ctrl_c.await;
}

/// Handles one request: resolve the route, then answer.
///
/// Every request reaches this function, so it must never panic. It normalizes
/// the path once (allocation included), clones the method because the resolver
/// needs an owned comparison value, and attaches the request ID to every
/// response, including errors.
async fn handle(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<listener::PeerAddr>,
    request: Request<Body>,
) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().clone();
    state.counters().request_started();
    let request_id = request_id_for(&state, peer.ip(), request.headers());

    // One structured event per request. A forwarded response takes the record
    // with its body and emits it when the body ends; everything else is final
    // here.
    let mut record = Some(telemetry::access::RequestRecord::new(
        request_id.clone(),
        method.clone(),
        started,
        state.counters_handle(),
    ));

    let Decision {
        mut response,
        route_id,
        upstream_id,
        outcome,
    } = decide(
        &state,
        request,
        &method,
        peer.ip(),
        &request_id,
        &mut record,
    )
    .await;

    // Every response carries the ID, so a client can quote it in a report.
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert(request_id_header(), value);
    }

    if let Some(record) = record {
        record.finish(&telemetry::access::Ending {
            route_id: &route_id,
            upstream_id: &upstream_id,
            status: response.status(),
            outcome,
            bytes_out: 0,
            upstream_ttfb: None,
        });
    }

    response
}

/// Returns the correlation ID for this request.
///
/// An inbound ID is honoured only when the peer is a configured trusted proxy
/// and the value is a short identifier. Everything else gets a fresh ID, so an
/// untrusted client cannot choose how its request is labelled.
fn request_id_for(state: &AppState, peer: IpAddr, headers: &axum::http::HeaderMap) -> String {
    if state.config().trusts(peer) {
        if let Some(value) = headers
            .get(request_id_header())
            .and_then(|value| value.to_str().ok())
        {
            if is_identifier(value) {
                return value.to_owned();
            }
        }
    }

    generate_request_id()
}

/// Accepts only characters that are safe in a header and a log field.
fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// `X-Request-Id`, the conventional correlation header.
fn request_id_header() -> HeaderName {
    HeaderName::from_static("x-request-id")
}

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(0);

/// Generates an ID that is unique within the process and ordered by time.
///
/// The timestamp makes IDs from different restarts distinguishable; the counter
/// makes two requests in the same nanosecond distinct.
fn generate_request_id() -> String {
    let counter = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);

    format!("{nanos:x}-{counter:x}")
}

/// What [`decide`] concluded: the response and what the log says about it.
struct Decision {
    response: Response,
    /// The matched route, or `-`.
    route_id: String,
    /// The upstream selected for the request, or `-` when none was: a
    /// failed forward names its upstream, so the log says which one failed.
    upstream_id: String,
    outcome: &'static str,
}

impl Decision {
    /// A request answered before a route was matched.
    fn unrouted(response: Response, outcome: &'static str) -> Self {
        Self {
            response,
            route_id: "-".to_owned(),
            upstream_id: "-".to_owned(),
            outcome,
        }
    }
}

/// Resolves the request and produces the response plus its log metadata.
async fn decide(
    state: &AppState,
    request: Request<Body>,
    method: &Method,
    peer: IpAddr,
    request_id: &str,
    record: &mut Option<telemetry::access::RequestRecord>,
) -> Decision {
    // `CONNECT` and `TRACE` are refused whatever the target is, so the answer
    // comes before any path handling: `CONNECT` has no path at all. No method
    // is allowed for them, which an empty `Allow` states.
    if method == Method::CONNECT || method == Method::TRACE {
        let mut response = GatewayError::MethodNotAllowed.response(request_id);
        response
            .headers_mut()
            .insert(ALLOW, HeaderValue::from_static(""));
        return Decision::unrouted(response, "method_not_allowed");
    }

    // An absolute-form target carries a scheme; only origin-form is accepted.
    // Hyper parses it before this point, so the check lives here.
    if request.uri().scheme().is_some() {
        return Decision::unrouted(GatewayError::BadRequest.response(request_id), "bad_request");
    }

    let headers = request.headers();

    // The HTTP layer accepts a missing, repeated, or malformed `Host`; RFC 9112
    // section 3.2 requires a server to reject each. Two values are two notions
    // of the target, and the value is copied into `X-Forwarded-Host`.
    if !host_is_acceptable(request.version(), headers) {
        return Decision::unrouted(GatewayError::BadRequest.response(request_id), "bad_request");
    }
    // `Content-Length` together with `Transfer-Encoding` cannot be observed
    // here: the HTTP layer resolves it first (ADR-0014).

    // The HTTP layer accepts any coding list that ends in `chunked`, removes
    // the chunking, and leaves the other codings on the body. `chunked` is the
    // only coding supported, so anything else in the list is refused.
    if !transfer_encoding_is_acceptable(headers) {
        return Decision::unrouted(GatewayError::BadRequest.response(request_id), "bad_request");
    }

    // A declared length lets the cap be enforced before any byte is forwarded.
    if let Some(length) = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if length > state.config().limits.max_request_body {
            return Decision::unrouted(
                GatewayError::PayloadTooLarge.response(request_id),
                "payload_too_large",
            );
        }
    }

    // v0.1.0 has no upgrade path. Answer before routing, so a WebSocket attempt
    // on an otherwise valid route is a clear 501 rather than a broken 101.
    if headers.contains_key(axum::http::header::UPGRADE) {
        return Decision::unrouted(
            GatewayError::NotImplemented.response(request_id),
            "not_implemented",
        );
    }

    let raw_path = request.uri().path();

    // Normalize exactly once, then use this value for both the route decision
    // and the upstream target. Encoded separators and invalid percent encoding
    // are refused here, before routing.
    let Ok(path) = crate::routing::NormalizedPath::parse(raw_path) else {
        return Decision::unrouted(GatewayError::BadRequest.response(request_id), "bad_request");
    };

    let query = request.uri().query().map(str::to_owned);

    match state.routes().resolve(&path, method) {
        RouteMatch::NotFound => Decision::unrouted(
            GatewayError::RouteNotFound.response(request_id),
            "route_not_found",
        ),
        RouteMatch::MethodNotAllowed { allow, route } => {
            let mut response = GatewayError::MethodNotAllowed.response(request_id);

            // `allow` holds validated method tokens, so this value cannot fail to
            // serialize; guard anyway rather than panicking on request input.
            let joined = allow
                .iter()
                .map(Method::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if let Ok(value) = HeaderValue::from_str(&joined) {
                response.headers_mut().insert(ALLOW, value);
            }

            Decision {
                response,
                route_id: route.id.clone(),
                // Nothing was selected to forward to.
                upstream_id: "-".to_owned(),
                outcome: "method_not_allowed",
            }
        }
        RouteMatch::Matched(route) => {
            let route_id = route.id.clone();
            let upstream_id = route.upstream.id().to_owned();

            // Rewriting happens after the one normalization, on the same value
            // the route was selected with.
            let forwarded = if route.strip_prefix {
                path.strip_prefix(&route.path)
            } else {
                path.clone()
            };

            // Repeated slashes are kept as they are elsewhere in a path, but
            // at the start they change its meaning: common URL handling reads
            // `//name/rest` as the host `name`. Removing a prefix is what
            // produces one, as `/api//name/x` leaves `//name/x`. The check is
            // on the forwarded value rather than on the rewrite, so a root
            // route carrying such a path is refused here too instead of
            // further down the forwarding path.
            if forwarded.as_str().starts_with("//") {
                return Decision {
                    response: GatewayError::BadRequest.response(request_id),
                    route_id,
                    // Nothing is forwarded.
                    upstream_id: "-".to_owned(),
                    outcome: "bad_request",
                };
            }

            // From here the request can wait (for a slot, a connection, the
            // upstream's headers). If its connection ends meanwhile, the
            // record logs where it was going.
            if let Some(record) = record.as_mut() {
                record.routed(&route_id, &upstream_id);
            }

            let matched = Matched {
                path: &forwarded,
                query: query.as_deref(),
                route_id: &route_id,
                upstream: &route.upstream,
                peer,
                request_id,
            };
            let (response, outcome) = forward(state, request, &matched, record).await;
            Decision {
                response,
                route_id,
                upstream_id,
                outcome,
            }
        }
    }
}

/// Applies RFC 9112 section 3.2 to the `Host` header.
///
/// An HTTP/1.1 request must carry exactly one `Host`, and its value must be a
/// host with an optional port. HTTP/1.0 predates the header, so a 1.0 request
/// may omit it; when present it is held to the same rule.
fn host_is_acceptable(version: axum::http::Version, headers: &axum::http::HeaderMap) -> bool {
    let mut values = headers.get_all(axum::http::header::HOST).iter();

    let Some(value) = values.next() else {
        return version == axum::http::Version::HTTP_10;
    };
    if values.next().is_some() {
        return false;
    }

    value.to_str().is_ok_and(is_host_and_port)
}

/// True for `host` or `host:port`, where `host` is a name, an IPv4 address,
/// or a bracketed IPv6 address.
///
/// Deliberately narrower than the URI grammar, which also admits
/// percent-encoding and characters such as `,` and `;` in a registered name.
/// No real host name uses them, and this value is handed to backends as
/// `X-Forwarded-Host`.
fn is_host_and_port(value: &str) -> bool {
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        // `[v6]` or `[v6]:port`.
        let Some((address, after)) = rest.split_once(']') else {
            return false;
        };
        if address.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        match after.strip_prefix(':') {
            Some(port) => (None, Some(port)),
            None if after.is_empty() => (None, None),
            None => return false,
        }
    } else {
        match value.rsplit_once(':') {
            Some((host, port)) => (Some(host), Some(port)),
            None => (Some(value), None),
        }
    };

    let host_ok = host.is_none_or(|host| {
        !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_'))
    });
    // An empty port (`host:`) is allowed by the grammar and means the default.
    // Digits are checked before the range so that `+80`, which `u16::from_str`
    // would accept, stays refused; the range then rules out `65536` upwards,
    // which five digits of length check cannot.
    let port_ok = port.is_none_or(|port| {
        port.len() <= 5
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && (port.is_empty() || port.parse::<u16>().is_ok())
    });

    host_ok && port_ok
}

/// Returns `true` when the error chain contains the body-limit marker.
///
/// A body error can also mean the client disconnected; only the cap maps to
/// `413`, so the marker is checked instead of `reqwest::Error::is_body`.
fn caused_by_body_limit(error: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);

    while let Some(current) = source {
        if current.downcast_ref::<body::BodyTooLarge>().is_some() {
            return true;
        }
        source = current.source();
    }

    false
}

/// Returns `true` when the upstream request failed because the client's own
/// body did: the client is gone, so this is not an upstream failure.
fn caused_by_client_stall(error: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);

    while let Some(current) = source {
        if current.downcast_ref::<body::BodyStalled>().is_some() {
            return true;
        }
        source = current.source();
    }

    false
}

/// True when the client went away while its request body was being read.
fn caused_by_client_abort(error: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);

    while let Some(current) = source {
        if current.downcast_ref::<body::BodyAborted>().is_some() {
            return true;
        }
        source = current.source();
    }

    false
}

/// True when the request has no `Transfer-Encoding`, or names only `chunked`.
///
/// `gzip, chunked` names a coding the gateway cannot remove, and
/// `chunked, chunked` a body chunked twice; the HTTP layer would decode one
/// layer of either and pass the rest on as if it were the content. Two header
/// lines are one list (RFC 9110 section 5.3), so they are refused as well.
///
/// Empty list elements are ignored rather than refused. RFC 9110 section
/// 5.6.1.2 requires it -- "a recipient MUST parse and ignore a reasonable
/// number of empty list elements" -- so `, chunked` is the same request as
/// `chunked`. That section's own examples still make a list with *no*
/// non-empty element invalid, so a bare `,` is refused.
///
/// The "reasonable number" the RFC asks for needs no explicit cap here: the
/// request head is already bounded by `limits.max_header_bytes`, so the number
/// of elements is bounded with it and the scan is linear in a bounded input.
///
/// Compliance is partial and the remainder is not this function's to give. A
/// *trailing* empty element, as in `chunked,`, is refused before this runs:
/// the HTTP layer requires the list to end in `chunked`, and a trailing empty
/// element means it does not. `tests/framing_tests.rs` pins that boundary so a
/// change in the HTTP layer's parsing is noticed here rather than in
/// production.
fn transfer_encoding_is_acceptable(headers: &axum::http::HeaderMap) -> bool {
    let mut values = headers
        .get_all(axum::http::header::TRANSFER_ENCODING)
        .iter();

    match (values.next(), values.next()) {
        (None, _) => true,
        (Some(value), None) => value.to_str().is_ok_and(|list| {
            let mut codings = list
                .split(',')
                .map(str::trim)
                .filter(|element| !element.is_empty());

            match (codings.next(), codings.next()) {
                (Some(only), None) => only.eq_ignore_ascii_case("chunked"),
                // No non-empty element, or more than one coding.
                _ => false,
            }
        }),
        (Some(_), Some(_)) => false,
    }
}

/// True when the request carries no body, so it can be rebuilt for a retry.
fn is_bodyless(headers: &axum::http::HeaderMap) -> bool {
    if headers.contains_key(axum::http::header::TRANSFER_ENCODING) {
        return false;
    }

    match headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
    {
        Some(value) => value
            .parse::<u64>()
            .map(|length| length == 0)
            .unwrap_or(false),
        None => true,
    }
}

/// True for methods whose repetition has the same effect as one request.
///
/// These are the idempotent methods of RFC 9110 section 9.2.2 that a route
/// can carry. `POST` and `PATCH` are not among them: the upstream may have
/// acted on the first attempt even though no response arrived, so replaying
/// one could perform the action twice.
fn is_idempotent(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE
    )
}

/// True for the error class a stale pooled connection produces.
///
/// A timeout is a slow upstream, a connect failure is an unreachable one, and
/// neither is the race *this* retry exists for. ADR-0012 records the predicate,
/// and it still decides the only case that is retried against the **same**
/// target.
///
/// A connect failure is handled separately and elsewhere: ADR-0022 lets it be
/// tried once on a *different* target, which [`is_connect_failure`] selects.
/// The two share one budget rather than adding up, so the exclusion of connect
/// failures here is not a hole that predicate fills — it is the division of
/// labour between them.
fn is_retryable_stale(error: &forwarding::UpstreamError) -> bool {
    match error {
        forwarding::UpstreamError::Transport(error) => {
            error.is_request() && !error.is_timeout() && !error.is_connect()
        }
        _ => false,
    }
}

/// True when the connection to the target was never established.
///
/// The failures ADR-0022 moves to another target. No request byte arrived, so
/// the upstream cannot have acted on anything — which is what makes trying
/// elsewhere safe, where replaying a request that timed out *after* the head
/// was sent is not (ADR-0017).
///
/// Both halves of "never established" count. A refusal
/// ([`forwarding::UpstreamError::Connect`]: refused, unresolved, or reset
/// before send) is a host that answered "no". A connect timeout
/// ([`forwarding::UpstreamError::ConnectTimeout`]) is a host that said nothing
/// at all — a dead machine, or a firewall dropping `SYN`s — and that is the
/// commoner shape of a target being down. Covering only the refusal would make
/// fail-over miss most real outages. The price is that the worst case now costs
/// two full `upstream_connect` budgets before the request is answered, which
/// the ADR weighs and accepts: it is bounded, and operators set it.
///
/// Two neighbouring classes stay out. [`forwarding::UpstreamError::Timeout`] is
/// the `upstream_ttfb` case: the target accepted the connection, so it holds
/// the request head and may have acted on it — the boundary the ADR draws, and
/// the one that only health checking can close.
/// [`forwarding::UpstreamError::Tls`] is a handshake the target took part in,
/// and `FailureClass` in [`forwarding`] already fixes TLS as never retried.
fn is_connect_failure(error: &forwarding::UpstreamError) -> bool {
    matches!(
        error,
        forwarding::UpstreamError::Connect(_) | forwarding::UpstreamError::ConnectTimeout(_)
    )
}

/// What routing decided about a request, for [`forward`].
#[derive(Debug, Clone, Copy)]
struct Matched<'a> {
    path: &'a routing::NormalizedPath,
    query: Option<&'a str>,
    route_id: &'a str,
    /// The route's upstream, already resolved: [`forward`] reads it rather
    /// than looking one up by identifier.
    upstream: &'a RouteUpstream,
    peer: IpAddr,
    request_id: &'a str,
}

/// Forwards one matched request to its upstream and relays the response.
///
/// The header deadline covers everything up to the response headers. The body is
/// streamed afterwards, outside the deadline, so a slow but healthy stream is
/// never cut short.
async fn forward(
    state: &AppState,
    request: Request<Body>,
    matched: &Matched<'_>,
    record: &mut Option<telemetry::access::RequestRecord>,
) -> (Response, &'static str) {
    let Matched {
        path,
        query,
        route_id,
        upstream: route_upstream,
        peer,
        request_id,
    } = *matched;

    let upstream_id = route_upstream.id();

    // The position was resolved when the state was built, so this is a read
    // and not a search. Validation guarantees the reference resolves; treat a
    // miss as internal, exactly as the search did.
    let Some(upstream) = state.upstream_of(route_upstream) else {
        return (
            GatewayError::Internal.response(request_id),
            "internal_error",
        );
    };

    // Rotation picks nothing only when the upstream has no targets, which
    // validation prevents, or when it has no cursor, which cannot happen for an
    // upstream resolved from the same configuration the cursors were built
    // from. Treat either as internal, the same way an unresolvable upstream
    // reference is treated above.
    //
    // This is still not the "no eligible target" case. That one is a 503, and
    // nothing in 0.3.0 can make a target ineligible -- selection has no notion
    // of health -- so it moved to 0.4.0 with the health machine (#405).
    let Some(mut chosen) = state.rotation.choose(upstream) else {
        return (
            GatewayError::Internal.response(request_id),
            "internal_error",
        );
    };

    let (parts, body) = request.into_parts();
    // Absent unless `min_response_rate` is configured; the record uses it to
    // name a connection the throughput floor cut.
    let floor = parts.extensions.get::<throughput::ResponseFloor>().cloned();
    // A retry replays the request, so it needs both: nothing to re-send, and
    // a method that is safe to repeat (ADR-0017).
    let replayable = is_bodyless(&parts.headers) && is_idempotent(&parts.method);
    let trusted = state.config().trusts(peer);
    let scheme = parts
        .extensions
        .get::<listener::Scheme>()
        .copied()
        .unwrap_or_default();

    // Everything that names the target: the request URI and the `Host` header.
    // A fail-over to another target (ADR-0022) rebuilds both, which is why this
    // is a closure and not two values computed once -- the second target must
    // be addressed as itself, not as the one that refused the connection.
    //
    // `None` is the invalid-URI case, which the caller answers `400`. It cannot
    // depend on which target was chosen (every target URL is validated and
    // every path is normalized), so the first attempt deciding it for the
    // request is not a judgement the fail-over revisits.
    let prepare = |chosen: &selection::Chosen<'_>| -> Option<(axum::http::Uri, HeaderMap)> {
        let uri = forwarding::build_upstream_uri(&chosen.target().url, path, query).ok()?;
        let context = forwarding::ForwardContext {
            target: &chosen.target().url,
            peer,
            trusted,
            preserve_host: upstream.preserve_host,
            scheme,
        };
        let mut filtered = forwarding::filter_request_headers(&parts.headers, &context);
        // The upstream gets this request's ID and no other: an inbound value
        // was either honoured (and is this ID) or was not trusted.
        if let Ok(value) = HeaderValue::from_str(request_id) {
            filtered.insert(request_id_header(), value);
        }

        Some((uri, filtered))
    };

    let Some((mut uri, mut filtered)) = prepare(&chosen) else {
        return (GatewayError::BadRequest.response(request_id), "bad_request");
    };

    let method = parts.method.clone();
    let max_body = state.config().limits.max_request_body;
    let mut pending_body = Some(body);
    let bytes_in = record
        .as_ref()
        .map(telemetry::access::RequestRecord::bytes_in)
        .unwrap_or_default();
    let dispatched = std::time::Instant::now();

    let build = |uri: &axum::http::Uri,
                 headers: &HeaderMap,
                 body: Body|
     -> Result<reqwest::Request, GatewayError> {
        let mut builder = Request::builder().method(method.clone()).uri(uri.clone());
        if let Some(slot) = builder.headers_mut() {
            *slot = headers.clone();
        }

        let limited = body::limit_body(body, max_body, Arc::clone(&bytes_in));
        let http_request = builder
            .body(forwarding::stream_body(limited))
            .map_err(|_| GatewayError::BadRequest)?;
        let request =
            reqwest::Request::try_from(http_request).map_err(|_| GatewayError::Internal)?;

        // The route was chosen on `path`. The client library re-parses the
        // target, and must not have turned it into a different path: if it
        // would, the request is refused rather than forwarded somewhere the
        // route decision did not cover.
        if request.url().path() != path.as_str() {
            return Err(GatewayError::BadRequest);
        }

        Ok(request)
    };

    // The permits live until the response body finishes, not just until the
    // headers arrive; GuardedStream drops them with the body.
    let Some(guard) = state.capacity.acquire(upstream_id).await else {
        return (
            GatewayError::CapacityExceeded.response(request_id),
            "capacity_exceeded",
        );
    };

    let mut retried = false;

    let executed = loop {
        // The chosen target goes on the access event and nowhere else. It is
        // not a counter label: the number of targets is configuration, so
        // labelling by target would make metric cardinality grow with the
        // config file, which is what `Outcome::ALL` being a fixed array
        // prevents.
        //
        // Recorded inside the loop, before each attempt, overwriting what the
        // previous one wrote. #411 recorded it before dispatch so that a
        // forward which fails still names the target it failed on; under
        // fail-over that intent means re-recording rather than recording once.
        // A request that succeeds then names the target that served it, and one
        // that exhausts its attempts names the last target that failed -- in
        // both cases the target the logged outcome belongs to (#399).
        if let Some(record) = record.as_mut() {
            record.selected(chosen.target().url.as_str());
        }

        let attempt_body = pending_body.take().unwrap_or_else(Body::empty);
        let request = match build(&uri, &filtered, attempt_body) {
            Ok(request) => request,
            Err(GatewayError::BadRequest) => {
                return (GatewayError::BadRequest.response(request_id), "bad_request");
            }
            Err(_) => {
                return (
                    GatewayError::Internal.response(request_id),
                    "internal_error",
                );
            }
        };

        // The executor is chosen with the target, not with the upstream: the
        // client that dials `chosen` carries `chosen`'s roots and no sibling's.
        //
        // Resolved here, inside the loop, against the target *this* attempt
        // dials -- not once before it. A `ca_file` adds its roots to the
        // platform trust store rather than replacing it
        // ([`tls::client_config_with`]), so reusing the first target's executor
        // after a fail-over would dial the second target with the first one's
        // roots: the trust-scope hole #395 closed and #412 fixed by keying
        // clients per target. Hoisting this out of the loop reopens it.
        match state
            .upstream_for(upstream_id, chosen.target())
            .execute(request)
            .await
        {
            Ok(response) => break Ok((response, retried)),
            // At most one retry, only for a bodyless idempotent request that
            // failed before any response byte: see ADR-0012 and ADR-0017.
            Err(error) if !retried && replayable && is_retryable_stale(&error) => {
                retried = true;
                state.upstream().record_retry();
                state.counters().record_retry();
            }
            // The same single attempt, spent on a different target instead of
            // the same one (ADR-0022). `retried` is shared with the branch
            // above on purpose: two targets do not buy two retries, so a
            // request that has already been tried twice is answered.
            //
            // Nothing happens when the upstream has one target, which is what
            // keeps the single-target gateway answering a refused connection
            // exactly as it did before ADR-0022.
            Err(error) if !retried && replayable && is_connect_failure(&error) => {
                let Some(next) = chosen.failover() else {
                    break Err(error);
                };
                // Report the connect failure rather than a `400` invented on
                // the way to the second target: what happened to the request
                // is that target A refused it.
                let Some(prepared) = prepare(&next) else {
                    break Err(error);
                };

                chosen = next;
                (uri, filtered) = prepared;
                retried = true;
                state.upstream().record_retry();
                state.counters().record_retry();
            }
            Err(error) => break Err(error),
        }
    };

    match executed {
        Ok((response, retried)) => {
            let status = response.status();

            // An interim status is not an answer. `100` and `103` never get
            // this far; what does is a `101` nobody asked for, since upgrade
            // requests are refused before forwarding. Relaying it would tell
            // the client the protocol had changed when it has not.
            if status.is_informational() {
                return (
                    GatewayError::Upstream.response(request_id),
                    "upstream_error",
                );
            }

            let headers = forwarding::filter_response_headers(response.headers());

            // A body that is already broken when the head arrives can still be
            // answered, because the status is only fixed once this function
            // returns a response. The HTTP layer has not flushed anything yet,
            // so relaying a `200` and then failing leaves the client with no
            // answer at all (#330).
            //
            // The stream is polled once with a waker that wakes nothing. An
            // error sitting in the buffer -- which is where it is when the
            // chunk shared a packet with the head -- is seen now, and a body
            // whose first chunk has not arrived reads as `Pending` and is
            // relayed unchanged. Nothing waits for a chunk, so a response that
            // sends its head early and its first chunk much later, as a
            // server-sent-events stream does, is not held back.
            //
            // `Pending` here leaves the no-op waker registered, which wakes
            // nothing. That is safe because the stream is handed straight to
            // the HTTP layer, whose first poll registers the real waker before
            // anything can be missed.
            let mut upstream_body = Box::pin(response.bytes_stream());
            let mut peek = std::task::Context::from_waker(std::task::Waker::noop());
            let (first, rest) =
                match futures_core::Stream::poll_next(upstream_body.as_mut(), &mut peek) {
                    std::task::Poll::Ready(Some(Err(_))) => {
                        return (
                            GatewayError::Upstream.response(request_id),
                            "upstream_error",
                        );
                    }
                    std::task::Poll::Ready(Some(chunk)) => (Some(chunk), Some(upstream_body)),
                    // The body ended on the first poll: there is nothing to relay
                    // and nothing left to poll.
                    std::task::Poll::Ready(None) => (None, None),
                    std::task::Poll::Pending => (None, Some(upstream_body)),
                };

            // `read_idle` on the upstream side: a body that stops arriving is
            // cut, which releases the permits the stream owns.
            let body = idle::IdleStream::new(
                body::Prepended::new(first, rest),
                state.config().timeouts.read_idle,
            );
            let body = capacity::GuardedStream::new(body, guard);

            // The exchange is final only when this body ends, so the record
            // travels with it (design section 6.5).
            let body = match record.take() {
                Some(record) => Body::from_stream(telemetry::access::RecordedStream::new(
                    body,
                    telemetry::access::Exchange {
                        record,
                        route_id: route_id.to_owned(),
                        upstream_id: upstream_id.to_owned(),
                        status,
                        retried,
                        upstream_ttfb: dispatched.elapsed(),
                        declared_length: headers
                            .get(axum::http::header::CONTENT_LENGTH)
                            .and_then(|value| value.to_str().ok())
                            .and_then(|value| value.parse().ok()),
                        body_expected: method != Method::HEAD
                            && !status.is_informational()
                            && status != axum::http::StatusCode::NO_CONTENT
                            && status != axum::http::StatusCode::NOT_MODIFIED,
                        floor,
                    },
                )),
                None => Body::from_stream(body),
            };
            let mut relayed = Response::new(body);
            *relayed.status_mut() = status;
            *relayed.headers_mut() = headers;
            let outcome = if retried {
                "forwarded_after_retry"
            } else {
                "forwarded"
            };
            (relayed, outcome)
        }
        Err(forwarding::UpstreamError::Transport(error)) if caused_by_body_limit(&error) => (
            GatewayError::PayloadTooLarge.response(request_id),
            "payload_too_large",
        ),
        // The response is unlikely to be read; the outcome is what matters.
        // A stall and an abort both answer 400 and are told apart only here:
        // one means `read_idle` is tighter than the clients, the other means
        // the client or the network went away (#322).
        Err(forwarding::UpstreamError::Transport(error)) if caused_by_client_stall(&error) => (
            GatewayError::BadRequest.response(request_id),
            "client_timeout",
        ),
        Err(forwarding::UpstreamError::Transport(error)) if caused_by_client_abort(&error) => (
            GatewayError::BadRequest.response(request_id),
            "client_abort",
        ),
        Err(forwarding::UpstreamError::Tls(_)) => {
            (GatewayError::Upstream.response(request_id), "upstream_tls")
        }
        Err(forwarding::UpstreamError::Connect(_)) => (
            GatewayError::Upstream.response(request_id),
            "upstream_connect",
        ),
        Err(forwarding::UpstreamError::ConnectTimeout(_)) => (
            GatewayError::Timeout.response(request_id),
            "upstream_connect_timeout",
        ),
        Err(forwarding::UpstreamError::Timeout(_)) => (
            GatewayError::Timeout.response(request_id),
            "upstream_timeout",
        ),
        Err(forwarding::UpstreamError::Transport(_)) => (
            GatewayError::Upstream.response(request_id),
            "upstream_error",
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use http::Method;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{
        AppState, DRAIN_TIMEOUT, StartupError, generate_request_id, is_host_and_port,
        is_identifier, run, serve_connections, throughput,
    };
    use crate::config::{
        Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget,
        ValidatedUpstream,
    };

    const VALID: &str = r#"
version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8080"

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
address = "127.0.0.1:9901"

[[upstreams]]
id = "users"
[[upstreams.targets]]
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
methods = ["GET"]
upstream = "users"
[routes.match]
path_type = "prefix"
path = "/api/users"
"#;

    /// A temporary file that removes itself when the test ends.
    struct TempConfig(PathBuf);

    impl TempConfig {
        fn new(name: &str, contents: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("connduit-run-{}-{name}.toml", std::process::id()));
            std::fs::write(&path, contents).expect("write temporary config");
            Self(path)
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn validated() -> ValidatedConfig {
        ValidatedConfig {
            address: "127.0.0.1:8080".parse().expect("the test address parses"),
            timeouts: Timeouts::default(),
            admin_address: "127.0.0.1:9901"
                .parse()
                .expect("the test admin address parses"),
            limits: Limits::default(),
            trusted_proxies: Vec::new(),
            tls: None,
            upstreams: vec![ValidatedUpstream {
                id: "users".to_owned(),
                targets: vec![ValidatedTarget {
                    url: url::Url::parse("http://127.0.0.1:3001").expect("the test URL parses"),
                    ca: None,
                }],
                preserve_host: false,
                max_in_flight: None,
                queue_wait: std::time::Duration::ZERO,
            }],
            routes: vec![ValidatedRoute {
                id: "users-api".to_owned(),
                path: "/api/users".to_owned(),
                path_type: PathType::Prefix,
                strip_prefix: false,
                methods: vec![Method::GET],
                upstream: "users".to_owned(),
            }],
        }
    }

    fn client() -> reqwest::Client {
        crate::forwarding::build_client().expect("the test client builds")
    }

    #[test]
    fn state_is_built_from_a_validated_configuration() {
        let state = AppState::new(validated(), client());

        assert_eq!(state.routes().len(), 1);
        assert!(state.routes().route_for("/api/users/7").is_some());
        assert!(state.routes().route_for("/other").is_none());
        assert_eq!(state.config().address.to_string(), "127.0.0.1:8080");
        assert_eq!(state.config().upstreams[0].id, "users");
    }

    #[test]
    fn a_route_carries_the_upstream_it_names_already_resolved() {
        // Two upstreams, with the route naming the second one: a resolution
        // that always landed on the first position would pass against the
        // single-upstream fixture and fail here.
        let mut config = validated();
        config.upstreams.insert(
            0,
            ValidatedUpstream {
                id: "other".to_owned(),
                targets: vec![ValidatedTarget {
                    url: url::Url::parse("http://127.0.0.1:3002").expect("the test URL parses"),
                    ca: None,
                }],
                preserve_host: false,
                max_in_flight: None,
                queue_wait: std::time::Duration::ZERO,
            },
        );
        let state = AppState::new(config, client());

        let route = state
            .routes()
            .route_for("/api/users")
            .expect("the route matches");

        assert_eq!(route.upstream.id(), "users");
        assert_eq!(
            state
                .upstream_of(&route.upstream)
                .map(|upstream| upstream.id.as_str()),
            Some("users"),
            "the route must reach its own upstream, not whichever one is first"
        );
    }

    #[test]
    fn a_route_naming_no_upstream_resolves_to_nothing() {
        // Validation refuses this configuration; building state from one
        // assembled by hand must neither panic nor quietly pick another
        // upstream. The request path turns the `None` into a 500, which
        // `a_route_with_a_missing_upstream_is_500` covers end to end.
        let mut config = validated();
        config.routes[0].upstream = "absent".to_owned();
        let state = AppState::new(config, client());

        let route = state
            .routes()
            .route_for("/api/users")
            .expect("the route matches");

        assert_eq!(route.upstream.id(), "absent");
        assert!(state.upstream_of(&route.upstream).is_none());
    }

    #[test]
    fn state_resolves_methods_through_the_route_table() {
        let state = AppState::new(validated(), client());

        assert!(matches!(
            state.routes().resolve(
                &crate::routing::NormalizedPath::parse("/api/users").expect("valid"),
                &Method::GET
            ),
            crate::routing::RouteMatch::Matched(_)
        ));
        assert!(matches!(
            state.routes().resolve(
                &crate::routing::NormalizedPath::parse("/api/users").expect("valid"),
                &Method::POST
            ),
            crate::routing::RouteMatch::MethodNotAllowed { .. }
        ));
        assert!(matches!(
            state.routes().resolve(
                &crate::routing::NormalizedPath::parse("/elsewhere").expect("valid"),
                &Method::GET
            ),
            crate::routing::RouteMatch::NotFound
        ));
    }

    #[test]
    fn generated_request_ids_are_unique_and_identifier_shaped() {
        let first = generate_request_id();
        let second = generate_request_id();

        assert_ne!(first, second);
        assert!(is_identifier(&first));
    }

    #[test]
    fn only_identifier_shaped_values_are_reused() {
        assert!(is_identifier("abc-123_X.Y"));
        assert!(!is_identifier(""));
        assert!(!is_identifier("has space"));
        assert!(!is_identifier("has\nnewline"));
        assert!(!is_identifier(&"a".repeat(129)));
    }

    #[test]
    fn the_state_maps_an_exact_route_to_exact_matching() {
        let mut config = validated();
        config.routes[0].path_type = PathType::Exact;
        let state = AppState::new(config, client());

        assert!(matches!(
            state.routes().resolve(
                &crate::routing::NormalizedPath::parse("/api/users").expect("valid"),
                &Method::GET
            ),
            crate::routing::RouteMatch::Matched(_)
        ));
        // Exact matching has no descendants and distinguishes `/a` from `/a/`.
        assert!(matches!(
            state.routes().resolve(
                &crate::routing::NormalizedPath::parse("/api/users/7").expect("valid"),
                &Method::GET
            ),
            crate::routing::RouteMatch::NotFound
        ));
    }

    #[test]
    fn cloning_state_shares_the_client_and_configuration() {
        let state = AppState::new(validated(), client());
        let clone = state.clone();

        // Pointer equality proves the configuration was not duplicated: both
        // handles dereference to the same `Arc` target.
        assert!(std::ptr::eq(state.config(), clone.config()));

        // The route table must be shared, not copied. Comparing lengths would
        // pass for a deep copy, which is what this assertion is here to rule
        // out: axum clones the state twice per request, so a copied table is
        // two allocations of every route on the hot path.
        assert!(
            std::ptr::eq(state.routes(), clone.routes()),
            "cloning the state must share the route table, not duplicate it"
        );
    }

    /// Installing the handlers must neither panic nor resolve on its own: the
    /// future completes only when the process is actually asked to stop.
    #[tokio::test(start_paused = true)]
    async fn the_shutdown_signal_waits_for_an_event() {
        let waited = tokio::time::timeout(
            std::time::Duration::from_secs(3600),
            super::shutdown_signal(),
        )
        .await;

        assert!(waited.is_err(), "no event was sent, so nothing may resolve");
    }

    /// Awaits a `run` that must fail before it starts serving.
    ///
    /// # Why this is not a bare `await`
    ///
    /// `run` binds its listeners and then serves until shutdown, so a
    /// start-up that unexpectedly *succeeds* never returns and the test parks
    /// instead of failing. #436's sweep hit exactly that: deleting the `!`
    /// from `validate_with_budget`'s error check made validation accept an
    /// invalid document, `reports_invalid_configuration` served for ever, and
    /// `cargo mutants` reported `Timeout` for a mutant that
    /// `a_valid_configuration_reaches_the_bind_step` had already caught. The
    /// hang hid the kill.
    ///
    /// Two of these tests look safe because they hold a port, so `run` fails
    /// at `Bind` whatever validation decided. That protection is incidental:
    /// it depends on which error comes first, which is the thing under test.
    ///
    /// This is #428's fix applied to `run`. The call sites keep their own
    /// assertions.
    async fn must_fail_before_serving(
        run: impl std::future::Future<Output = Result<(), StartupError>>,
    ) -> StartupError {
        tokio::time::timeout(std::time::Duration::from_secs(30), run)
            .await
            .expect(
                "start-up did not fail: `run` was still serving after 30s, \
                 so this would have hung instead of failing",
            )
            .expect_err("start-up must fail")
    }

    #[tokio::test]
    async fn reports_a_missing_configuration_file() {
        let path =
            std::env::temp_dir().join(format!("connduit-run-absent-{}.toml", std::process::id()));

        let error = must_fail_before_serving(run(&path)).await;

        assert!(
            matches!(
                error,
                StartupError::Config(super::config::ConfigError::NotFound { .. })
            ),
            "expected NotFound, got: {error}"
        );
    }

    #[tokio::test]
    async fn reports_invalid_configuration() {
        let file = TempConfig::new("invalid", &VALID.replace("version = 2", "version = 3"));

        let error = must_fail_before_serving(run(&file.0)).await;

        match error {
            StartupError::Invalid { errors, .. } => {
                assert!(!errors.is_empty(), "validation must report a field");
                assert!(
                    errors.iter().any(|error| error.field == "version"),
                    "error must name the field, got {errors:?}"
                );
            }
            other => panic!("expected Invalid, got: {other}"),
        }
    }

    #[tokio::test]
    async fn a_valid_configuration_reaches_the_bind_step() {
        // Occupy a port so binding fails. Reaching `Bind` proves the run path
        // got past loading, validation, and state construction.
        let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a port");
        let address = occupied.local_addr().expect("read the local address");
        let file = TempConfig::new(
            "occupied",
            &VALID.replace("127.0.0.1:8080", &address.to_string()),
        );

        let error = must_fail_before_serving(run(&file.0)).await;

        assert!(
            matches!(error, StartupError::Bind { .. }),
            "expected Bind, got: {error}"
        );
    }

    #[test]
    fn a_host_is_a_name_or_an_address_with_an_optional_port() {
        for valid in [
            "example.com",
            "example.com:8443",
            "EXAMPLE.com",
            "my_service.internal",
            "localhost",
            "127.0.0.1",
            "127.0.0.1:8080",
            "[::1]",
            "[::1]:8080",
            "[2001:db8::1]:443",
            "example.com:",
            // The highest port there is. The boundary is asserted from both
            // sides so a range check cannot be off by one.
            "example.com:65535",
        ] {
            assert!(is_host_and_port(valid), "{valid:?} must be accepted");
        }
    }

    #[test]
    fn a_host_with_anything_else_is_refused() {
        let long = "a".repeat(254);
        for invalid in [
            "",
            " ",
            "a b",
            "a b/c@d",
            "user@example.com",
            "evil.example, other",
            "http://x/",
            "example.com/path",
            "example.com:port",
            "example.com:123456",
            // Five digits, so the length check accepts them; they are still
            // not ports. `example.com:123456` above is caught by the length
            // check alone, which is why it never exercised the range.
            "example.com:65536",
            "example.com:99999",
            "localhost:99999",
            ":8080",
            "[::1",
            "[::1]x",
            "[not-an-address]",
            "::1",
            "exam\u{e9}ple.com",
            long.as_str(),
        ] {
            assert!(!is_host_and_port(invalid), "{invalid:?} must be refused");
        }
    }
    /// Idle bounds far enough out that only the thing under test can cut a
    /// connection, as `src/throughput.rs`'s own tests use `LONG` for.
    const LONG: std::time::Duration = std::time::Duration::from_secs(3600);

    /// One connection, then nothing: an in-memory stand-in for the listener.
    ///
    /// `serve_connections` is generic over [`axum::serve::Listener`], so the
    /// whole stack it assembles -- the socket byte counter below the TLS
    /// position, the read gate, the two idle deadlines and the response
    /// throughput floor -- can be driven over a `DuplexStream` under a paused
    /// clock. A real client socket cannot be: `throughput::WINDOW` is a fixed
    /// ten seconds, so an end-to-end cut by the floor costs twenty seconds of
    /// wall clock, and `AGENTS.md` section 8 forbids sleeping for it.
    struct OneConnection(Option<tokio::io::DuplexStream>);

    impl axum::serve::Listener for OneConnection {
        type Io = tokio::io::DuplexStream;
        type Addr = std::net::SocketAddr;

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            match self.0.take() {
                Some(io) => (
                    io,
                    "127.0.0.1:50000".parse().expect("the peer address parses"),
                ),
                // One connection only: park rather than hand out a second.
                None => std::future::pending().await,
            }
        }

        fn local_addr(&self) -> std::io::Result<Self::Addr> {
            Ok("127.0.0.1:8080".parse().expect("the local address parses"))
        }
    }

    /// [`validated`] with the floor at `rate` bytes a second and idle bounds
    /// that cannot fire first.
    fn floored(rate: u64) -> ValidatedConfig {
        let mut config = validated();
        config.limits.min_response_rate = rate;
        config.timeouts.client_header = LONG;
        config.timeouts.read_idle = LONG;
        config.timeouts.write_idle = LONG;
        config
    }

    /// Serves one connection, asks for something no route matches, and reads
    /// the gateway's own answer one byte every `step` of paused time. Returns
    /// `true` if the gateway closed the connection.
    ///
    /// The answer is generated locally, so no upstream is involved and every
    /// byte of I/O is in memory: the `serve_connections` wiring is the only
    /// thing under test. It is also small enough for hyper to take the whole
    /// body in one go, which is why the floor is not what these two tests are
    /// about -- see `the_serve_wiring_cuts_a_client_that_trickles`.
    async fn trickled_locally(config: ValidatedConfig, step: std::time::Duration) -> bool {
        // Smaller than any response head, so the gateway's write blocks with
        // bytes still owed.
        let (server, mut peer) = tokio::io::duplex(8);
        let serving = tokio::spawn(serve_connections(
            OneConnection(Some(server)),
            AppState::new(config, client()),
            std::future::pending(),
            DRAIN_TIMEOUT,
        ));

        peer.write_all(b"GET /nothing-routed HTTP/1.1\r\nHost: gateway\r\n\r\n")
            .await
            .expect("the request head is written");

        let closed = tokio::time::timeout(throughput::WINDOW * 6, async {
            let mut byte = [0u8; 1];
            loop {
                match peer.read(&mut byte).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        tokio::time::advance(step).await;
                        tokio::task::yield_now().await;
                    }
                }
            }
        })
        .await;

        serving.abort();
        closed.is_ok()
    }

    /// The read deadline resumes once a response is done: between requests the
    /// pending read is the keep-alive wait, and it is bounded.
    ///
    /// Dropping the `GatedResponse` wrapper from `serve_connections` passed all
    /// 550 tests. With it gone, `request_started` suspends the gate and nothing
    /// ever un-suspends it, so `poll_read` takes the suspended arm for the rest
    /// of the connection's life and an idle client is never cut: one
    /// connection held open for ever, which is what `read_idle` exists to
    /// prevent. The suite's only test in which `read_idle` cuts anything stalls
    /// inside a *request body*, where the gate has been un-suspended by the
    /// body wrapper; nothing covered the wait between two requests. The first
    /// pass's I30 breaks the same claim one layer down and is caught only by a
    /// test that never finishes (#428); this one fails an assertion.
    #[tokio::test(start_paused = true)]
    async fn the_serve_wiring_bounds_the_keep_alive_wait() {
        const READ_IDLE: std::time::Duration = std::time::Duration::from_secs(5);

        let mut config = floored(0);
        config.timeouts.read_idle = READ_IDLE;

        // Room for the whole answer, so the exchange finishes and the
        // connection goes back to waiting for a request head.
        let (server, mut peer) = tokio::io::duplex(8192);
        let serving = tokio::spawn(serve_connections(
            OneConnection(Some(server)),
            AppState::new(config, client()),
            std::future::pending(),
            DRAIN_TIMEOUT,
        ));

        peer.write_all(b"GET /nothing-routed HTTP/1.1\r\nHost: gateway\r\n\r\n")
            .await
            .expect("the request head is written");

        let mut answer = [0u8; 8192];
        let taken = peer.read(&mut answer).await.expect("the answer arrives");
        assert!(taken > 0, "the gateway answers before anything is bounded");

        // Then silence from the client. `client_header` is an hour here, so
        // the keep-alive wait can only be bounded by `read_idle`.
        let closed = tokio::time::timeout(READ_IDLE * 6, async {
            let mut byte = [0u8; 1];
            while let Ok(taken) = peer.read(&mut byte).await {
                if taken == 0 {
                    break;
                }
            }
        })
        .await;
        serving.abort();

        assert!(
            closed.is_ok(),
            "an idle keep-alive connection must be cut at read_idle"
        );
    }

    /// `watching_socket`, as `serve_connections` wires it: #387's defect, end
    /// to end.
    ///
    /// A client taking a byte at a time is draining the socket, so `write_idle`
    /// must not cut it -- and over this stack nothing *but* the socket byte
    /// counter says so, because `after_buffered_write` deliberately does not
    /// clear the deadline on a successful write (#333) and hyper never reaches
    /// an inner flush while its write buffer is full. Dropping
    /// `.watching_socket(..)` from the stream passed all 550 tests: the
    /// mechanism has two unit tests in `src/idle.rs`, which the first pass's
    /// I10 confirmed, and the line that installs it had none.
    #[tokio::test(start_paused = true)]
    async fn the_serve_wiring_credits_the_socket_against_the_write_deadline() {
        const WRITE_IDLE: std::time::Duration = std::time::Duration::from_secs(5);
        const STEP: std::time::Duration = std::time::Duration::from_secs(2);

        let mut config = floored(0);
        // Tight enough that this client is cut inside three steps unless the
        // bytes the socket took reach the deadline.
        config.timeouts.write_idle = WRITE_IDLE;

        assert!(
            !trickled_locally(config, STEP).await,
            "a client the socket is draining must not be cut by write_idle"
        );
    }
    /// A backend that answers every request with `size` bytes of declared body.
    ///
    /// Real TCP, because `reqwest` has no in-memory transport, and that is why
    /// the two tests below do not start paused. A paused clock knows nothing
    /// about I/O: with no runnable task the runtime polls the I/O driver once
    /// with a zero timeout and then advances the clock to the next timer, so a
    /// real round trip in flight under a paused clock races the upstream
    /// deadlines and loses -- however far out those deadlines are set, because
    /// auto-advance jumps *to* the timer. The tests therefore do the round trip
    /// in real time and pause once the response head has arrived, after which
    /// the only deadlines left belong to the client socket, which is in memory.
    async fn backend(size: usize) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a backend port");
        let address = listener.local_addr().expect("read the backend address");

        tokio::spawn(async move {
            while let Ok((mut socket, _peer)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut head = [0u8; 2048];
                    let _ = socket.read(&mut head).await;
                    // Head and body in one write, so the whole response is on
                    // its way before anything is paused.
                    let mut answer =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").into_bytes();
                    answer.resize(answer.len() + size, b'y');
                    let _ = socket.write_all(&answer).await;
                });
            }
        });

        address
    }

    /// One outcome's counter, as `tests/response_rate_tests.rs` reads them.
    fn counted(state: &AppState, outcome: crate::telemetry::counters::Outcome) -> u64 {
        state
            .counters()
            .snapshot()
            .outcomes
            .iter()
            .find(|entry| entry.outcome == outcome.code())
            .map_or(0, |entry| entry.count)
    }

    /// Forwards one request to a backend whose body is far larger than hyper's
    /// write buffer, then reads the answer one byte at a time under a paused
    /// clock. Returns whether the gateway closed the connection, and the state
    /// whose counters say how it ended.
    ///
    /// The body has to be large. A response hyper can buffer whole is handed
    /// over and dropped before the socket has taken any of it, which disarms
    /// the floor by design -- the gateway stops owing bytes the moment the body
    /// is gone, and a small answer to a slow client is `write_idle`'s business,
    /// not the floor's. 256 KiB keeps the body in flight for the whole test,
    /// which is the state ADR-0023 is about.
    async fn trickled_from_upstream(rate: u64) -> (bool, AppState) {
        // One byte every quarter-window is 0.4 bytes a second: below any floor
        // an operator could configure.
        served_from_upstream(rate, 8, 1, throughput::WINDOW / 4).await
    }

    /// Forwards one large response and reads it back `chunk` bytes at a time,
    /// advancing `step` of paused time between reads, through a pipe of
    /// `pipe` bytes. Returns whether the gateway closed the connection, and
    /// the state whose counters say how it ended.
    ///
    /// The pipe has to be far smaller than the body: the gateway's write then
    /// blocks with bytes still owed, which is the only state in which the
    /// floor's window runs at all.
    async fn served_from_upstream(
        rate: u64,
        pipe: usize,
        chunk: usize,
        step: std::time::Duration,
    ) -> (bool, AppState) {
        const BODY: usize = 256 * 1024;

        let upstream = backend(BODY).await;
        let mut config = floored(rate);
        config.upstreams[0].targets[0].url =
            url::Url::parse(&format!("http://{upstream}")).expect("the backend URL parses");

        let state = AppState::new(config, client());
        // Smaller than the response head, so the gateway's write blocks with
        // the response still owed and a window runs while it is blocked.
        let (server, mut peer) = tokio::io::duplex(pipe);
        let serving = tokio::spawn(serve_connections(
            OneConnection(Some(server)),
            state.clone(),
            std::future::pending(),
            DRAIN_TIMEOUT,
        ));

        peer.write_all(b"GET /api/users HTTP/1.1\r\nHost: gateway\r\n\r\n")
            .await
            .expect("the request head is written");

        // The upstream round trip, in real time. Its first byte reaching the
        // client proves the response has started and that no upstream deadline
        // is still pending.
        // A real-time bound, because the clock is not paused yet and a
        // gateway that never answers would otherwise hang the test rather
        // than fail it (#428).
        let mut byte = [0u8; 1];
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            peer.read_exact(&mut byte),
        )
        .await
        .expect("the gateway answers within ten seconds")
        .expect("the response head begins");

        tokio::time::pause();

        let mut taken = vec![0u8; chunk];
        let closed = tokio::time::timeout(throughput::WINDOW * 6, async {
            loop {
                match peer.read(&mut taken).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        tokio::time::advance(step).await;
                        tokio::task::yield_now().await;
                    }
                }
            }
        })
        .await;

        // The record is finished when the response body is dropped, which is
        // part of the same task teardown that closes the socket; the client's
        // EOF does not order the two. Yield until the count settles rather
        // than racing it.
        for _ in 0..64 {
            if counted(&state, crate::telemetry::counters::Outcome::ClientTooSlow) > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }

        serving.abort();
        (closed.is_ok(), state)
    }

    /// The floor's whole chain, end to end: it is installed on the stream, the
    /// response body arms it, it reaches the request as an extension, `forward`
    /// reads it back, and `RecordedStream` reports the cut as
    /// `client_too_slow` rather than as the `client_abort` every other
    /// mid-response ending produces.
    ///
    /// Five separate faults -- dropping `with_rate_floor`, dropping the
    /// `MeteredResponse`, not inserting the extension, not reading it in
    /// `forward`, and passing `floor: None` to the exchange -- each passed all
    /// 550 tests on their own. #401's brief records the first of them as
    /// having been found by hand. The reason none of them failed anything is
    /// `tests/response_rate_tests.rs`: all three of its tests use a prompt
    /// client, and the only thing any of them asserts about the floor is that
    /// `ClientTooSlow` is **zero**. A feature whose end-to-end tests only ever
    /// assert that it did not fire cannot tell a working one from an absent
    /// one.
    #[tokio::test]
    async fn the_serve_wiring_cuts_a_client_that_trickles() {
        use crate::telemetry::counters::Outcome;

        let (closed, state) = trickled_from_upstream(1024).await;

        assert!(closed, "a configured floor must cut a client that trickles");
        assert_eq!(
            counted(&state, Outcome::ClientTooSlow),
            1,
            "the gateway cut this connection, so the event must say so"
        );
        assert_eq!(
            counted(&state, Outcome::ClientAbort),
            0,
            "a floor cut must not be reported as a client that left"
        );
    }

    /// The pair, and the reason the floor can ship off by default: with
    /// `min_response_rate` unset the same client is served. It is also the
    /// control for the test above -- it shows the cut there comes from the
    /// floor and not from anything else in the stack.
    #[tokio::test]
    async fn the_serve_wiring_leaves_a_trickling_client_alone_with_no_floor() {
        use crate::telemetry::counters::Outcome;

        let (closed, state) = trickled_from_upstream(0).await;

        assert!(
            !closed,
            "off means off: no floor is created, so nothing is counted or cut"
        );
        assert_eq!(counted(&state, Outcome::ClientTooSlow), 0);
    }

    /// The floor measures the socket the write deadline watches, not a counter
    /// of its own.
    ///
    /// L5 in `MUTATION_PASSES.md` replaces the shared `socket` handed to
    /// `with_rate_floor` with a fresh `SocketProgress`. Both the floor and the
    /// write deadline still exist and are still installed, so every test that
    /// asserts a trickling client *is* cut stays green -- a floor reading a
    /// counter stuck at zero cuts even more eagerly than a working one. The
    /// fault only shows from the other side: a client that **is** keeping up
    /// is cut as well, because the floor never sees the bytes it took.
    ///
    /// That is the gap this closes. Every other floor test either trickles
    /// (cut, under the fault too) or configures no floor at all (nothing is
    /// created, so no counter identity matters). None of them serves a client
    /// that meets the floor, which is the only case that can tell the two
    /// counters apart.
    ///
    /// The arithmetic, with `WINDOW` at ten seconds: 1 KiB taken every
    /// quarter-window is 409 bytes a second against a 256-byte floor, so the
    /// requirement is met with room to spare, while a 1 KiB pipe against a
    /// 256 KiB body keeps the write blocked and the window running.
    #[tokio::test]
    async fn the_serve_wiring_does_not_cut_a_client_that_meets_the_floor() {
        use crate::telemetry::counters::Outcome;

        let (closed, state) = served_from_upstream(256, 1024, 1024, throughput::WINDOW / 4).await;

        assert!(
            !closed,
            "this client takes 409 bytes a second against a 256-byte floor, \
             so the floor it meets must not cut it"
        );
        assert_eq!(
            counted(&state, Outcome::ClientTooSlow),
            0,
            "nothing was cut, so nothing may be counted as too slow"
        );
    }

    /// A throwaway server identity on disk, removed when the test ends.
    ///
    /// `tls::load_server` takes paths, so a test that needs `config.tls` to be
    /// `Some(..)` has to write a pair out. `tests/tls_listener_tests.rs` has
    /// the same shape for the same reason; this one lives in the crate because
    /// `serve_connections` is private.
    struct Identity {
        directory: PathBuf,
        certificate: rustls::pki_types::CertificateDer<'static>,
        tls: crate::tls::ServerTls,
    }

    impl Identity {
        fn new(name: &str) -> Self {
            let directory = std::env::temp_dir()
                .join(format!("connduit-serve-tls-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&directory).expect("create the temporary directory");

            let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
                .expect("generate a throwaway certificate");
            let certificate_path = directory.join("server.crt");
            let key_path = directory.join("server.key");
            std::fs::write(&certificate_path, generated.cert.pem()).expect("write the certificate");
            std::fs::write(&key_path, generated.signing_key.serialize_pem())
                .expect("write the key");

            Self {
                tls: crate::tls::load_server(&certificate_path, &key_path)
                    .expect("the generated pair loads"),
                certificate: generated.cert.der().clone(),
                directory,
            }
        }

        /// Drives the client half of the handshake, trusting this identity
        /// alone.
        async fn connect(
            &self,
            io: tokio::io::DuplexStream,
        ) -> tokio_rustls::client::TlsStream<tokio::io::DuplexStream> {
            use std::sync::Arc;

            let mut roots = rustls::RootCertStore::empty();
            roots
                .add(self.certificate.clone())
                .expect("the certificate is a usable trust anchor");
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();

            tokio_rustls::TlsConnector::from(Arc::new(config))
                .connect(
                    rustls::pki_types::ServerName::try_from("localhost")
                        .expect("a valid server name"),
                    io,
                )
                .await
                .expect("the handshake completes")
        }
    }

    impl Drop for Identity {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    /// Forwards one request over TLS, through `serve_connections`'s own
    /// wiring, and returns the gateway's answer.
    ///
    /// Criterion 1 of #435: an end-to-end TLS connection through
    /// `serve_connections` under a paused clock, over the `OneConnection`
    /// listener. Nothing else reaches that path. `tests/tls_listener_tests.rs`
    /// drives TLS through `serve`, which binds a real port, and
    /// `src/throughput.rs`'s `over_tls_only_the_bytes_the_socket_took_count`
    /// says in its own doc comment that it *models* the wiring "as `serve`
    /// wraps it" -- by construction, so it cannot observe the line that wraps.
    ///
    /// Not `start_paused`: the upstream round trip runs in real time for the
    /// reason [`backend`] gives. The handshake itself does run under a paused
    /// clock in `over_tls_only_the_bytes_the_socket_took_count`, so the pause
    /// is not what this avoids -- `reqwest` is.
    async fn forwarded_over_tls(identity: &Identity, body: usize) -> String {
        let upstream = backend(body).await;
        let mut config = floored(0);
        config.tls = Some(identity.tls.clone());
        config.upstreams[0].targets[0].url =
            url::Url::parse(&format!("http://{upstream}")).expect("the backend URL parses");

        // Room for the whole answer, so this test is about the wiring and not
        // about any deadline.
        let (server, client_io) = tokio::io::duplex(64 * 1024);
        let serving = tokio::spawn(serve_connections(
            OneConnection(Some(server)),
            AppState::new(config, client()),
            std::future::pending(),
            DRAIN_TIMEOUT,
        ));

        let mut peer = identity.connect(client_io).await;
        peer.write_all(b"GET /api/users HTTP/1.1\r\nHost: gateway\r\n\r\n")
            .await
            .expect("the request head is written");

        // Reads until the whole body is in rather than a fixed count: the
        // response head's length is hyper's business, not this test's.
        // Bounded, so a gateway that never answers fails this test rather
        // than hanging it (#428).
        let want = "y".repeat(body);
        let answer = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let mut answer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match peer.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(taken) => answer.extend_from_slice(&chunk[..taken]),
                }
                if String::from_utf8_lossy(&answer).contains(&want) {
                    break;
                }
            }
            answer
        })
        .await
        .expect("the gateway answers within ten seconds");

        serving.abort();
        String::from_utf8_lossy(&answer).into_owned()
    }

    /// The TLS path through `serve_connections`, end to end.
    ///
    /// A request arrives over a real handshake, is forwarded, and the answer
    /// comes back encrypted. The whole stack `serve_connections` assembles is
    /// in the path: the socket byte counter below the TLS position, the
    /// handshake under its own deadline, the read gate and both idle bounds.
    #[tokio::test]
    async fn the_serve_wiring_serves_a_request_over_tls() {
        const BODY: usize = 64;

        let identity = Identity::new("forwarded");
        let answer = forwarded_over_tls(&identity, BODY).await;

        assert!(
            answer.starts_with("HTTP/1.1 200 OK"),
            "the gateway answers over TLS: {answer:?}"
        );
        assert!(
            answer.contains(&"y".repeat(BODY)),
            "the upstream body arrives intact over TLS"
        );
    }
}
