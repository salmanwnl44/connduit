//! Configuration model and loader for the v0.1.0 contract.
//!
//! The schema is `version = 2` (ADR-0005). Version 1 is the v0.0.1 schema and is
//! rejected with a pointer to the migration guide, because the two shapes are not
//! compatible and accepting both would make the contract untestable.
//!
//! This module defines only the *shape* of the document. Semantic validation is
//! [`validation`]'s job.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub mod budget;
pub mod locate;
pub mod units;
pub mod validation;

pub use validation::{
    Limits, MIN_HEADER_BYTES, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget,
    ValidatedUpstream, ValidationError, format_validation_errors, validate_config,
};
/// The only supported schema version.
pub const SUPPORTED_VERSION: u32 = 2;

/// Root of a Connduit configuration file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    /// Schema version. Must be `2`; `1` is the v0.0.1 schema.
    pub version: u32,
    /// Public listeners. Exactly one is supported in v0.1.0.
    pub listeners: Vec<ListenerConfig>,
    /// Process-wide limits.
    pub limits: LimitsConfig,
    /// Deadline configuration.
    pub timeouts: TimeoutsConfig,
    /// Admin listener. Defaults to loopback.
    #[serde(default)]
    pub admin: AdminConfig,
    /// Upstreams, each with exactly one target in v0.1.0.
    pub upstreams: Vec<UpstreamConfig>,
    /// Routes.
    pub routes: Vec<RouteConfig>,
}

/// One `[[listeners]]` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerConfig {
    /// Stable name for diagnostics.
    pub name: String,
    /// Address to bind, for example `0.0.0.0:8080`.
    pub address: String,
    /// Proxies whose forwarding metadata and request IDs are trusted.
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// TLS for this listener. Absent means plaintext.
    #[serde(default)]
    pub tls: Option<ListenerTlsConfig>,
}

/// The `[listeners.tls]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerTlsConfig {
    /// PEM file with the certificate chain, leaf first.
    pub certificate: PathBuf,
    /// PEM file with the private key for the leaf certificate.
    pub private_key: PathBuf,
}

/// The `[limits]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsConfig {
    /// Maximum concurrently accepted connections.
    pub max_connections: usize,
    /// Maximum in-flight requests across all upstreams.
    pub max_in_flight: usize,
    /// Maximum bytes in a request head.
    pub max_header_bytes: usize,
    /// Maximum number of request headers.
    pub max_header_count: usize,
    /// Maximum request body size, for example `10MiB`.
    pub max_request_body: String,
    /// Bytes per second a client must take while a response body is written.
    ///
    /// `0`, the default, turns the floor off (ADR-0023).
    #[serde(default)]
    pub min_response_rate: u64,
}

/// The `[timeouts]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeoutsConfig {
    /// Deadline for receiving a complete request head.
    pub client_header: String,
    /// Deadline for establishing an upstream connection.
    pub upstream_connect: String,
    /// Deadline for upstream response headers.
    pub upstream_ttfb: String,
    /// Maximum idle time waiting for bytes from either side.
    pub read_idle: String,
    /// Maximum idle time writing bytes to either side.
    pub write_idle: String,
}

/// The `[admin]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminConfig {
    /// Address for liveness, readiness, and statistics. Defaults to loopback.
    #[serde(default = "default_admin_address")]
    pub address: String,
    /// Allow a non-loopback admin address. Defaults to false.
    #[serde(default)]
    pub allow_remote: bool,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            address: default_admin_address(),
            allow_remote: false,
        }
    }
}

fn default_admin_address() -> String {
    "127.0.0.1:9901".to_owned()
}

/// One `[[upstreams]]` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamConfig {
    /// Stable identifier referenced by routes.
    pub id: String,
    /// Keep the inbound `Host` instead of rewriting it to the target authority.
    #[serde(default)]
    pub preserve_host: bool,
    /// Per-upstream in-flight limit.
    #[serde(default)]
    pub max_in_flight: Option<usize>,
    /// How long a request may wait for a per-upstream permit.
    #[serde(default)]
    pub queue_wait: Option<String>,
    /// Targets. Exactly one in v0.1.0.
    pub targets: Vec<TargetConfig>,
}

/// One `[[upstreams.targets]]` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetConfig {
    /// Origin-only `http://` or `https://` URL.
    pub url: String,
    /// PEM bundle of extra certificate authorities trusted for this target.
    /// Only valid with an `https` URL.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

