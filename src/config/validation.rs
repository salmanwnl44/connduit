//! Semantic validation for the v0.1.0 configuration contract.
//!
//! Validation maps the file's shape onto a typed, immutable snapshot. The output
//! type is deliberately the same one v0.0.1 produced (`address`, `upstreams`,
//! `routes`), so routing, proxy, and state do not change when the schema does.

use std::net::SocketAddr;

use http::Method;
use url::Url;

use super::{AppConfig, SUPPORTED_VERSION};

/// A configuration that passed every validation rule.
#[derive(Debug)]
pub struct ValidatedConfig {
    /// Listener address that parsed as a socket address.
    pub address: SocketAddr,
    /// Upstreams with parsed origin URLs, in file order.
    pub upstreams: Vec<ValidatedUpstream>,
    /// Routes with parsed methods, in file order.
    pub routes: Vec<ValidatedRoute>,
}

/// An upstream whose origin URL is parsed and origin-only.
#[derive(Debug)]
pub struct ValidatedUpstream {
    /// Identifier referenced by routes.
    pub id: String,
    /// Parsed origin URL. The path is always `/`.
    pub url: Url,
}

/// A route whose path, methods, and upstream reference are valid.
#[derive(Debug)]
pub struct ValidatedRoute {
    /// Stable identifier.
    pub id: String,
    /// Absolute route prefix, matched case-sensitively.
    pub path: String,
    /// Parsed methods.
    pub methods: Vec<Method>,
    /// Identifier of the upstream that serves this route.
    pub upstream: String,
}

/// A semantic problem with a configuration value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {message}")]
pub struct ValidationError {
    /// Dotted path to the offending field.
    pub field: String,
    /// What is wrong, and what is accepted where useful.
    pub message: String,
}

impl ValidationError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

