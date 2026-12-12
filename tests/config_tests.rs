//! Fixture-driven tests for the configuration contract.
//!
//! Each fixture is a complete TOML document. Valid fixtures must load and
//! validate; each invalid fixture must be rejected with an error that names the
//! offending field path.
//!
//! Fixtures live in `tests/fixtures/` and are read from disk, so they exercise
//! the same loader path the binary uses.

use std::path::{Path, PathBuf};

use connduit::config::{
    ConfigFailure, load_and_validate, load_config, parse_and_validate, validate_config,
};

/// Valid fixtures that must load and validate.
const VALID: &[&str] = &[
    "valid-one-route.toml",
    "valid-two-routes.toml",
    "valid-admin-public.toml",
    "no-admin.toml",
    // Two distinct targets under one upstream. This was an invalid fixture
    // until more than one target was accepted.
    "multi-target.toml",
];

/// Invalid fixtures paired with the field path the error must name.
const INVALID: &[(&str, &str)] = &[
    ("invalid-version.toml", "version"),
    ("no-listeners.toml", "listeners"),
    ("two-listeners.toml", "listeners"),
    ("invalid-address.toml", "listeners[0].address"),
    ("invalid-admin-address.toml", "admin.address"),
    ("admin-public.toml", "admin.address"),
    ("zero-connections.toml", "limits.max_connections"),
    ("no-upstreams.toml", "upstreams"),
    ("no-routes.toml", "routes"),
    ("empty-upstream-id.toml", "upstreams[0].id"),
    ("duplicate-upstream-id.toml", "upstreams[1].id"),
    ("duplicate-target-url.toml", "upstreams[1].targets[1].url"),
    ("empty-route-id.toml", "routes[0].id"),
    ("duplicate-route-id.toml", "routes[1].id"),
    ("path-no-slash.toml", "routes[0].match.path"),
    ("path-trailing-slash.toml", "routes[0].match.path"),
    ("path-query.toml", "routes[0].match.path"),
    ("duplicate-prefix.toml", "routes[1].match.path"),
    ("empty-methods.toml", "routes[0].methods"),
    ("invalid-method.toml", "routes[1].methods"),
    ("unknown-upstream-ref.toml", "routes[0].upstream"),
    ("upstream-scheme.toml", "upstreams[0].targets[0].url"),
    ("upstream-credentials.toml", "upstreams[0].targets[0].url"),
    ("upstream-path.toml", "upstreams[0].targets[0].url"),
    ("upstream-query.toml", "upstreams[0].targets[0].url"),
    ("listener-admin-conflict.toml", "admin.address"),
    ("empty-listener-name.toml", "listeners[0].name"),
    ("bad-trusted-proxy.toml", "listeners[0].trusted_proxies[0]"),
    ("bad-timeout.toml", "timeouts.client_header"),
    ("bad-size.toml", "limits.max_request_body"),
    ("response-rate-ceiling.toml", "limits.min_response_rate"),
    ("fd-budget.toml", "limits.max_connections"),
    ("rewrite-root.toml", "routes[0].rewrite.strip_prefix"),
    ("path-dot-segment.toml", "routes[0].match.path"),
    ("path-encoded-separator.toml", "routes[0].match.path"),
    ("path-empty-segment.toml", "routes[0].match.path"),
    ("path-backslash.toml", "routes[0].match.path"),
];