/// One `[[routes]]` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteConfig {
    /// Stable identifier.
    pub id: String,
    /// Allowed methods.
    pub methods: Vec<String>,
    /// Upstream this route forwards to.
    pub upstream: String,
    /// How the path is matched.
    #[serde(rename = "match")]
    pub matching: MatchConfig,
    /// Optional rewrite behaviour.
    #[serde(default)]
    pub rewrite: Option<RewriteConfig>,
}

/// The `[routes.match]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchConfig {
    /// `prefix` or `exact`.
    pub path_type: PathType,
    /// Path to match.
    pub path: String,
}

/// How a route path is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathType {
    /// Matches itself and its descendants at a segment boundary.
    Prefix,
    /// Matches only the exact path, distinguishing a trailing slash.
    Exact,
}

/// The `[routes.rewrite]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RewriteConfig {
    /// Remove the matched prefix before forwarding.
    #[serde(default)]
    pub strip_prefix: bool,
}

/// A failure while loading a configuration file.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The requested file does not exist.
    #[error("configuration file `{path}` does not exist")]
    NotFound {
        /// Path that was requested.
        path: PathBuf,
    },
    /// The file exists but could not be read.
    #[error("cannot read configuration file `{path}`: {source}")]
    Read {
        /// Path that was requested.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// The contents are not valid TOML.
    #[error("configuration file `{path}` is not valid TOML: {message}")]
    Syntax {
        /// Path that was requested.
        path: PathBuf,
        /// Parser diagnostic, including line and column.
        message: String,
    },
    /// The document declares the superseded v0.0.1 schema.
    ///
    /// This is detected from the raw document, before shape validation, because
    /// a genuine v0.0.1 file has `[server]` and no `[[listeners]]`: without this
    /// check the operator would see a list of unknown fields instead of the
    /// migration path.
    #[error(
        "configuration file `{path}` uses schema version 1, which is the v0.0.1 \
         format and is no longer supported; see \
         docs/operations/migration-v0.0.1-to-v0.1.0.md"
    )]
    LegacyVersion {
        /// Path that was requested.
        path: PathBuf,
    },
    /// The document defines a field the schema does not allow.
    #[error("configuration file `{path}` has an unknown field: {message}")]
    UnknownField {
        /// Path that was requested.
        path: PathBuf,
        /// Deserializer diagnostic naming the field.
        message: String,
    },
    /// The document is valid TOML but does not match the schema.
    #[error("configuration file `{path}` does not match the schema: {message}")]
    Invalid {
        /// Path that was requested.
        path: PathBuf,
        /// Deserializer diagnostic naming the field.
        message: String,
    },
}

/// A configuration problem, whether it was found while loading or validating.
#[derive(Debug, thiserror::Error)]
pub enum ConfigFailure {
    /// The file could not be read or did not match the schema.
    #[error(transparent)]
    Load(#[from] ConfigError),
    /// The document was read but failed a semantic rule.
    #[error("configuration is invalid in `{}`:\n{}", path.display(), format_validation_errors(errors))]
    Invalid {
        /// File that was validated.
        path: PathBuf,
        /// Every problem found, in document order.
        errors: Vec<ValidationError>,
    },
}

/// Reads and deserializes a configuration file.
///
/// The diagnostic keeps the parser's line and column, which `Display` reports.
/// Spike S4 found that the earlier loader dropped them by storing only
/// `message()`.
///
/// # Errors
///
/// Returns [`ConfigError`] for a missing file, unreadable file, malformed TOML,
/// unknown field, or schema violation.
pub fn load_config(path: &Path) -> Result<AppConfig, ConfigError> {
    let text = read_config_text(path)?;
    parse_config(&text, path)
}

/// Reads, deserializes, and validates a configuration file.
///
/// Semantic errors are given a source line where the field's key is
/// unambiguous, so the diagnostic can name the file, the path, and the line.
///
/// # Errors
///
/// Returns [`ConfigFailure::Load`] for a read or schema problem and
/// [`ConfigFailure::Invalid`] for a semantic one.
pub fn load_and_validate(path: &Path) -> Result<ValidatedConfig, ConfigFailure> {
    let text = read_config_text(path).map_err(ConfigFailure::Load)?;
    parse_and_validate(&text, path)
}

/// Deserializes and validates configuration text.
///
/// The path is used only for diagnostics; nothing is read from disk. This is
/// the entry point the fuzz and property targets drive, so the same loader and
/// validator run under them as under `connduit validate`.
///
/// # Errors
///
/// Returns [`ConfigFailure::Load`] for a syntax or schema problem and
/// [`ConfigFailure::Invalid`] for a semantic one.
pub fn parse_and_validate(text: &str, path: &Path) -> Result<ValidatedConfig, ConfigFailure> {
    let config = parse_config(text, path).map_err(ConfigFailure::Load)?;

    validate_config(config).map_err(|mut errors| {
        validation::attach_locations(text, &mut errors);
        ConfigFailure::Invalid {
            path: path.to_path_buf(),
            errors,
        }
    })
}

fn read_config_text(path: &Path) -> Result<String, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            Err(ConfigError::NotFound {
                path: path.to_path_buf(),
            })
        }
        Err(source) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Deserializes configuration text that has already been read from `path`.
