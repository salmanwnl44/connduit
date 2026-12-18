//! Semantic validation for the v0.1.0 configuration contract.
//!
//! Every problem is collected in one pass, so an operator fixes the file once
//! instead of one restart at a time. Each error names a dotted field path, and
//! `attach_locations` adds a source line when the key is unambiguous.
//!
//! Validation maps the file onto [`ValidatedConfig`], which keeps the shape the
//! routing and forwarding layers already consume.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use http::Method;
use url::Url;

use super::{AppConfig, PathType, SUPPORTED_VERSION, budget, locate, units};

/// A configuration that passed every validation rule.
#[derive(Debug)]
pub struct ValidatedConfig {
    /// Listener address that parsed as a socket address.
    pub address: SocketAddr,
    /// Proxies whose forwarding metadata and request IDs are trusted.
    ///
    /// Empty means none: inbound identifiers are always replaced.
    pub trusted_proxies: Vec<units::Cidr>,
    /// The listener's TLS identity. `None` means the listener is plaintext.
    pub tls: Option<crate::tls::ServerTls>,
    /// Parsed deadlines from `[timeouts]`.
    pub timeouts: Timeouts,
    /// Parsed capacity limits from `[limits]`.
    pub limits: Limits,
    /// Address of the admin listener.
    pub admin_address: SocketAddr,
    /// Upstreams with parsed origin URLs, in file order.
    pub upstreams: Vec<ValidatedUpstream>,
    /// Routes with parsed methods, in file order.
    pub routes: Vec<ValidatedRoute>,
}

impl ValidatedConfig {
    /// Returns `true` when `peer` is a configured trusted proxy.
    #[must_use]
    pub fn trusts(&self, peer: std::net::IpAddr) -> bool {
        self.trusted_proxies
            .iter()
            .any(|proxy| proxy.contains(peer))
    }
}

/// Parsed deadlines from the `[timeouts]` table.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Time allowed to receive a complete request head.
    pub client_header: Duration,
    /// Time allowed to establish the upstream connection.
    pub upstream_connect: Duration,
    /// Time allowed until upstream response headers arrive.
    pub upstream_ttfb: Duration,
    /// Maximum idle time waiting for bytes from either side.
    pub read_idle: Duration,
    /// Maximum idle time writing bytes to either side.
    pub write_idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            client_header: Duration::from_secs(10),
            upstream_connect: Duration::from_secs(5),
            upstream_ttfb: Duration::from_secs(60),
            read_idle: Duration::from_secs(60),
            write_idle: Duration::from_secs(30),
        }
    }
}

/// The largest in-flight limit accepted, globally or for one upstream.
pub const MAX_IN_FLIGHT: usize = 1_000_000;

/// The largest request-head cap accepted, in bytes.
pub const MAX_HEADER_BYTES: usize = 16 * 1024 * 1024;

/// The largest header count accepted.
pub const MAX_HEADER_COUNT: usize = 10_000;

/// The longest timeout or queue wait accepted.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// The smallest request-head cap the HTTP layer supports.
pub const MIN_HEADER_BYTES: usize = 8192;

/// The largest response throughput floor accepted, in bytes per second.
///
/// A gibibyte a second is not a protection setting: no client reaching this
/// gateway over a network can sustain it, so a floor at or above it cuts every
/// client, healthy or not, and is a typo rather than a policy. The ceiling
/// also keeps the per-window requirement (`rate * 10`) far inside a `u64`.
pub const MAX_RESPONSE_RATE: u64 = 1024 * 1024 * 1024;

/// Parsed capacity limits from the `[limits]` table.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Maximum concurrently accepted connections.
    pub max_connections: usize,
    /// Maximum in-flight requests across all upstreams.
    pub max_in_flight: usize,
    /// Maximum bytes in a request head.
    pub max_header_bytes: usize,
    /// Maximum number of request headers.
    pub max_header_count: usize,
    /// Maximum request body size in bytes.
    pub max_request_body: u64,
    /// Bytes per second a client must take while a response body is written.
    /// `0` is off, which is the default (ADR-0023).
    pub min_response_rate: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 1000,
            max_in_flight: 800,
            max_header_bytes: 16_384,
            max_header_count: 100,
            max_request_body: 10 * 1024 * 1024,
            min_response_rate: 0,
        }
    }
}

/// One target of an upstream: a parsed origin and the roots trusted for it.
///
/// The URL is also the target's identity. The reload fingerprint includes it
/// (design section 10.1), so changing a target's URL resets that target's
/// runtime state, which is what the design requires of a stable identifier.
#[derive(Debug)]
pub struct ValidatedTarget {
    /// Parsed origin URL. The path is always `/`.
    pub url: Url,
    /// Extra certificate authorities trusted for this target only.
    pub ca: Option<crate::tls::TrustRoots>,
}

/// An upstream and its targets, each with a parsed origin-only URL.
#[derive(Debug)]
pub struct ValidatedUpstream {
    /// Identifier referenced by routes.
    pub id: String,
    /// The upstream's targets, in document order.
    ///
    /// Validation never produces an empty list, but the field is public, so a
    /// caller that builds the type by hand can. Read it with `first` rather
    /// than by index; a gateway must not panic on a hand-built value.
    pub targets: Vec<ValidatedTarget>,
    /// Whether the inbound `Host` is preserved instead of rewritten.
    pub preserve_host: bool,
    /// Per-upstream in-flight limit, when configured.
    pub max_in_flight: Option<usize>,
    /// Maximum time a request may wait for a per-upstream permit.
    pub queue_wait: Duration,
}

/// A route whose path, methods, and upstream reference are valid.
#[derive(Debug)]
pub struct ValidatedRoute {
    /// Stable identifier.
    pub id: String,
    /// Absolute route path, matched case-sensitively.
    pub path: String,
    /// Whether the path is matched exactly or as a prefix.
    pub path_type: PathType,
    /// Whether the matched prefix is removed before forwarding.
    pub strip_prefix: bool,
    /// Parsed methods.
    pub methods: Vec<Method>,
    /// Identifier of the upstream that serves this route.
    pub upstream: String,
}

/// A semantic problem with a configuration value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// Dotted path to the offending field.
    pub field: String,
    /// What is wrong, and what is accepted where useful.
    pub message: String,
    /// 1-based source line, when it can be determined without guessing.
    pub line: Option<usize>,
}

