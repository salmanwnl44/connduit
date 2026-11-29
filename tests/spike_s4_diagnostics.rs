//! Spike S4: what diagnostic information the TOML parser actually provides.
//!
//! `CONFIGURATION.md` requires a diagnostic to identify the file, the table or
//! field path, and the source location where available. These tests measure what
//! the parser gives us, so the decision to keep TOML rests on evidence rather
//! than preference.

use serde::Deserialize;

/// A minimal stand-in for the v0.1 configuration shape.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: u32,
    server: Server,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    address: String,
}

#[test]
fn a_syntax_error_reports_a_line_and_a_column() {
    let text = "version = 1\n[server\naddress = \"127.0.0.1:8080\"\n";

    let error = toml::from_str::<RawConfig>(text).expect_err("a broken table header must fail");
    let rendered = error.to_string();

    assert!(
        rendered.to_ascii_lowercase().contains("line"),
        "the diagnostic must name a line, got: {rendered}"
    );
    assert!(
        error.span().is_some(),
        "the parser must expose a byte span for tooling, got none"
    );
    assert!(
        rendered.contains("address") || rendered.contains("server"),
        "the diagnostic should point at the offending construct, got: {rendered}"
    );
}

#[test]
fn an_unknown_field_is_named_and_located() {
    let text = "version = 1\n\n[server]\naddress = \"127.0.0.1:8080\"\nbacklog = 128\n";

    let error = toml::from_str::<RawConfig>(text).expect_err("an unknown field must fail");
    let rendered = error.to_string();

    assert!(
        rendered.contains("backlog"),
        "the diagnostic must name the field, got: {rendered}"
    );
    assert!(
        rendered.to_ascii_lowercase().contains("line"),
        "the diagnostic must locate the field, got: {rendered}"
    );
}

#[test]
fn a_type_mismatch_is_located() {
    let text = "version = \"one\"\n\n[server]\naddress = \"127.0.0.1:8080\"\n";

    let error = toml::from_str::<RawConfig>(text).expect_err("a wrong type must fail");
    let rendered = error.to_string();

    assert!(
        rendered.to_ascii_lowercase().contains("line"),
        "the diagnostic must locate the wrong type, got: {rendered}"
    );
    assert!(
        rendered.contains("version"),
        "the diagnostic should name the field, got: {rendered}"
    );
}

#[test]
fn the_parser_does_not_know_the_file_name() {
    // The parser sees only text. The loader is responsible for adding the path,
    // which is why v0.1 keeps file context in the error type rather than relying
    // on the parser.
    let text = "version = 1\n[server\n";
    let error = toml::from_str::<RawConfig>(text).expect_err("must fail");

    assert!(
        !error.to_string().contains(".toml"),
        "the parser must not invent a file name, got: {}",
        error
    );
}

#[test]
fn a_valid_document_deserializes() {
    // Reads every field, so the model is exercised rather than only parsed.
    let text = "version = 1\n\n[server]\naddress = \"127.0.0.1:8080\"\n";

    let config = toml::from_str::<RawConfig>(text).expect("a valid document must parse");

    assert_eq!(config.version, 1);
    assert_eq!(config.server.address, "127.0.0.1:8080");
}