///
/// # Errors
///
/// Returns [`ConfigError`] for malformed TOML, a legacy version, an unknown
/// field, or a schema violation.
pub(crate) fn parse_config(text: &str, path: &Path) -> Result<AppConfig, ConfigError> {
    // Syntax first, then shape, so a malformed file and a schema violation stay
    // distinguishable.
    let document = toml::from_str::<toml::Value>(text).map_err(|error| ConfigError::Syntax {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;

    // Check the declared version before deserializing. A v0.0.1 document has a
    // different shape, so shape errors would bury the real message.
    if document.get("version").and_then(toml::Value::as_integer) == Some(1) {
        return Err(ConfigError::LegacyVersion {
            path: path.to_path_buf(),
        });
    }

    toml::from_str::<AppConfig>(text).map_err(|error| {
        let message = error.to_string();
        let path = path.to_path_buf();

        if message.contains("unknown field") {
            ConfigError::UnknownField { path, message }
        } else {
            ConfigError::Invalid { path, message }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, PathType};

    /// One document that fills every table, including the optional members, so a
    /// field that stops deserializing fails here rather than in a fixture.
    const FULL: &str = r#"
version = 2

[[listeners]]
name = "public"
address = "0.0.0.0:8080"
trusted_proxies = ["10.0.0.0/8"]

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"
min_response_rate = 1024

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
max_in_flight = 50
queue_wait = "250ms"
[[upstreams.targets]]
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
methods = ["GET"]
upstream = "users"
[routes.match]
path_type = "exact"
path = "/api/users"
[routes.rewrite]
strip_prefix = true
"#;

    #[test]
    fn every_table_deserializes() {
        let config: AppConfig = toml::from_str(FULL).expect("the full document must parse");

        assert_eq!(config.listeners[0].trusted_proxies, ["10.0.0.0/8"]);
        assert_eq!(config.limits.max_request_body, "10MiB");
        assert_eq!(config.limits.min_response_rate, 1024);
        assert_eq!(config.upstreams[0].max_in_flight, Some(50));
        assert!(!config.upstreams[0].preserve_host, "default is false");
        assert_eq!(config.upstreams[0].queue_wait.as_deref(), Some("250ms"));
        assert_eq!(config.upstreams[0].targets[0].url, "http://127.0.0.1:3001");
        assert_eq!(config.routes[0].matching.path_type, PathType::Exact);
        assert!(
            config.routes[0]
                .rewrite
                .as_ref()
                .is_some_and(|rewrite| rewrite.strip_prefix)
        );
    }

    /// The floor is bytes per second, so there is no such thing as a negative
    /// one: the schema refuses it before validation sees the document.
    #[test]
    fn a_negative_response_rate_is_refused_by_the_schema() {
        let text = FULL.replace("min_response_rate = 1024", "min_response_rate = -1");
        let error = toml::from_str::<AppConfig>(&text).expect_err("a negative must fail");
        let rendered = error.to_string();

        assert!(rendered.contains("min_response_rate"), "got: {rendered}");
    }

    #[test]
    fn the_floor_defaults_to_off_when_the_field_is_absent() {
        let text = FULL.replace("min_response_rate = 1024", "");
        let config: AppConfig = toml::from_str(&text).expect("the field is optional");

        assert_eq!(config.limits.min_response_rate, 0);
    }

    #[test]
    fn an_unknown_field_is_named_and_located() {
        let text = FULL.replace("max_in_flight = 800", "max_in_flight = 800\nbacklog = 128");
        let error = toml::from_str::<AppConfig>(&text).expect_err("an unknown field must fail");
        let rendered = error.to_string();

        assert!(rendered.contains("backlog"), "got: {rendered}");
        assert!(
            rendered.to_ascii_lowercase().contains("line"),
            "the diagnostic must locate the field, got: {rendered}"
        );
    }
}