impl ValidationError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            line: None,
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.field, self.message)?;
        if let Some(line) = self.line {
            write!(formatter, " (line {line})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationError {}

/// Attaches a source line to each error that does not already have one.
pub(crate) fn attach_locations(source: &str, errors: &mut [ValidationError]) {
    for error in errors.iter_mut() {
        if error.line.is_none() {
            error.line = locate::line_of(source, &error.field);
        }
    }
}

/// Renders errors one per line, indented, for an operator-facing message.
#[must_use]
pub fn format_validation_errors(errors: &[ValidationError]) -> String {
    errors
        .iter()
        .map(|error| format!("  {error}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Applies every rule and returns a parsed, immutable configuration.
///
/// # Errors
///
/// Returns every [`ValidationError`] found. The list is never empty on failure.
pub fn validate_config(config: AppConfig) -> Result<ValidatedConfig, Vec<ValidationError>> {
    validate_with_budget(config, budget::fd_budget())
}

fn validate_with_budget(
    config: AppConfig,
    fd_budget: u64,
) -> Result<ValidatedConfig, Vec<ValidationError>> {
    let mut errors = Vec::new();

    validate_version(&config, &mut errors);

    let (listener, trusted_proxies, tls) = validate_listeners(&config, &mut errors);
    let admin = validate_admin(&config, &mut errors);

    // Two listeners cannot share a port. A wildcard address conflicts with any
    // address on the same port, not only with the identical one.
    if let (Some(listener), Some(admin)) = (listener, admin) {
        if addresses_conflict(listener, admin) {
            errors.push(ValidationError::new(
                "admin.address",
                format!(
                    "conflicts with listeners[0].address ({listener}); the admin listener must bind elsewhere"
                ),
            ));
        }
    }

    let limits = validate_limits(&config, fd_budget, &mut errors);
    let timeouts = validate_timeouts(&config, &mut errors);

    let (upstream_ids, upstreams) = validate_upstreams(&config, &mut errors);
    let routes = validate_routes(&config, &upstream_ids, &mut errors);

    if !errors.is_empty() {
        return Err(errors);
    }

    let Some(address) = listener else {
        // Unreachable when no errors were collected, but a fallback keeps this
        // free of an `expect` on the startup path.
        return Err(vec![ValidationError::new(
            "listeners[0].address",
            "invalid socket address",
        )]);
    };

    let Some(timeouts) = timeouts else {
        return Err(vec![ValidationError::new("timeouts", "invalid duration")]);
    };

    let Some(limits) = limits else {
        return Err(vec![ValidationError::new("limits", "invalid limit")]);
    };

    let Some(admin_address) = admin else {
        return Err(vec![ValidationError::new(
            "admin.address",
            "invalid socket address",
        )]);
    };

    Ok(ValidatedConfig {
        address,
        trusted_proxies,
        tls,
        timeouts,
        limits,
        admin_address,
        upstreams,
        routes,
    })
}

fn validate_version(config: &AppConfig, errors: &mut Vec<ValidationError>) {
    if config.version == SUPPORTED_VERSION {
        return;
    }

    let message = if config.version == 1 {
        "version 1 is the v0.0.1 schema and is no longer supported; \
         see docs/operations/migration-v0.0.1-to-v0.1.0.md"
            .to_owned()
    } else {
        format!(
            "unsupported version {}; expected {SUPPORTED_VERSION}",
            config.version
        )
    };

    errors.push(ValidationError::new("version", message));
}

fn validate_listeners(
    config: &AppConfig,
    errors: &mut Vec<ValidationError>,
) -> (
    Option<SocketAddr>,
    Vec<units::Cidr>,
    Option<crate::tls::ServerTls>,
) {
    if config.listeners.is_empty() {
        errors.push(ValidationError::new(
            "listeners",
            "at least one listener is required",
        ));
        return (None, Vec::new(), None);
    }

    if config.listeners.len() > 1 {
        errors.push(ValidationError::new(
            "listeners",
            "only one listener is supported",
        ));
    }

    let mut names: Vec<&str> = Vec::new();
    let mut first_address = None;
    let mut trusted_proxies = Vec::new();
    let mut first_tls = None;

    for (index, listener) in config.listeners.iter().enumerate() {
        let name = listener.name.trim();

        if name.is_empty() {
            errors.push(ValidationError::new(
                format!("listeners[{index}].name"),
                "must not be empty",
            ));
        } else if names.contains(&name) {
            errors.push(ValidationError::new(
                format!("listeners[{index}].name"),
                format!("duplicate listener name \"{name}\""),
            ));
        } else {
            names.push(name);
        }

        // The certificate and key are read and checked against each other
        // now, so a bad file is a validation error and not a startup surprise.
        if let Some(tls) = &listener.tls {
            match crate::tls::load_server(&tls.certificate, &tls.private_key) {
                Ok(loaded) => {
                    if index == 0 {
                        first_tls = Some(loaded);
                    }
                }
                Err(crate::tls::ServerTlsError::Certificate(message)) => errors.push(
                    ValidationError::new(format!("listeners[{index}].tls.certificate"), message),
                ),
                Err(crate::tls::ServerTlsError::PrivateKey(message)) => errors.push(
                    ValidationError::new(format!("listeners[{index}].tls.private_key"), message),
                ),
            }
        }

        for (proxy_index, proxy) in listener.trusted_proxies.iter().enumerate() {
            match units::parse_cidr(proxy) {
                Ok(cidr) => trusted_proxies.push(cidr),
                Err(message) => errors.push(ValidationError::new(
                    format!("listeners[{index}].trusted_proxies[{proxy_index}]"),
                    message,
                )),
            }
        }

        match listener.address.parse::<SocketAddr>() {
            Ok(address) => {
                if address.port() == 0 {
                    errors.push(ValidationError::new(
                        format!("listeners[{index}].address"),
                        PORT_ZERO,
                    ));
                }
                if index == 0 {
                    first_address = Some(address);
                }
            }
            Err(_) => errors.push(ValidationError::new(
                format!("listeners[{index}].address"),
                format!(
                    "invalid socket address \"{}\"; expected host:port",
                    listener.address
                ),
            )),
        }
    }

    (first_address, trusted_proxies, first_tls)
}

/// Port `0` asks the operating system for any free port. The gateway would
/// start on a port nothing announces, so a fixed port is required.
const PORT_ZERO: &str = "port 0 is not allowed; choose a fixed port";

fn validate_admin(config: &AppConfig, errors: &mut Vec<ValidationError>) -> Option<SocketAddr> {
    match config.admin.address.parse::<SocketAddr>() {
        Ok(address) => {
            if address.port() == 0 {
                errors.push(ValidationError::new("admin.address", PORT_ZERO));
            }
            if !address.ip().is_loopback() && !config.admin.allow_remote {
                errors.push(ValidationError::new(
                    "admin.address",
                    format!(
                        "{address} is not loopback; set admin.allow_remote = true to expose it deliberately"
                    ),
                ));
            }
            Some(address)
        }
        Err(_) => {
            errors.push(ValidationError::new(
                "admin.address",
                format!(
                    "invalid socket address \"{}\"; expected host:port",
                    config.admin.address
                ),
            ));
            None
        }
    }
}

fn addresses_conflict(listener: SocketAddr, admin: SocketAddr) -> bool {
    listener.port() == admin.port()
        && (listener.ip() == admin.ip()
            || listener.ip().is_unspecified()
            || admin.ip().is_unspecified())
}

fn validate_limits(
    config: &AppConfig,
    fd_budget: u64,
    errors: &mut Vec<ValidationError>,
) -> Option<Limits> {
    let limits = &config.limits;

    for (field, value) in [
        ("max_connections", limits.max_connections),
        ("max_in_flight", limits.max_in_flight),
        ("max_header_bytes", limits.max_header_bytes),
        ("max_header_count", limits.max_header_count),
    ] {
        if value == 0 {
            errors.push(ValidationError::new(
                format!("limits.{field}"),
                "must be at least 1",
            ));
        }
    }

    // Ceilings keep a typo from becoming a startup panic or an allocation the
    // process cannot make. `max_connections` is bounded by the descriptor
    // budget below.
    for (field, value, ceiling) in [
        ("max_in_flight", limits.max_in_flight, MAX_IN_FLIGHT),
        (
            "max_header_bytes",
            limits.max_header_bytes,
            MAX_HEADER_BYTES,
        ),
        (
            "max_header_count",
            limits.max_header_count,
            MAX_HEADER_COUNT,
        ),
    ] {
        if value > ceiling {
            errors.push(ValidationError::new(
                format!("limits.{field}"),
                format!("must be at most {ceiling}"),
            ));
        }
    }

    // The HTTP layer cannot run with a read buffer below this size, so a
    // smaller cap could not be honoured.
    if limits.max_header_bytes != 0 && limits.max_header_bytes < MIN_HEADER_BYTES {
        errors.push(ValidationError::new(
            "limits.max_header_bytes",
            format!("must be at least {MIN_HEADER_BYTES}"),
        ));
    }

    let max_request_body = match units::parse_size(&limits.max_request_body) {
        Ok(bytes) => Some(bytes),
        Err(message) => {
            errors.push(ValidationError::new("limits.max_request_body", message));
            None
        }
    };

    // The one field in this table where `0` is meaningful rather than wrong:
    // it is the default and it turns the response throughput floor off
    // (ADR-0023). A negative value never reaches here; the schema takes it.
    if limits.min_response_rate > MAX_RESPONSE_RATE {
        errors.push(ValidationError::new(
            "limits.min_response_rate",
            format!("must be at most {MAX_RESPONSE_RATE} bytes per second, or 0 to turn it off"),
        ));
    }

    if limits.max_connections != 0 {
        if let Err(message) = budget::check(limits.max_connections, fd_budget) {
            errors.push(ValidationError::new("limits.max_connections", message));
        }
    }

    Some(Limits {
        max_connections: limits.max_connections,
        max_in_flight: limits.max_in_flight,
        max_header_bytes: limits.max_header_bytes,
        max_header_count: limits.max_header_count,
        max_request_body: max_request_body?,
        min_response_rate: limits.min_response_rate,
    })
}

fn validate_timeouts(config: &AppConfig, errors: &mut Vec<ValidationError>) -> Option<Timeouts> {
    let timeouts = &config.timeouts;

    Some(Timeouts {
        client_header: parse_duration_field(
            "timeouts.client_header",
            &timeouts.client_header,
            errors,
        )?,
        upstream_connect: parse_duration_field(
            "timeouts.upstream_connect",
            &timeouts.upstream_connect,
            errors,
        )?,
        upstream_ttfb: parse_duration_field(
            "timeouts.upstream_ttfb",
            &timeouts.upstream_ttfb,
            errors,
        )?,
        read_idle: parse_duration_field("timeouts.read_idle", &timeouts.read_idle, errors)?,
        write_idle: parse_duration_field("timeouts.write_idle", &timeouts.write_idle, errors)?,
    })
}

/// Parses one duration, reporting the field and returning `None` on failure.
fn parse_duration_field(
    field: &str,
    value: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<Duration> {
    match units::parse_duration(value) {
        Ok(duration) if duration > MAX_TIMEOUT => {
            errors.push(ValidationError::new(field, "must be at most 24h"));
            None
        }
        Ok(duration) => Some(duration),
        Err(message) => {
            errors.push(ValidationError::new(field, message));
            None
        }
    }
}

fn validate_upstreams(
    config: &AppConfig,
    errors: &mut Vec<ValidationError>,
) -> (Vec<String>, Vec<ValidatedUpstream>) {
    if config.upstreams.is_empty() {
        errors.push(ValidationError::new(
            "upstreams",
            "at least one upstream is required",
        ));
    }

    let mut ids: Vec<String> = Vec::new();
    let mut parsed = Vec::with_capacity(config.upstreams.len());

    for (index, upstream) in config.upstreams.iter().enumerate() {
        if upstream.id.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].id"),
                "must not be empty",
            ));
        } else if ids.contains(&upstream.id) {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].id"),
                format!("duplicate upstream id \"{}\"", upstream.id),
            ));
        } else {
            ids.push(upstream.id.clone());
        }

        if upstream.targets.is_empty() {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].targets"),
                "at least one target is required",
            ));
        }

        if upstream.max_in_flight == Some(0) {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].max_in_flight"),
                "must be at least 1",
            ));
        }

        if upstream
            .max_in_flight
            .is_some_and(|limit| limit > MAX_IN_FLIGHT)
        {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].max_in_flight"),
                format!("must be at most {MAX_IN_FLIGHT}"),
            ));
        }

        // The wait is for a per-upstream permit. Without a per-upstream limit
        // there is no such permit, and the setting would be silently ignored.
        if upstream.queue_wait.is_some() && upstream.max_in_flight.is_none() {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].queue_wait"),
                "has no effect without max_in_flight on the same upstream",
            ));
        }

        let queue_wait = match &upstream.queue_wait {
            Some(value) => match units::parse_duration_allow_zero(value) {
                Ok(duration) if duration > MAX_TIMEOUT => {
                    errors.push(ValidationError::new(
                        format!("upstreams[{index}].queue_wait"),
                        "must be at most 24h",
                    ));
                    Duration::ZERO
                }
                Ok(duration) => duration,
                Err(message) => {
                    errors.push(ValidationError::new(
                        format!("upstreams[{index}].queue_wait"),
                        message,
                    ));
                    Duration::ZERO
                }
            },
            None => Duration::ZERO,
        };

        let mut targets: Vec<ValidatedTarget> = Vec::with_capacity(upstream.targets.len());

        for (position, target) in upstream.targets.iter().enumerate() {
            let ca = validate_ca_file(index, position, target, errors);

            let url = match parse_origin(&target.url) {
                Ok(url) => url,
                Err(message) => {
                    errors.push(ValidationError::new(
                        format!("upstreams[{index}].targets[{position}].url"),
                        message,
                    ));
                    continue;
                }
            };

            // The URL is the target's identity: the reload fingerprint
            // includes it (design section 10.1), and target health will key on
            // it. Two targets with the same identity would share that state
            // while behaving as two, so they are refused rather than merged.
            //
            // The comparison is between parsed URLs, so `http://host:80` and
            // `http://host` are recognised as the same origin.
            if targets.iter().any(|existing| existing.url == url) {
                errors.push(ValidationError::new(
                    format!("upstreams[{index}].targets[{position}].url"),
                    format!("duplicate target url \"{url}\""),
                ));
                continue;
            }

            targets.push(ValidatedTarget { url, ca });
        }

        // Deliberately unchecked: targets of one upstream may name different
        // `ca_file` values, and one may name a bundle while another names none.
        // Each target is dialled with a client built from its own roots (#395),
        // so a bundle is never trusted when dialling a sibling target, and
        // there is nothing for a cross-target rule to protect.

        if !targets.is_empty() {
            parsed.push(ValidatedUpstream {
                id: upstream.id.clone(),
                targets,
                preserve_host: upstream.preserve_host,
                max_in_flight: upstream.max_in_flight,
                queue_wait,
            });
        }
    }

    (ids, parsed)
}