/// Fixtures that must be refused by the loader, before validation runs, paired
/// with a substring the diagnostic must contain.
const UNLOADABLE: &[(&str, &str)] = &[
    ("legacy-version.toml", "migration"),
    ("unknown-field.toml", "backlog"),
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

#[test]
fn valid_fixtures_load_and_validate() {
    let mut problems = Vec::new();

    for name in VALID {
        let path = fixtures().join(name);

        let config = match load_config(&path) {
            Ok(config) => config,
            Err(error) => {
                problems.push(format!("{name}: load failed: {error}"));
                continue;
            }
        };

        if let Err(errors) = validate_config(config) {
            problems.push(format!(
                "{name}: validation failed: {:?}",
                errors.iter().map(|e| e.field.as_str()).collect::<Vec<_>>()
            ));
        }
    }

    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn invalid_fixtures_name_their_field() {
    let mut problems = Vec::new();

    for (name, expected) in INVALID {
        let path = fixtures().join(name);

        let config = match load_config(&path) {
            Ok(config) => config,
            Err(error) => {
                problems.push(format!("{name}: load failed before validation: {error}"));
                continue;
            }
        };

        match validate_config(config) {
            Ok(_) => problems.push(format!("{name}: expected rejection, but it validated")),
            Err(errors) => {
                if !errors.iter().any(|error| error.field == *expected) {
                    problems.push(format!(
                        "{name}: expected field `{expected}`, got {:?}",
                        errors.iter().map(|e| e.field.as_str()).collect::<Vec<_>>()
                    ));
                }
            }
        }
    }

    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn unloadable_fixtures_are_refused_with_a_reason() {
    let mut problems = Vec::new();

    for (name, expected) in UNLOADABLE {
        let path = fixtures().join(name);

        match load_config(&path) {
            Ok(_) => problems.push(format!("{name}: expected the loader to refuse it")),
            Err(error) => {
                let message = error.to_string();
                if !message.contains(expected) {
                    problems.push(format!("{name}: expected `{expected}` in: {message}"));
                }
                // The diagnostic must identify the file an operator has to edit.
                if !message.contains(name) {
                    problems.push(format!("{name}: the file name is missing from: {message}"));
                }
            }
        }
    }

    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn a_semantic_error_names_the_file_the_path_and_a_line() {
    let path = fixtures().join("bad-timeout.toml");

    let failure = load_and_validate(&path).expect_err("the fixture must be rejected");

    let errors = match &failure {
        ConfigFailure::Invalid { errors, .. } => errors,
        other => panic!("expected a semantic failure, got: {other}"),
    };

    let error = errors
        .iter()
        .find(|error| error.field == "timeouts.client_header")
        .expect("client_header must be reported");

    assert!(
        error.line.is_some(),
        "`client_header` appears once, so its line is known: {error}"
    );

    let rendered = failure.to_string();
    assert!(
        rendered.contains("bad-timeout.toml"),
        "the diagnostic must name the file: {rendered}"
    );
    assert!(
        rendered.contains("timeouts.client_header"),
        "the diagnostic must name the path: {rendered}"
    );
    assert!(
        rendered.contains("(line "),
        "the diagnostic must name the line: {rendered}"
    );
}

#[test]
fn every_fixture_is_listed() {
    let mut problems = Vec::new();

    let mut on_disk: Vec<String> = std::fs::read_dir(fixtures())
        .expect("fixtures directory must exist")
        .map(|entry| {
            entry
                .expect("readable entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".toml"))
        .collect();
    on_disk.sort();

    let mut listed: Vec<String> = VALID
        .iter()
        .map(|name| (*name).to_owned())
        .chain(INVALID.iter().map(|(name, _)| (*name).to_owned()))
        .chain(UNLOADABLE.iter().map(|(name, _)| (*name).to_owned()))
        .collect();
    listed.sort();

    for name in &on_disk {
        if !listed.contains(name) {
            problems.push(format!("{name} exists on disk but is not listed"));
        }
    }
    for name in &listed {
        if !on_disk.contains(name) {
            problems.push(format!("{name} is listed but missing on disk"));
        }
    }

    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_shipped_example_configuration_is_valid() {
    // The example must never drift from the contract: operators copy it first.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("config")
        .join("connduit.example.toml");

    let config = load_config(&path).expect("the example must load");
    let validated = validate_config(config).expect("the example must validate");

    assert_eq!(validated.address.to_string(), "127.0.0.1:8080");
    assert_eq!(validated.upstreams.len(), 2);
    assert_eq!(validated.routes.len(), 2);
}

/// The reference example with Windows line endings.
fn example_with_crlf() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config/connduit.example.toml");
    let text = std::fs::read_to_string(path).expect("read the example configuration");

    // Normalise first, so the result is CRLF however the checkout stored it.
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A configuration saved by a Windows editor has CRLF line endings. It must
/// load exactly like the same file with LF.
#[test]
fn a_crlf_configuration_validates() {
    let text = example_with_crlf();
    assert!(text.contains("\r\n"), "the test input really is CRLF");

    let validated = connduit::config::parse_and_validate(&text, Path::new("crlf.toml"))
        .expect("a CRLF file is valid");

    assert_eq!(validated.routes.len(), 2);
}

/// Diagnostics for a CRLF file report the same line as for an LF file.
#[test]
fn a_crlf_configuration_reports_the_right_line() {
    let crlf = example_with_crlf().replace(r#"client_header = "10s""#, r#"client_header = "soon""#);
    let lf = crlf.replace("\r\n", "\n");

    let line_of = |text: &str| {
        let failure = connduit::config::parse_and_validate(text, Path::new("bad.toml"))
            .expect_err("the timeout is invalid");
        match failure {
            ConfigFailure::Invalid { errors, .. } => errors
                .iter()
                .find(|error| error.field == "timeouts.client_header")
                .expect("client_header is reported")
                .line
                .expect("the key appears once, so its line is known"),
            other => panic!("expected a semantic failure, got: {other}"),
        }
    };

    assert_eq!(line_of(&crlf), line_of(&lf));
}

/// A Windows path is printed as it was given, drive and backslashes included.
#[test]
fn a_diagnostic_prints_a_windows_path_unchanged() {
    let path = Path::new(r"C:\ProgramData\connduit\connduit.toml");
    let failure = connduit::config::parse_and_validate("version = 1", path)
        .expect_err("version 1 is rejected");

    assert!(
        failure
            .to_string()
            .contains(r"C:\ProgramData\connduit\connduit.toml"),
        "got: {failure}"
    );
}

/// A CIDR with host bits set is a configuration error, and the message has to
/// name the block the operator meant. `trusted_proxies` is built from these
/// (`src/config/validation.rs:27`), and that list decides whether inbound
/// forwarding headers and request IDs are honoured, so a block that parses to
/// the wrong network is a security question, not a formatting one.
///
/// Mutation testing found ten survivors across `has_host_bits` and
/// `network_address`. The existing in-module test asserted only `is_err()` for
/// `10.0.0.1/8`, and that one input is still rejected under a broken mask, so
/// nothing pinned either function.
#[test]
fn a_cidr_with_host_bits_is_rejected_and_the_message_names_the_network() {
    for (value, suggested) in [
        ("10.0.0.1/8", "10.0.0.0/8"),
        // Host bits outside the lowest byte: `10.1.0.0/8` is accepted when the
        // host mask is built with `+ 1` instead of `- 1`, while `10.0.0.1/8`
        // is rejected either way.
        ("10.1.0.0/8", "10.0.0.0/8"),
        ("192.168.1.5/24", "192.168.1.0/24"),
        ("2001:db8::1/32", "2001:db8::/32"),
        // Prefix 0 takes the wide branch in both functions, where the whole
        // address is host bits.
        ("2001:db8::1/0", "::/0"),
        ("10.0.0.1/0", "0.0.0.0/0"),
    ] {
        let error = connduit::config::units::parse_cidr(value)
            .expect_err(&format!("\"{value}\" sets host bits and must be refused"));

        // The whole message, not a substring of it: `contains(suggested)` would
        // also accept a message naming a longer address that happens to contain
        // the expected one, since "110.0.0.0/8" contains "10.0.0.0/8".
        assert_eq!(
            error,
            format!("host bits must be zero; use {suggested}"),
            "\"{value}\" must be refused for its host bits, naming {suggested}"
        );
    }
}

/// The counterpart: a block whose host bits are already zero is accepted, at
/// both ends of the prefix range and in both families. `172.16.0.0/12` is here
/// deliberately — a prefix that is not a byte boundary, where the host bits
/// span part of a byte, is the case a mask built the wrong way would refuse.
#[test]
fn a_cidr_whose_host_bits_are_zero_is_accepted() {
    for value in [
        "0.0.0.0/0",
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.1.0/24",
        "192.168.1.5/32",
        "::/0",
        "2001:db8::/32",
        "2001:db8::1/128",
    ] {
        assert!(
            connduit::config::units::parse_cidr(value).is_ok(),
            "\"{value}\" has no host bits and must be accepted"
        );
    }
}

/// A complete v2 document with three insertion points, so a test can
/// introduce exactly one error and attribute any rejection to it. Every
/// section is spelled out because the v2 schema requires them and has no
/// per-field defaults: a partial document is a parse error, which would make a
/// test pass for the wrong reason.
fn config_text(header_bytes: &str, upstream: &str, url: &str) -> String {
    format!(
        r#"version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8080"

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = {header_bytes}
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
{upstream}
[[upstreams.targets]]
url = "{url}"

[[routes]]
id = "users-api"
methods = ["GET"]
upstream = "users"
[routes.match]
path_type = "prefix"
path = "/api/users"
"#
    )
}

/// The fields a document is rejected for, or an empty list when it validates.
fn rejected_fields(text: &str) -> Vec<String> {
    match parse_and_validate(text, Path::new("inline.toml")) {
        Ok(_) => Vec::new(),
        Err(ConfigFailure::Invalid { errors, .. }) => {
            errors.into_iter().map(|error| error.field).collect()
        }
        Err(ConfigFailure::Load(error)) => {
            panic!("the document must parse; only validation is under test: {error}")
        }
    }
}

/// A target URL carrying user information is refused, whichever half is
/// present.
///
/// Mutation testing replaced the `||` at `src/config/validation.rs:925` with
/// `&&` and the whole suite passed. Under that mutant the check fires only
/// when a username *and* a password are both present, so
/// `http://user@host/` validates and the gateway would carry credentials in
/// the target it dials. The username-only case is the one that pins it; the
/// other two are here so the test documents the whole rule.
#[test]
fn an_upstream_target_url_with_user_information_is_refused() {
    for url in [
        // Username with no password: accepted under `&&`, which is the gap.
        "http://user@127.0.0.1:3001",
        "http://user:pass@127.0.0.1:3001",
        "http://:pass@127.0.0.1:3001",
    ] {
        let fields = rejected_fields(&config_text("16384", "", url));

        assert!(
            fields
                .iter()
                .any(|field| field == "upstreams[0].targets[0].url"),
            "\"{url}\" carries user information and must be refused; got {fields:?}"
        );
    }
}

/// A `queue_wait` above the 24-hour ceiling is refused.
///
/// Mutation testing replaced the match guard at
/// `src/config/validation.rs:627` with `false` and the suite passed, so
/// nothing exercised the ceiling on this field. The equivalent guard at
/// `:551` is covered; this one was not. `max_in_flight` is set because
/// `queue_wait` without it is a different error, and the point is to attribute
/// the rejection to the ceiling.
#[test]
fn an_upstream_queue_wait_above_the_ceiling_is_refused() {
    let upstream = "max_in_flight = 10\nqueue_wait = \"25h\"";
    let fields = rejected_fields(&config_text("16384", upstream, "http://127.0.0.1:3001"));

    assert!(
        fields
            .iter()
            .any(|field| field == "upstreams[0].queue_wait"),
        "a queue_wait of 25h exceeds the 24h ceiling and must be refused; got {fields:?}"
    );

    // The counterpart, so the test cannot pass by refusing every duration.
    let allowed = "max_in_flight = 10\nqueue_wait = \"24h\"";
    let fields = rejected_fields(&config_text("16384", allowed, "http://127.0.0.1:3001"));

    assert!(
        fields.is_empty(),
        "a queue_wait of exactly 24h is at the ceiling and must be accepted; got {fields:?}"
    );
}

/// The header-byte ceiling is pinned to its literal value, not to the constant
/// that defines it.
///
/// Mutation testing replaced `16 * 1024 * 1024` at
/// `src/config/validation.rs:83` with `16 + 1024 * 1024` and with
/// `16 * 1024 + 1024`; both survived the whole suite. The in-module tests at
/// `:1179` and `:1203` compare against `super::MAX_HEADER_BYTES` itself, so
/// both sides of the comparison move together and the constant's value is
/// unasserted. A typo lowering the documented 16 MiB cap to 17 KiB would pass
/// every test in the repository.
///
/// The literals below are deliberate. Writing `MAX_HEADER_BYTES` here would
/// reproduce the gap this test exists to close.
#[test]
fn the_header_byte_ceiling_is_sixteen_mebibytes_exactly() {
    let at_ceiling = config_text("16777216", "", "http://127.0.0.1:3001");
    let fields = rejected_fields(&at_ceiling);

    assert!(
        fields.is_empty(),
        "16777216 is 16 MiB, the documented ceiling, and must be accepted; got {fields:?}"
    );

    let over = config_text("16777217", "", "http://127.0.0.1:3001");
    let fields = rejected_fields(&over);

    assert!(
        fields
            .iter()
            .any(|field| field == "limits.max_header_bytes"),
        "one byte above 16 MiB must be refused; got {fields:?}"
    );
}
