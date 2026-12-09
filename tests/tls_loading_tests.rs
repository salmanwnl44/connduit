//! Loading TLS material from disk, and what the resulting values print.
//!
//! `tls_config_tests.rs` covers the same files as a configuration validates
//! them. These go at `connduit::tls` directly, for the refusals a
//! configuration never reaches and for the two `Debug` implementations whose
//! documented job is to print nothing secret.

use std::path::PathBuf;

use connduit::tls;

/// A directory of generated files that removes itself.
struct Files {
    directory: PathBuf,
}

impl Files {
    fn new(name: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("connduit-tls-load-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create the temporary directory");
        Self { directory }
    }

    fn write(&self, file: &str, contents: &str) -> PathBuf {
        let path = self.directory.join(file);
        std::fs::write(&path, contents).expect("write the file");
        path
    }

    /// A self-signed certificate and its key, as PEM.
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

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Every certificate in a bundle has to be usable as a trust anchor. A bundle
/// that were partly ignored would be trusted differently from how it reads, so
/// the refusals name the file and say which of the three things went wrong.
#[test]
fn a_bundle_that_is_not_a_usable_set_of_trust_anchors_is_refused() {
    let files = Files::new("roots");
    let (certificate, key) = files.identity("ca");

    let cases = [
        (files.write("empty.pem", ""), "contains no certificate"),
        (
            files.write("prose.pem", "this is not a certificate\n"),
            "contains no certificate",
        ),
        (
            files.write(
                "not-base64.pem",
                "-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n",
            ),
            "not a valid PEM certificate bundle",
        ),
        // Valid base64 inside a well-formed block, so it is read as a
        // certificate and refused only when it is offered as a trust anchor.
        // That is the third of the three refusals, and the one that keeps a
        // partly usable bundle from being trusted as if it were whole.
        (
            files.write(
                "truncated.pem",
                "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
            ),
            "cannot be a trust anchor",
        ),
        (key, "contains no certificate"),
    ];

    for (path, expected) in cases {
        let error = tls::load_roots(&path).expect_err("this bundle must be refused");
        assert!(
            error.contains(expected),
            "{path:?}: expected {expected:?}, got {error:?}"
        );
        assert!(
            error.contains(&path.display().to_string()),
            "the message names the file: {error:?}"
        );
    }

    // The same function accepts the certificate the cases were built around,
    // so the refusals above are about the content and not the loading.
    tls::load_roots(&certificate).expect("a self-signed certificate is a usable trust anchor");
}

/// A file too large to be a credential is refused by size, before it is read,
/// so a wrong path cannot make the gateway read an arbitrary amount at startup.
#[test]
fn a_file_larger_than_the_limit_is_refused_without_reading_it() {
    let files = Files::new("large");
    // The limit is 1 MiB. A valid header keeps the refusal attributable to the
    // size rather than to the content.
    let mut contents = String::from("-----BEGIN CERTIFICATE-----\n");
    contents.push_str(&"A".repeat(1024 * 1024 + 1));
    let path = files.write("huge.pem", &contents);

    let error = tls::load_roots(&path).expect_err("an oversized file must be refused");
    assert!(error.contains("is larger than"), "got: {error:?}");
    assert!(
        error.contains("1048576"),
        "the message gives the limit: {error:?}"
    );
}

/// The limit refuses a file *larger* than 1 MiB, so a file of exactly 1 MiB
/// has to be read. Mutation testing found this boundary unpinned: turning the
/// `>` into a `>=` passed the whole suite, and under that change the refusal
/// tells an operator their 1048576-byte file "is larger than 1048576 bytes",
/// which is false. `body.rs` pins the same boundary from the other side with
/// `a_declared_body_at_the_cap_is_forwarded`; this is the TLS equivalent.
#[test]
fn a_file_at_exactly_the_limit_is_read() {
    let files = Files::new("at-limit");
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
        .expect("generate a throwaway certificate");

    // Pad to exactly the cap. Trailing newlines sit outside the PEM block, so
    // the bundle stays a valid single certificate at precisely 1 MiB.
    let mut contents = generated.cert.pem();
    let limit = 1024 * 1024;
    assert!(
        contents.len() < limit,
        "a generated certificate must leave room to pad"
    );
    contents.push_str(&"\n".repeat(limit - contents.len()));

    let path = files.write("at-limit.pem", &contents);
    assert_eq!(
        std::fs::metadata(&path)
            .expect("the padded file exists")
            .len(),
        limit as u64,
        "the file has to be exactly at the cap for this test to mean anything"
    );

    let roots = tls::load_roots(&path).expect("a file at exactly the limit must be read");
    assert_eq!(
        format!("{roots:?}"),
        "TrustRoots(1 certificates)",
        "the certificate inside the padded file is the one that was loaded"
    );
}

/// A path that is not a regular file is refused as such. A directory is the
/// case an operator meets, by naming the directory the certificate is in.
#[test]
fn a_path_that_is_not_a_regular_file_is_refused() {
    let files = Files::new("directory");

    let error = tls::load_roots(&files.directory).expect_err("a directory must be refused");
    assert!(error.contains("is not a regular file"), "got: {error:?}");

    let missing = files.directory.join("absent.pem");
    let error = tls::load_roots(&missing).expect_err("a missing file must be refused");
    assert!(error.contains("cannot read"), "got: {error:?}");
}

/// A certificate file that parses but carries no certificate is refused by
/// `load_server` as well, which is a different path from `load_roots`.
#[test]
fn a_server_certificate_file_with_no_certificate_is_refused() {
    let files = Files::new("server");
    let (certificate, key) = files.identity("site");

    let empty = files.write("empty.pem", "");

    // The variant says which file is at fault, which is the part an operator
    // acts on, so both halves are asserted.
    //
    // Nothing here prints the error. Its documented contract is to carry a
    // path and a reason and never file contents, and `tls_config_tests.rs`
    // pins that; but a test is the wrong place to rely on it, because a
    // failure message goes to a CI log. The assertions below therefore name
    // what they expected rather than report what they got.
    let error = tls::load_server(&empty, &key).expect_err("an empty chain must be refused");
    let tls::ServerTlsError::Certificate(message) = error else {
        panic!("an empty certificate file must be blamed on the certificate");
    };
    assert!(
        message.contains("contains no certificate"),
        "the message says the file holds no certificate"
    );
    assert!(message.contains("empty.pem"), "the message names the file");

    let error =
        tls::load_server(&certificate, &empty).expect_err("an empty key file must be refused");
    let tls::ServerTlsError::PrivateKey(message) = error else {
        panic!("an empty key file must be blamed on the key");
    };
    assert!(
        message.contains("no usable PEM private key"),
        "the message says the file holds no usable key"
    );
    assert!(message.contains("empty.pem"), "the message names the file");

    // The pair that belongs together still loads, so the refusals are about
    // the empty file and not about the loading.
    tls::load_server(&certificate, &key).expect("a matching certificate and key load");
}

/// Both types are documented to print nothing secret, and both end up in
/// `Debug` output of the configuration at startup. `TrustRoots` prints only how
/// many certificates it holds; `ServerTls` prints no key material.
#[test]
fn debug_output_carries_no_key_material() {
    let files = Files::new("debug");
    let (certificate, key) = files.identity("site");

    let roots = tls::load_roots(&certificate).expect("the certificate loads as a trust anchor");
    let printed = format!("{roots:?}");
    assert_eq!(printed, "TrustRoots(1 certificates)");

    let server = tls::load_server(&certificate, &key).expect("the pair loads");
    let printed = format!("{server:?}");
    assert_eq!(printed, "ServerTls(..)");

    // The PEM bodies are what must not appear. Compare against the files on
    // disk rather than a fixed string, so this keeps working if the generator
    // changes.
    let key_pem = std::fs::read_to_string(&key).expect("read the key back");
    let certificate_pem = std::fs::read_to_string(&certificate).expect("read the certificate back");
    for secret in [&key_pem, &certificate_pem] {
        for line in secret.lines().filter(|line| !line.starts_with("-----")) {
            assert!(
                !printed.contains(line) && !format!("{roots:?}").contains(line),
                "Debug output must not carry PEM material: {line}"
            );
        }
    }
}