fn validate_routes(
    config: &AppConfig,
    upstream_ids: &[String],
    errors: &mut Vec<ValidationError>,
) -> Vec<ValidatedRoute> {
    if config.routes.is_empty() {
        errors.push(ValidationError::new(
            "routes",
            "at least one route is required",
        ));
    }

    let mut ids: Vec<&str> = Vec::new();
    let mut matches: Vec<(PathType, &str)> = Vec::new();
    let mut parsed = Vec::with_capacity(config.routes.len());

    for (index, route) in config.routes.iter().enumerate() {
        let id = route.id.as_str();

        if id.trim().is_empty() {
            errors.push(ValidationError::new(
                format!("routes[{index}].id"),
                "must not be empty",
            ));
        } else if ids.contains(&id) {
            errors.push(ValidationError::new(
                format!("routes[{index}].id"),
                format!("duplicate route id \"{id}\""),
            ));
        } else {
            ids.push(id);
        }

        validate_path(
            index,
            route.matching.path_type,
            &route.matching.path,
            &mut matches,
            errors,
        );

        let methods = validate_methods(index, &route.methods, errors);

        if !upstream_ids.iter().any(|known| known == &route.upstream) {
            errors.push(ValidationError::new(
                format!("routes[{index}].upstream"),
                format!("references unknown upstream \"{}\"", route.upstream),
            ));
        }

        if let Some(rewrite) = &route.rewrite {
            if rewrite.strip_prefix && route.matching.path == "/" {
                errors.push(ValidationError::new(
                    format!("routes[{index}].rewrite.strip_prefix"),
                    "has no effect on the root path",
                ));
            }
        }

        parsed.push(ValidatedRoute {
            id: route.id.clone(),
            path: route.matching.path.clone(),
            path_type: route.matching.path_type,
            strip_prefix: route
                .rewrite
                .as_ref()
                .is_some_and(|rewrite| rewrite.strip_prefix),
            methods,
            upstream: route.upstream.clone(),
        });
    }

    parsed
}

