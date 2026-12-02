//! Fixture-driven tests for the configuration contract.
//!
//! Each fixture is a complete TOML document. Valid fixtures must load and
//! validate; each invalid fixture must be rejected with an error that names the
//! offending field path.
//!
//! Fixtures live in `tests/fixtures/` and are read from disk, so they exercise
//! the same loader path the binary uses.

use std::path::{Path, PathBuf};

use connduit::config::{ConfigFailure, load_and_validate, load_config, validate_config};

/// Valid fixtures that must load and validate.
const VALID: &[&str] = &[
    "valid-one-route.toml",
    "valid-two-routes.toml",
    "valid-admin-public.toml",
    "no-admin.toml",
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
    ("multi-target.toml", "upstreams[1].targets"),
    ("empty-route-id.toml", "routes[0].id"),
    ("duplicate-route-id.toml", "routes[1].id"),
    ("path-no-slash.toml", "routes[0].match.path"),
    ("path-trailing-slash.toml", "routes[0].match.path"),
    ("path-query.toml", "routes[0].match.path"),
    ("duplicate-prefix.toml", "routes[1].match.path"),
    ("empty-methods.toml", "routes[0].methods"),
    ("invalid-method.toml", "routes[1].methods"),
    ("unknown-upstream-ref.toml", "routes[0].upstream"),
    ("upstream-https.toml", "upstreams[0].targets[0].url"),
    ("upstream-credentials.toml", "upstreams[0].targets[0].url"),
    ("upstream-path.toml", "upstreams[0].targets[0].url"),
    ("upstream-query.toml", "upstreams[0].targets[0].url"),
    ("listener-admin-conflict.toml", "admin.address"),
    ("empty-listener-name.toml", "listeners[0].name"),
    ("bad-trusted-proxy.toml", "listeners[0].trusted_proxies[0]"),
    ("bad-timeout.toml", "timeouts.client_header"),
    ("bad-size.toml", "limits.max_request_body"),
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
