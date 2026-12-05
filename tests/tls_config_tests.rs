//! Validation of `[listeners.tls]`: the certificate and key are read and
//! checked at validation time, and every refusal names its field.
//!
//! Certificates and keys are generated here, for each run. None is committed.

use std::path::{Path, PathBuf};

use connduit::config::{ConfigFailure, parse_and_validate};

/// A directory of generated TLS files that removes itself.
struct TlsFiles {
    directory: PathBuf,
}

impl TlsFiles {
    fn new(name: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("connduit-tls-config-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create the temporary directory");
        Self { directory }
    }

    /// Writes `contents` and returns the file's path.
    fn write(&self, file: &str, contents: &str) -> PathBuf {
        let path = self.directory.join(file);
        std::fs::write(&path, contents).expect("write the TLS file");
        path
    }

    /// Generates a self-signed certificate and its key, as PEM files.
    fn identity(&self, stem: &str) -> (PathBuf, PathBuf) {
        let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
            .expect("generate a throwaway certificate");

        (
            self.write(&format!("{stem}.crt"), &generated.cert.pem()),
            self.write(
                &format!("{stem}.key"),
                &generated.signing_key.serialize_pem(),
            ),
        )
    }
}

impl Drop for TlsFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A complete configuration whose listener names the given TLS files.
///
/// TOML literal strings (single quotes) keep Windows backslashes intact.
fn config(certificate: &Path, private_key: &Path) -> String {
    format!(
        r#"version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8443"

[listeners.tls]
certificate = '{}'
private_key = '{}'

[limits]
max_connections = 100
max_in_flight = 50
max_header_bytes = 16384
max_header_count = 100
max_request_body = "1MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "30s"
read_idle = "30s"
write_idle = "30s"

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
path = "/api"
"#,
        certificate.display(),
        private_key.display()
    )
}

/// Returns the message reported for `field`, failing if it is not reported.
fn rejection(text: &str, field: &str) -> String {
    match parse_and_validate(text, Path::new("tls.toml")) {
        Err(ConfigFailure::Invalid { errors, .. }) => errors
            .iter()
            .find(|error| error.field == field)
            .unwrap_or_else(|| panic!("`{field}` must be reported, got: {errors:?}"))
            .message
            .clone(),
        Err(other) => panic!("expected a validation failure, got: {other}"),
        Ok(_) => panic!("the configuration must be rejected"),
    }
}

#[test]
fn a_matching_certificate_and_key_validate() {
    let files = TlsFiles::new("valid");
    let (certificate, key) = files.identity("server");

    let validated = parse_and_validate(&config(&certificate, &key), Path::new("tls.toml"))
        .expect("a matching pair is valid");

    assert!(validated.tls.is_some(), "the listener has a TLS identity");
}

#[test]
fn a_listener_without_the_table_is_plaintext() {
    let text = config(Path::new("unused"), Path::new("unused"));
    let start = text.find("[listeners.tls]").expect("the table is present");
    let end = text.find("[limits]").expect("the next table is present");
    let plaintext = format!("{}{}", &text[..start], &text[end..]);

    let validated =
        parse_and_validate(&plaintext, Path::new("plain.toml")).expect("plaintext is valid");

    assert!(validated.tls.is_none());
}

#[test]
fn a_missing_certificate_file_is_reported_on_its_field() {
    let files = TlsFiles::new("missing-cert");
    let (_, key) = files.identity("server");
    let absent = files.directory.join("absent.crt");

    let message = rejection(&config(&absent, &key), "listeners[0].tls.certificate");

    assert!(message.contains("cannot read"), "got: {message}");
    assert!(
        message.contains("absent.crt"),
        "the path is named: {message}"
    );
}

#[test]
fn a_missing_key_file_is_reported_on_its_field() {
    let files = TlsFiles::new("missing-key");
    let (certificate, _) = files.identity("server");
    let absent = files.directory.join("absent.key");

    let message = rejection(
        &config(&certificate, &absent),
        "listeners[0].tls.private_key",
    );

    assert!(message.contains("cannot read"), "got: {message}");
}

#[test]
fn a_file_that_is_not_a_certificate_is_rejected() {
    let files = TlsFiles::new("garbage-cert");
    let (_, key) = files.identity("server");
    let garbage = files.write("garbage.crt", "this is not PEM\n");

    let message = rejection(&config(&garbage, &key), "listeners[0].tls.certificate");

    assert!(
        message.contains("contains no certificate"),
        "got: {message}"
    );
}

#[test]
fn a_file_that_is_not_a_key_is_rejected_without_echoing_it() {
    let files = TlsFiles::new("garbage-key");
    let (certificate, _) = files.identity("server");
    let garbage = files.write("garbage.key", "SECRET-LOOKING-CONTENT\n");

    let message = rejection(
        &config(&certificate, &garbage),
        "listeners[0].tls.private_key",
    );

    assert!(
        message.contains("no usable PEM private key"),
        "got: {message}"
    );
    assert!(
        !message.contains("SECRET-LOOKING-CONTENT"),
        "file contents must never be printed: {message}"
    );
}

#[test]
fn a_key_for_another_certificate_is_rejected() {
    let files = TlsFiles::new("mismatch");
    let (certificate, _) = files.identity("server");
    let (_, other_key) = files.identity("other");

    let message = rejection(
        &config(&certificate, &other_key),
        "listeners[0].tls.private_key",
    );

    assert!(
        message.contains("cannot be used with the certificate"),
        "got: {message}"
    );
}

#[test]
fn a_directory_is_not_read_as_a_certificate() {
    let files = TlsFiles::new("directory");
    let (_, key) = files.identity("server");

    let message = rejection(
        &config(&files.directory, &key),
        "listeners[0].tls.certificate",
    );

    assert!(message.contains("not a regular file"), "got: {message}");
}

#[test]
fn an_unknown_field_in_the_table_is_rejected() {
    let files = TlsFiles::new("unknown-field");
    let (certificate, key) = files.identity("server");
    let text = config(&certificate, &key)
        .replace("[listeners.tls]", "[listeners.tls]\nmin_version = \"1.3\"");

    let failure =
        parse_and_validate(&text, Path::new("tls.toml")).expect_err("unknown fields are refused");

    assert!(
        matches!(failure, ConfigFailure::Load(_)),
        "later-version fields are not accepted early, got: {failure}"
    );
}