fn validate_path<'a>(
    index: usize,
    path_type: PathType,
    path: &'a str,
    seen: &mut Vec<(PathType, &'a str)>,
    errors: &mut Vec<ValidationError>,
) {
    let field = || format!("routes[{index}].match.path");

    if !path.starts_with('/') {
        errors.push(ValidationError::new(field(), "must begin with '/'"));
        return;
    }

    if path.contains('?') || path.contains('#') {
        errors.push(ValidationError::new(
            field(),
            "must not contain a query or fragment",
        ));
    }

    if path != "/" && path.ends_with('/') {
        errors.push(ValidationError::new(
            field(),
            "must not end with '/'; only the root path may be exactly \"/\"",
        ));
    }

    if path.contains("//") {
        errors.push(ValidationError::new(
            field(),
            "must not contain an empty segment",
        ));
    }

    if path.contains('\\') {
        errors.push(ValidationError::new(
            field(),
            "must not contain a backslash",
        ));
    }

    // Paths are compared byte for byte, without percent-decoding, and a
    // request target is ASCII: a literal `é` here could never match.
    if !path.is_ascii() {
        errors.push(ValidationError::new(
            field(),
            "must be ASCII; percent-encode other characters, for example \"%C3%A9\"",
        ));
    }

    if path.chars().any(char::is_control) {
        errors.push(ValidationError::new(
            field(),
            "must not contain control characters",
        ));
    }

    let lowered = path.to_ascii_lowercase();
    if lowered.contains("%2f") || lowered.contains("%5c") || lowered.contains("%00") {
        errors.push(ValidationError::new(
            field(),
            "must not contain a percent-encoded separator or NUL",
        ));
    }

    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        errors.push(ValidationError::new(
            field(),
            "must not contain '.' or '..' segments",
        ));
    }

    if seen
        .iter()
        .any(|(seen_type, seen_path)| *seen_type == path_type && *seen_path == path)
    {
        errors.push(ValidationError::new(
            field(),
            format!("duplicate route path \"{path}\""),
        ));
    } else {
        seen.push((path_type, path));
    }
}

fn validate_methods(
    index: usize,
    tokens: &[String],
    errors: &mut Vec<ValidationError>,
) -> Vec<Method> {
    if tokens.is_empty() {
        errors.push(ValidationError::new(
            format!("routes[{index}].methods"),
            "at least one method is required",
        ));
        return Vec::new();
    }

    let mut methods = Vec::with_capacity(tokens.len());

    for token in tokens {
        // Methods are case-sensitive: `post` is a different method from `POST`,
        // one no client sends, so the route would answer every `POST` with 405.
        if token.bytes().any(|byte| byte.is_ascii_lowercase()) {
            errors.push(ValidationError::new(
                format!("routes[{index}].methods"),
                format!(
                    "method \"{token}\" must be upper-case; did you mean \"{}\"?",
                    token.to_ascii_uppercase()
                ),
            ));
            continue;
        }

        match Method::from_bytes(token.as_bytes()) {
            // The gateway answers these itself with 405; a route cannot opt in.
            Ok(method) if method == Method::CONNECT || method == Method::TRACE => {
                errors.push(ValidationError::new(
                    format!("routes[{index}].methods"),
                    format!("method \"{token}\" is not supported"),
                ));
            }
            Ok(method) => methods.push(method),
            Err(_) => errors.push(ValidationError::new(
                format!("routes[{index}].methods"),
                format!("invalid HTTP method \"{token}\""),
            )),
        }
    }

    methods
}

/// Loads a target's `ca_file`, which is only meaningful for an `https` URL.
fn validate_ca_file(
    index: usize,
    position: usize,
    target: &super::TargetConfig,
    errors: &mut Vec<ValidationError>,
) -> Option<crate::tls::TrustRoots> {
    let path = target.ca_file.as_ref()?;
    let field = format!("upstreams[{index}].targets[{position}].ca_file");

    // A CA bundle on a plaintext target would be silently unused, which reads
    // as protection that is not there.
    if !target.url.starts_with("https://") {
        errors.push(ValidationError::new(
            field,
            "is only valid when the target URL uses https",
        ));
        return None;
    }

    match crate::tls::load_roots(path) {
        Ok(roots) => Some(roots),
        Err(message) => {
            errors.push(ValidationError::new(field, message));
            None
        }
    }
}

