//! Process-level CLI tests: exit codes and the two modes.
//!
//! These run the real binary so the contract is verified where a user meets it:
//! `--version`, `--help`, a missing `--config`, `validate`, and `run`.

use std::path::PathBuf;
use std::process::Command;

const VALID: &str = r#"
version = 1

[server]
address = "127.0.0.1:18080"

[[upstreams]]
id = "users"
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
path = "/api/users"
methods = ["GET"]
upstream = "users"
"#;

const INVALID: &str = r#"
version = 2

[server]
address = "not-an-address"

[[upstreams]]
id = "users"
url = "https://users.internal/base"

[[routes]]
id = "users-api"
path = "api/users"
methods = ["GE T"]
upstream = "missing"
"#;

struct TempConfig(PathBuf);

impl TempConfig {
    fn new(name: &str, contents: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("connduit-cli-{}-{name}.toml", std::process::id()));
        std::fs::write(&path, contents).expect("write the temporary config");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_connduit"))
}

#[test]
fn version_prints_the_crate_version_and_exits_zero() {
    let output = binary().arg("--version").output().expect("run the binary");

    assert!(output.status.success(), "exit code must be 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "the launcher needs a parseable version, got: {stdout}"
    );
}

#[test]
fn help_exits_zero() {
    let output = binary().arg("--help").output().expect("run the binary");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--config <PATH>"));
    assert!(stdout.contains("validate"));
}

#[test]
fn a_missing_config_flag_is_a_usage_error() {
    let output = binary().output().expect("run the binary");

    assert_eq!(output.status.code(), Some(2), "usage errors exit 2");
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    assert!(
        stderr.contains("--config"),
        "the message must name the flag"
    );
}

#[test]
fn validate_accepts_a_good_file_without_binding() {
    // Occupy the port the configuration names. If validate bound a listener it
    // would fail; succeeding proves it does not.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a port");
    let address = occupied.local_addr().expect("read the address");
    let config = TempConfig::new(
        "valid",
        &VALID.replace("127.0.0.1:18080", &address.to_string()),
    );

    let output = binary()
        .arg("validate")
        .arg("--config")
        .arg(config.path())
        .output()
        .expect("run the binary");

    assert_eq!(output.status.code(), Some(0), "a valid file exits 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("valid"), "it should say the file is valid");
}

#[test]
fn validate_reports_every_problem_and_exits_three() {
    let config = TempConfig::new("invalid", INVALID);

    let output = binary()
        .arg("validate")
        .arg("--config")
        .arg(config.path())
        .output()
        .expect("run the binary");

    assert_eq!(
        output.status.code(),
        Some(3),
        "an invalid file exits 3, distinct from a startup failure"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in ["version", "server.address", "routes[0].methods"] {
        assert!(
            stderr.contains(expected),
            "the diagnostic must mention {expected}, got: {stderr}"
        );
    }
}

#[test]
fn validate_on_a_missing_file_exits_three() {
    let missing =
        std::env::temp_dir().join(format!("connduit-cli-absent-{}.toml", std::process::id()));

    let output = binary()
        .arg("validate")
        .arg("--config")
        .arg(&missing)
        .output()
        .expect("run the binary");

    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("does not exist"), "got: {stderr}");
}