/// Applies every structural rule and returns a parsed, immutable configuration.
///
/// # Errors
///
/// Returns every [`ValidationError`] found. The list is never empty on failure.
pub fn validate_config(config: AppConfig) -> Result<ValidatedConfig, Vec<ValidationError>> {
    let mut errors = Vec::new();

    if config.version != SUPPORTED_VERSION {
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

    let address = validate_listeners(&config, &mut errors);
    validate_admin(&config, &mut errors);
    validate_limits(&config, &mut errors);

    let (upstream_ids, upstreams) = validate_upstreams(&config, &mut errors);
    let routes = validate_routes(&config, &upstream_ids, &mut errors);

    if !errors.is_empty() {
        return Err(errors);
    }

    let Some(address) = address else {
        return Err(vec![ValidationError::new(
            "listeners[0].address",
            "invalid socket address",
        )]);
    };

    Ok(ValidatedConfig {
        address,
        upstreams,
        routes,
    })
}

fn validate_listeners(config: &AppConfig, errors: &mut Vec<ValidationError>) -> Option<SocketAddr> {
    match config.listeners.len() {
        0 => {
            errors.push(ValidationError::new(
                "listeners",
                "at least one listener is required",
            ));
            return None;
        }
        1 => {}
        _ => errors.push(ValidationError::new(
            "listeners",
            "only one listener is supported in v0.1.0",
        )),
    }

    let listener = config.listeners.first()?;

    if listener.name.is_empty() {
        errors.push(ValidationError::new(
            "listeners[0].name",
            "must not be empty",
        ));
    }

    match listener.address.parse::<SocketAddr>() {
        Ok(address) => Some(address),
        Err(_) => {
            errors.push(ValidationError::new(
                "listeners[0].address",
                format!(
                    "invalid socket address \"{}\"; expected host:port",
                    listener.address
                ),
            ));
            None
        }
    }
}

fn validate_admin(config: &AppConfig, errors: &mut Vec<ValidationError>) {
    if config.admin.address.parse::<SocketAddr>().is_err() {
        errors.push(ValidationError::new(
            "admin.address",
            format!(
                "invalid socket address \"{}\"; expected host:port",
                config.admin.address
            ),
        ));
    }
}

fn validate_limits(config: &AppConfig, errors: &mut Vec<ValidationError>) {
    if config.limits.max_connections == 0 {
        errors.push(ValidationError::new(
            "limits.max_connections",
            "must be at least 1",
        ));
    }
    if config.limits.max_in_flight == 0 {
        errors.push(ValidationError::new(
            "limits.max_in_flight",
            "must be at least 1",
        ));
    }
    if config.limits.max_header_bytes == 0 {
        errors.push(ValidationError::new(
            "limits.max_header_bytes",
            "must be at least 1",
        ));
    }
    if config.limits.max_header_count == 0 {
        errors.push(ValidationError::new(
            "limits.max_header_count",
            "must be at least 1",
        ));
    }
    if config.limits.max_request_body.trim().is_empty() {
        errors.push(ValidationError::new(
            "limits.max_request_body",
            "must not be empty",
        ));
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
        if upstream.id.is_empty() {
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

        if upstream.targets.len() != 1 {
            errors.push(ValidationError::new(
                format!("upstreams[{index}].targets"),
                "exactly one target is supported in v0.1.0",
            ));
        }

        if let Some(target) = upstream.targets.first() {
            match parse_origin(&target.url) {
                Ok(url) => parsed.push(ValidatedUpstream {
                    id: upstream.id.clone(),
                    url,
                }),
                Err(message) => errors.push(ValidationError::new(
                    format!("upstreams[{index}].targets[0].url"),
                    message,
                )),
            }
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

    let mut ids: Vec<String> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let mut parsed = Vec::with_capacity(config.routes.len());

    for (index, route) in config.routes.iter().enumerate() {
        if route.id.is_empty() {
            errors.push(ValidationError::new(
                format!("routes[{index}].id"),
                "must not be empty",
            ));
        } else if ids.contains(&route.id) {
            errors.push(ValidationError::new(
                format!("routes[{index}].id"),
                format!("duplicate route id \"{}\"", route.id),
            ));
        } else {
            ids.push(route.id.clone());
        }

        let path = &route.matching.path;
        validate_path(index, path, &mut paths, errors);

        let methods = validate_methods(index, &route.methods, errors);

        if !upstream_ids.contains(&route.upstream) {
            errors.push(ValidationError::new(
                format!("routes[{index}].upstream"),
                format!("references unknown upstream \"{}\"", route.upstream),
            ));
        }

        parsed.push(ValidatedRoute {
            id: route.id.clone(),
            path: path.clone(),
            methods,
            upstream: route.upstream.clone(),
        });
    }

    parsed
}

fn validate_path(
    index: usize,
    path: &str,
    seen: &mut Vec<String>,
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

    if seen.iter().any(|existing| existing == path) {
        errors.push(ValidationError::new(
            field(),
            format!("duplicate route prefix \"{path}\""),
        ));
    } else {
        seen.push(path.to_owned());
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
        match Method::from_bytes(token.as_bytes()) {
            Ok(method) => methods.push(method),
            Err(_) => errors.push(ValidationError::new(
                format!("routes[{index}].methods"),
                format!("invalid HTTP method \"{token}\""),
            )),
        }
    }
    methods
}

/// Parses an upstream URL and enforces the origin-only rule.
fn parse_origin(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|error| format!("invalid URL: {error}"))?;

    if url.scheme() != "http" {
        return Err(format!(
            "scheme must be \"http\", found \"{}\"",
            url.scheme()
        ));
    }
    if url.host_str().is_none() {
        return Err("host is required".to_owned());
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

    use super::{ValidationError, validate_config};
    use crate::config::AppConfig;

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
            validated.upstreams[0].url.as_str(),
            "http://127.0.0.1:3001/"
        );
        assert_eq!(validated.routes[0].methods, [Method::GET, Method::POST]);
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
        };
        config.listeners.push(extra);
        assert!(has_field(&errors_of(config), "listeners"));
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
    fn rejects_a_zero_connection_limit() {
        let mut config = valid_config();
        config.limits.max_connections = 0;
        assert!(has_field(&errors_of(config), "limits.max_connections"));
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
    fn rejects_multiple_targets() {
        let mut config = valid_config();
        let extra = crate::config::TargetConfig {
            url: "http://127.0.0.1:3003".to_owned(),
        };
        config.upstreams[0].targets.push(extra);
        assert!(has_field(&errors_of(config), "upstreams[0].targets"));
    }

    #[test]
    fn rejects_an_invalid_target_url() {
        let mut config = valid_config();
        config.upstreams[0].targets[0].url = "https://users.internal".to_owned();
        assert!(has_field(&errors_of(config), "upstreams[0].targets[0].url"));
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
    fn reports_every_problem_at_once() {
        let mut config = valid_config();
        config.version = 2;
        config.listeners[0].address = "bad".to_owned();
        config.routes[0].methods.clear();

        let errors = errors_of(config);

        assert!(has_field(&errors, "listeners[0].address"));
        assert!(has_field(&errors, "routes[0].methods"));
        assert!(errors.len() >= 2, "expected all problems, got {errors:?}");
    }
}