/// Parses an upstream URL and enforces the origin-only rule.
fn parse_origin(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|error| format!("invalid URL: {error}"))?;

    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(format!(
            "scheme must be \"http\" or \"https\", found \"{}\"",
            url.scheme()
        ));
    }
    if url.host_str().is_none() {
        return Err("host is required".to_owned());
    }
    if url.port() == Some(0) {
        return Err("port 0 cannot be connected to".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain user information".to_owned());
    }
    if url.path() != "/" {
        return Err(format!(
            "must be origin only; found path \"{}\"",
            url.path()
        ));
    }
    if url.query().is_some() {
        return Err("must not contain a query".to_owned());
    }
    if url.fragment().is_some() {
        return Err("must not contain a fragment".to_owned());
    }

    Ok(url)
}

#[cfg(test)]
mod tests {
    use http::Method;

    use super::{ValidationError, validate_config, validate_with_budget};
    use crate::config::{AppConfig, RewriteConfig};

    const EXAMPLE: &str = r#"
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

[[upstreams]]
id = "catalog"
[[upstreams.targets]]
url = "http://127.0.0.1:3002"

[[routes]]
id = "users-api"
methods = ["GET", "POST"]
upstream = "users"
[routes.match]
path_type = "prefix"
path = "/api/users"

[[routes]]
id = "catalog-api"
methods = ["GET"]
upstream = "catalog"
[routes.match]
path_type = "prefix"
path = "/api/catalog"
"#;

    fn valid_config() -> AppConfig {
        toml::from_str(EXAMPLE).expect("example must deserialize")
    }

    fn errors_of(config: AppConfig) -> Vec<ValidationError> {
        validate_config(config).expect_err("configuration must be rejected")
    }

    fn has_field(errors: &[ValidationError], field: &str) -> bool {
        errors.iter().any(|error| error.field == field)
    }

    #[test]
    fn accepts_the_reference_example() {
        let validated = validate_config(valid_config()).expect("example must validate");

        assert_eq!(validated.address.to_string(), "127.0.0.1:8080");
        assert_eq!(validated.upstreams.len(), 2);
        assert_eq!(
            validated.upstreams[0].targets[0].url.as_str(),
            "http://127.0.0.1:3001/"
        );
        assert_eq!(validated.routes[0].methods, [Method::GET, Method::POST]);
        assert_eq!(
            validated.routes[0].path_type,
            crate::config::PathType::Prefix
        );
        assert_eq!(validated.routes[1].path, "/api/catalog");
    }

    #[test]
    fn version_one_points_at_the_migration_guide() {
        let mut config = valid_config();
        config.version = 1;

        let errors = errors_of(config);
        let message = errors
            .iter()
            .find(|error| error.field == "version")
            .map(|error| error.message.clone())
            .expect("version must be reported");

        assert!(
            message.contains("migration"),
            "a v0.0.1 file must point at the migration guide, got: {message}"
        );
    }

    #[test]
    fn rejects_an_unsupported_version() {
        let mut config = valid_config();
        config.version = 3;
        assert!(has_field(&errors_of(config), "version"));
    }

    #[test]
    fn rejects_no_listener() {
        let mut config = valid_config();
        config.listeners.clear();
        assert!(has_field(&errors_of(config), "listeners"));
    }

    #[test]
    fn rejects_more_than_one_listener() {
        let mut config = valid_config();
        let extra = crate::config::ListenerConfig {
            name: "second".to_owned(),
            address: "127.0.0.1:8081".to_owned(),
            trusted_proxies: Vec::new(),
            tls: None,
        };
        config.listeners.push(extra);
        assert!(has_field(&errors_of(config), "listeners"));
    }

    #[test]
    fn rejects_a_duplicate_listener_name() {
        let mut config = valid_config();
        let extra = crate::config::ListenerConfig {
            name: "public".to_owned(),
            address: "127.0.0.1:8081".to_owned(),
            trusted_proxies: Vec::new(),
            tls: None,
        };
        config.listeners.push(extra);
        assert!(has_field(&errors_of(config), "listeners[1].name"));
    }

    #[test]
    fn rejects_an_invalid_listener_address() {
        let mut config = valid_config();
        config.listeners[0].address = "localhost".to_owned();
        assert!(has_field(&errors_of(config), "listeners[0].address"));
    }

    #[test]
    fn rejects_an_invalid_admin_address() {
        let mut config = valid_config();
        config.admin.address = "not-an-address".to_owned();
        assert!(has_field(&errors_of(config), "admin.address"));
    }

    #[test]
    fn rejects_a_listener_admin_conflict() {
        let mut config = valid_config();
        config.admin.address = config.listeners[0].address.clone();
        assert!(has_field(&errors_of(config), "admin.address"));
    }

    #[test]
    fn a_wildcard_listener_conflicts_with_a_specific_admin_address() {
        let mut config = valid_config();
        config.listeners[0].address = "0.0.0.0:9901".to_owned();
        assert!(has_field(&errors_of(config), "admin.address"));
    }

    #[test]
    fn a_different_port_does_not_conflict() {
        let mut config = valid_config();
        config.admin.address = "127.0.0.1:9902".to_owned();
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn rejects_an_invalid_trusted_proxy() {
        let mut config = valid_config();
        config.listeners[0].trusted_proxies = vec!["10.0.0.1/8".to_owned()];
        assert!(has_field(
            &errors_of(config),
            "listeners[0].trusted_proxies[0]"
        ));
    }

    #[test]
    fn accepts_a_valid_trusted_proxy() {
        let mut config = valid_config();
        config.listeners[0].trusted_proxies = vec!["10.0.0.0/8".to_owned()];
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn rejects_a_zero_connection_limit() {
        let mut config = valid_config();
        config.limits.max_connections = 0;
        assert!(has_field(&errors_of(config), "limits.max_connections"));
    }

    #[test]
    fn rejects_a_header_cap_below_the_http_layer_minimum() {
        let mut config = valid_config();
        config.limits.max_header_bytes = super::MIN_HEADER_BYTES - 1;
        assert!(has_field(&errors_of(config), "limits.max_header_bytes"));
    }

    #[test]
    fn accepts_a_header_cap_at_the_http_layer_minimum() {
        let mut config = valid_config();
        config.limits.max_header_bytes = super::MIN_HEADER_BYTES;
        assert!(validate_config(config).is_ok());
    }

    /// Regression for #199: this value validated, then panicked in
    /// `Semaphore::new` at startup.
    #[test]
    fn rejects_an_in_flight_limit_above_the_ceiling() {
        let mut config = valid_config();
        config.limits.max_in_flight = 9_223_372_036_854_775_807;
        config.upstreams[0].max_in_flight = Some(super::MAX_IN_FLIGHT + 1);

        let errors = errors_of(config);
        assert!(has_field(&errors, "limits.max_in_flight"));
        assert!(has_field(&errors, "upstreams[0].max_in_flight"));
    }

    /// `0` is the default and means off (ADR-0023), so unlike every other
    /// field in `[limits]` it must not be refused for being zero.
    #[test]
    fn the_response_rate_floor_is_off_by_default_and_zero_is_accepted() {
        let config = valid_config();
        assert_eq!(
            config.limits.min_response_rate, 0,
            "a document that omits the field gets the floor off"
        );

        let validated = validate_config(config).expect("zero is off, not an error");
        assert_eq!(validated.limits.min_response_rate, 0);
    }

    #[test]
    fn accepts_a_response_rate_floor_up_to_the_ceiling() {
        let mut config = valid_config();
        config.limits.min_response_rate = super::MAX_RESPONSE_RATE;

        let validated = validate_config(config).expect("the ceiling itself is usable");
        assert_eq!(validated.limits.min_response_rate, super::MAX_RESPONSE_RATE);
    }

    /// A floor no client can meet cuts every client, so it is a typo rather
    /// than a policy.
    #[test]
    fn rejects_a_response_rate_floor_above_the_ceiling() {
        let mut config = valid_config();
        config.limits.min_response_rate = super::MAX_RESPONSE_RATE + 1;
        assert!(has_field(&errors_of(config), "limits.min_response_rate"));
    }

    /// The ceilings are values, not only relationships.
    ///
    /// Every other test of these two constants is written *in terms of* the
    /// constant -- `MAX_RESPONSE_RATE`, `MAX_RESPONSE_RATE + 1`,
    /// `MAX_HEADER_BYTES + 1` -- so each stays green for any value it could
    /// have: change the constant and the expectation changes with it. They
    /// pin the relationship (the ceiling is usable, one above it is not) and
    /// never the number.
    ///
    /// #436's sweep found four mutants surviving on exactly that.
    /// `1024 * 1024 * 1024` becomes **3072** when `*` is replaced with `+`
    /// and **0** when it is replaced with `/`, and the whole suite passed
    /// both times. `MAX_HEADER_BYTES` has the same shape.
    ///
    /// Both doc comments say the value *is* the policy -- a gibibyte a second
    /// is "not a protection setting" because no network client can sustain
    /// it, and the header cap is the largest request head the gateway will
    /// assemble -- so the value is what this test pins. Written as literals,
    /// because an expression would be mutated alongside the constant.
    #[test]
    fn the_ceilings_are_the_documented_values() {
        assert_eq!(
            super::MAX_RESPONSE_RATE,
            1_073_741_824,
            "a gibibyte a second, the rate no client over a network can sustain"
        );
        assert_eq!(
            super::MAX_HEADER_BYTES,
            16_777_216,
            "sixteen mebibytes, the largest request head that is assembled"
        );
        assert_eq!(super::MIN_HEADER_BYTES, 8192, "hyper's own floor");

        // The second claim in `MAX_RESPONSE_RATE`'s documentation: the
        // ceiling keeps the per-window requirement far inside a `u64`. Ten is
        // `throughput::WINDOW` in seconds.
        let per_window = super::MAX_RESPONSE_RATE
            .checked_mul(10)
            .expect("the per-window requirement fits in a u64");
        assert!(
            per_window < u64::MAX / 1_000_000,
            "far inside, not merely inside: {per_window}"
        );
    }

    #[test]
    fn rejects_header_limits_above_their_ceilings() {
        let mut config = valid_config();
        config.limits.max_header_bytes = super::MAX_HEADER_BYTES + 1;
        config.limits.max_header_count = super::MAX_HEADER_COUNT + 1;

        let errors = errors_of(config);
        assert!(has_field(&errors, "limits.max_header_bytes"));
        assert!(has_field(&errors, "limits.max_header_count"));
    }

    #[test]
    fn rejects_a_timeout_or_queue_wait_above_one_day() {
        let mut config = valid_config();
        config.timeouts.read_idle = "25h".to_owned();
        config.upstreams[0].queue_wait = Some("86401s".to_owned());

        let errors = errors_of(config);
        assert!(has_field(&errors, "timeouts.read_idle"));
        assert!(has_field(&errors, "upstreams[0].queue_wait"));
    }

    /// Every ceiling at once still builds the runtime state without panicking.
    #[test]
    fn a_configuration_at_every_ceiling_builds_the_capacity_budgets() {
        let mut config = valid_config();
        config.limits.max_in_flight = super::MAX_IN_FLIGHT;
        config.limits.max_header_bytes = super::MAX_HEADER_BYTES;
        config.limits.max_header_count = super::MAX_HEADER_COUNT;
        config.timeouts.write_idle = "24h".to_owned();
        config.upstreams[0].max_in_flight = Some(super::MAX_IN_FLIGHT);
        config.upstreams[0].queue_wait = Some("24h".to_owned());

        let validated = validate_config(config).expect("the ceilings themselves are valid");
        let capacity = crate::capacity::Capacity::new(&validated.limits, &validated.upstreams);

        assert_eq!(capacity.global_available(), super::MAX_IN_FLIGHT);
        assert_eq!(
            capacity.upstream_available("users"),
            Some(super::MAX_IN_FLIGHT)
        );
    }

    #[test]
    fn rejects_connect_and_trace_as_route_methods() {
        for method in ["CONNECT", "TRACE"] {
            let mut config = valid_config();
            config.routes[0].methods = vec!["GET".to_owned(), method.to_owned()];
            assert!(
                has_field(&errors_of(config), "routes[0].methods"),
                "{method} must be rejected"
            );
        }
    }

    #[test]
    fn rejects_a_method_that_is_not_upper_case() {
        for method in ["post", "Get", "connect"] {
            let mut config = valid_config();
            config.routes[0].methods = vec![method.to_owned()];
            let errors = errors_of(config);
            assert!(
                has_field(&errors, "routes[0].methods"),
                "{method} must be rejected"
            );
            assert!(
                errors
                    .iter()
                    .any(|error| error.message.contains(&method.to_ascii_uppercase())),
                "the message suggests the upper-case spelling: {errors:?}"
            );
        }
    }

    #[test]
    fn accepts_an_upper_case_extension_method() {
        let mut config = valid_config();
        config.routes[0].methods = vec!["M-SEARCH".to_owned(), "PROPFIND".to_owned()];
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn rejects_a_route_path_that_is_not_ascii() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/caf\u{e9}".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn accepts_a_percent_encoded_route_path() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/caf%C3%A9".to_owned();
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn rejects_a_queue_wait_without_an_upstream_limit() {
        let mut config = valid_config();
        config.upstreams[0].max_in_flight = None;
        config.upstreams[0].queue_wait = Some("100ms".to_owned());
        assert!(has_field(&errors_of(config), "upstreams[0].queue_wait"));
    }

    #[test]
    fn accepts_a_queue_wait_with_an_upstream_limit() {
        let mut config = valid_config();
        config.upstreams[0].max_in_flight = Some(4);
        config.upstreams[0].queue_wait = Some("100ms".to_owned());
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn rejects_port_zero_everywhere_a_port_is_configured() {
        let mut config = valid_config();
        config.listeners[0].address = "127.0.0.1:0".to_owned();
        assert!(has_field(&errors_of(config), "listeners[0].address"));

        let mut config = valid_config();
        config.admin.address = "127.0.0.1:0".to_owned();
        assert!(has_field(&errors_of(config), "admin.address"));

        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "http://127.0.0.1:0".to_owned();
        assert!(has_field(&errors_of(config), "upstreams[0].targets[0].url"));
    }

    #[test]
    fn rejects_an_unparseable_body_size() {
        let mut config = valid_config();
        config.limits.max_request_body = "10 megabytes".to_owned();
        assert!(has_field(&errors_of(config), "limits.max_request_body"));
    }

    #[test]
    fn rejects_an_unparseable_timeout() {
        let mut config = valid_config();
        config.timeouts.client_header = "soon".to_owned();
        assert!(has_field(&errors_of(config), "timeouts.client_header"));
    }

    #[test]
    fn rejects_a_zero_timeout() {
        let mut config = valid_config();
        config.timeouts.read_idle = "0s".to_owned();
        assert!(has_field(&errors_of(config), "timeouts.read_idle"));
    }

    #[test]
    fn rejects_a_connection_limit_above_the_budget() {
        let mut config = valid_config();
        config.limits.max_connections = 65;

        let errors = validate_with_budget(config, 64).expect_err("65 exceeds 64");
        assert!(has_field(&errors, "limits.max_connections"));
    }

    #[test]
    fn accepts_a_connection_limit_at_the_budget() {
        let mut config = valid_config();
        config.limits.max_connections = 64;
        assert!(validate_with_budget(config, 64).is_ok());
    }

    /// `count` targets with distinct origins, starting at `first_port`.
    fn targets(first_port: u16, count: usize) -> Vec<crate::config::TargetConfig> {
        (0..count)
            .map(|index| crate::config::TargetConfig {
                url: format!("http://127.0.0.1:{}", usize::from(first_port) + index),
                ca_file: None,
            })
            .collect()
    }

    /// The descriptor budget is per accepted connection, and a target costs no
    /// descriptor at all: measured in #412, recorded for #397 in
    /// `docs/engineering/TARGET_RESOURCE_COST.md`. Dividing the budget by a
    /// target count, or multiplying the requested connections by it, would
    /// refuse a configuration that fits.
    ///
    /// The whole error list is inspected rather than the result, so that the
    /// assertion is about this rule alone: whatever else a target list might
    /// trip, the budget must not add an error of its own.
    #[test]
    fn the_connection_budget_ignores_how_many_targets_an_upstream_has() {
        for count in [1_usize, 4, 16, 64] {
            let mut config = valid_config();
            config.limits.max_connections = 64;
            config.upstreams[0].targets = targets(3100, count);

            let errors = validate_with_budget(config, 64).err().unwrap_or_default();
            assert!(
                !has_field(&errors, "limits.max_connections"),
                "64 connections fit a budget of 64 with {count} targets, got: {errors:?}"
            );
        }
    }

    /// The same property across upstreams: the budget counts connections the
    /// listener accepts, not pools the process holds.
    #[test]
    fn the_connection_budget_ignores_how_many_upstreams_the_file_declares() {
        for count in [2_usize, 8, 32] {
            let mut config = valid_config();
            config.limits.max_connections = 64;
            for index in 0..count {
                config.upstreams.push(crate::config::UpstreamConfig {
                    id: format!("extra-{index}"),
                    preserve_host: false,
                    max_in_flight: None,
                    queue_wait: None,
                    targets: targets(3200 + u16::try_from(index).expect("small"), 1),
                });
            }

            validate_with_budget(config, 64)
                .unwrap_or_else(|errors| panic!("{count} upstreams fit, got: {errors:?}"));
        }
    }

    /// Keeps the two tests above from passing vacuously: the check still fires
    /// on a limit above the budget when many targets are configured.
    #[test]
    fn the_connection_budget_still_refuses_a_file_above_it_with_many_targets() {
        let mut config = valid_config();
        config.limits.max_connections = 65;
        config.upstreams[0].targets = targets(3100, 16);

        let errors = validate_with_budget(config, 64).expect_err("65 exceeds 64");
        assert!(has_field(&errors, "limits.max_connections"));
    }

    #[test]
    fn rejects_an_empty_upstream_list() {
        let mut config = valid_config();
        config.upstreams.clear();
        assert!(has_field(&errors_of(config), "upstreams"));
    }

    #[test]
    fn rejects_an_empty_route_list() {
        let mut config = valid_config();
        config.routes.clear();
        assert!(has_field(&errors_of(config), "routes"));
    }

    #[test]
    fn rejects_an_empty_upstream_id() {
        let mut config = valid_config();
        config.upstreams[0].id.clear();
        assert!(has_field(&errors_of(config), "upstreams[0].id"));
    }

    #[test]
    fn rejects_a_duplicate_upstream_id() {
        let mut config = valid_config();
        config.upstreams[1].id = "users".to_owned();
        assert!(has_field(&errors_of(config), "upstreams[1].id"));
    }

    #[test]
    fn accepts_more_than_one_target() {
        let mut config = valid_config();
        config.upstreams[0]
            .targets
            .push(crate::config::TargetConfig {
                url: "http://127.0.0.1:3003".to_owned(),
                ca_file: None,
            });

        let validated = validate_config(config).expect("two distinct targets are valid");

        let urls: Vec<&str> = validated.upstreams[0]
            .targets
            .iter()
            .map(|target| target.url.as_str())
            .collect();

        // Document order, both carried: a list that silently kept one would
        // satisfy a length-free assertion.
        assert_eq!(urls, ["http://127.0.0.1:3001/", "http://127.0.0.1:3003/"]);
    }

    #[test]
    fn rejects_an_upstream_with_no_targets() {
        let mut config = valid_config();
        config.upstreams[0].targets.clear();
        assert!(has_field(&errors_of(config), "upstreams[0].targets"));
    }

    #[test]
    fn rejects_a_duplicate_target_url() {
        let mut config = valid_config();
        let same = config.upstreams[0].targets[0].url.clone();
        config.upstreams[0]
            .targets
            .push(crate::config::TargetConfig {
                url: same,
                ca_file: None,
            });

        // The second occurrence is named, not the first: the first is fine.
        assert!(has_field(&errors_of(config), "upstreams[0].targets[1].url"));
    }

    /// Two spellings of one origin are one target.
    ///
    /// `http://host:80` and `http://host` differ as strings and are the same
    /// origin. The duplicate check compares parsed URLs so that an operator
    /// cannot create two targets that share the reload fingerprint and the
    /// health state they will later key on.
    #[test]
    fn rejects_a_duplicate_target_url_written_with_its_default_port() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "http://127.0.0.1".to_owned();
        config.upstreams[0]
            .targets
            .push(crate::config::TargetConfig {
                url: "http://127.0.0.1:80".to_owned(),
                ca_file: None,
            });

        assert!(has_field(&errors_of(config), "upstreams[0].targets[1].url"));
    }

    /// Targets of one upstream are no longer required to agree on `ca_file`:
    /// each is dialled with a client built from its own roots (#395). The two
    /// paths are still refused, because neither file exists, so this asserts
    /// on the messages rather than the fields.
    #[test]
    fn accepts_targets_of_one_upstream_declaring_different_ca_files() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "https://a.internal".to_owned();
        config.upstreams[0].targets[0].ca_file = Some("a.pem".into());
        config.upstreams[0]
            .targets
            .push(crate::config::TargetConfig {
                url: "https://b.internal".to_owned(),
                ca_file: None,
            });

        let errors = errors_of(config);
        assert!(
            !errors
                .iter()
                .any(|error| error.message.contains("same ca_file")),
            "targets need not agree on ca_file: {errors:?}"
        );
    }

    #[test]
    fn rejects_an_invalid_target_url() {
        // `https` used to be the rejected example; it is a valid scheme now.
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "ftp://users.internal".to_owned();
        assert!(has_field(&errors_of(config), "upstreams[0].targets[0].url"));
    }

    #[test]
    fn accepts_an_https_target_url() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "https://users.internal:8443".to_owned();

        let validated = validate_config(config).expect("https is a supported scheme");
        assert_eq!(validated.upstreams[0].targets[0].url.scheme(), "https");
        assert!(validated.upstreams[0].targets[0].ca.is_none());
    }

    #[test]
    fn rejects_a_ca_file_on_a_plaintext_target() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].ca_file = Some("ca.pem".into());

        assert!(has_field(
            &errors_of(config),
            "upstreams[0].targets[0].ca_file"
        ));
    }

    #[test]
    fn rejects_a_missing_ca_file() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "https://users.internal".to_owned();
        config.upstreams[0].targets[0].ca_file =
            Some(std::env::temp_dir().join("connduit-absent-ca.pem"));

        assert!(has_field(
            &errors_of(config),
            "upstreams[0].targets[0].ca_file"
        ));
    }

    #[test]
    fn rejects_an_empty_route_id() {
        let mut config = valid_config();
        config.routes[0].id.clear();
        assert!(has_field(&errors_of(config), "routes[0].id"));
    }

    #[test]
    fn rejects_a_duplicate_route_id() {
        let mut config = valid_config();
        config.routes[1].id = "users-api".to_owned();
        assert!(has_field(&errors_of(config), "routes[1].id"));
    }

    #[test]
    fn rejects_a_path_without_a_leading_slash() {
        let mut config = valid_config();
        config.routes[0].matching.path = "api/users".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_a_non_root_path_with_a_trailing_slash() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api/users/".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_a_path_with_a_query_or_fragment() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api/users?x=1".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));

        let mut config = valid_config();
        config.routes[0].matching.path = "/api/users#top".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_a_dot_segment_in_a_route_path() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api/../users".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_a_percent_encoded_separator() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api/users%2Fv2".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_an_empty_segment() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api//users".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_a_backslash_in_a_route_path() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/api\\users".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].match.path"));
    }

    #[test]
    fn rejects_strip_prefix_on_the_root_path() {
        let mut config = valid_config();
        config.routes[0].matching.path = "/".to_owned();
        config.routes[0].rewrite = Some(RewriteConfig { strip_prefix: true });
        assert!(has_field(
            &errors_of(config),
            "routes[0].rewrite.strip_prefix"
        ));
    }

    #[test]
    fn allows_exact_and_prefix_for_the_same_path() {
        let mut config = valid_config();
        config.routes[1].matching.path = config.routes[0].matching.path.clone();
        config.routes[1].matching.path_type = crate::config::PathType::Exact;
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn carries_the_strip_prefix_policy() {
        let mut config = valid_config();
        config.routes[0].rewrite = Some(RewriteConfig { strip_prefix: true });

        let validated = validate_config(config).expect("the configuration is valid");

        assert!(validated.routes[0].strip_prefix);
        assert!(!validated.routes[1].strip_prefix, "the default is false");
    }

    #[test]
    fn rejects_empty_methods() {
        let mut config = valid_config();
        config.routes[0].methods.clear();
        assert!(has_field(&errors_of(config), "routes[0].methods"));
    }

    #[test]
    fn rejects_an_invalid_method_token() {
        let mut config = valid_config();
        config.routes[0].methods = vec!["GE T".to_owned()];
        assert!(has_field(&errors_of(config), "routes[0].methods"));
    }

    #[test]
    fn rejects_a_duplicate_route_prefix() {
        let mut config = valid_config();
        config.routes[1].matching.path = config.routes[0].matching.path.clone();
        assert!(has_field(&errors_of(config), "routes[1].match.path"));
    }

    #[test]
    fn rejects_an_unknown_upstream_reference() {
        let mut config = valid_config();
        config.routes[0].upstream = "missing".to_owned();
        assert!(has_field(&errors_of(config), "routes[0].upstream"));
    }

    #[test]
    fn rejects_a_non_loopback_admin_address() {
        let mut config = valid_config();
        config.admin.address = "0.0.0.0:9901".to_owned();
        assert!(has_field(&errors_of(config), "admin.address"));
    }

    #[test]
    fn allows_a_non_loopback_admin_address_with_an_explicit_opt_in() {
        let mut config = valid_config();
        config.admin.address = "0.0.0.0:9901".to_owned();
        config.admin.allow_remote = true;
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn the_admin_address_defaults_to_loopback() {
        let text = EXAMPLE.replace("[admin]\naddress = \"127.0.0.1:9901\"\n", "");
        let config: AppConfig = toml::from_str(&text).expect("the document parses");

        assert_eq!(config.admin.address, "127.0.0.1:9901");
        assert!(!config.admin.allow_remote);
        assert!(validate_config(config).is_ok());
    }

    #[test]
    fn reports_every_problem_at_once() {
        let mut config = valid_config();
        config.listeners[0].address = "bad".to_owned();
        config.routes[0].methods.clear();

        let errors = errors_of(config);

        assert!(has_field(&errors, "listeners[0].address"));
        assert!(has_field(&errors, "routes[0].methods"));
        assert!(errors.len() >= 2, "expected all problems, got {errors:?}");
    }
}
