//! Connduit binary entry point.
//!
//! This is the composition root: parse arguments, select the mode, run, and
//! report an exit code. Gateway behaviour lives in the library.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// A small configurable HTTP reverse proxy.
#[derive(Debug, Parser)]
#[command(name = "connduit", version, about)]
struct Cli {
    /// Path to the TOML configuration file.
    ///
    /// There is no default path and no environment-variable interpolation.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate the configuration and exit without binding anything.
    Validate,
}

/// The run finished, or the configuration is valid.
const EXIT_OK: u8 = 0;
/// The process could not start for a reason other than the configuration.
const EXIT_STARTUP: u8 = 1;
/// The invocation was wrong.
const EXIT_USAGE: u8 = 2;
/// The configuration file was missing, malformed, or semantically invalid.
const EXIT_INVALID_CONFIG: u8 = 3;

#[tokio::main]
async fn main() -> ExitCode {
    // Parse first: `--help` and `--version` must not initialise telemetry.
    let cli = Cli::parse();

    // JSON lines through a bounded queue: a saturated logger drops and counts
    // rather than adding latency to requests.
    let (subscriber, dropped, drain) = connduit::telemetry::json_subscriber(
        connduit::telemetry::DEFAULT_QUEUE_CAPACITY,
        Box::new(std::io::stderr()),
    );

    if tracing::subscriber::set_global_default(subscriber).is_err() {
        eprintln!("connduit: telemetry is already initialised");
        return ExitCode::from(EXIT_STARTUP);
    }

    tracing::debug!(
        queue_capacity = connduit::telemetry::DEFAULT_QUEUE_CAPACITY,
        "telemetry started"
    );
    // The drain thread is detached on purpose: it ends when the process does.
    // `run_and_finish` waits for it to write what is queued before `main`
    // returns.
    let _ = (&dropped, drain);

    // Telemetry is live and the queue already holds a line, so every exit from
    // here on goes through one place, and no mode can forget the flush.
    ExitCode::from(run_and_finish(cli, connduit::telemetry::flush).await)
}

/// Runs the selected mode, writes out the log queue, and returns the exit code.
///
/// The last request events of a run are queued when it returns, and `validate`
/// queues its own; the drain thread is detached, so without the wait here they
/// would be lost when the process exits.
///
/// `flush` is [`connduit::telemetry::flush`] in the binary. It is a parameter
/// because that function waits on a process-wide queue a test cannot own: the
/// seam is what lets a test assert that a mode reaches the flush at all.
async fn run_and_finish(cli: Cli, flush: impl FnOnce(std::time::Duration) -> bool) -> u8 {
    let code = dispatch(cli).await;

    if !flush(LOG_FLUSH_TIMEOUT) {
        eprintln!("connduit: some log lines were not written before exit");
    }

    code
}

/// Selects the mode from the parsed arguments and returns its exit code.
async fn dispatch(cli: Cli) -> u8 {
    let Some(path) = cli.config else {
        eprintln!("connduit: --config <PATH> is required");
        return EXIT_USAGE;
    };

    match cli.command {
        Some(Command::Validate) => match connduit::validate_file(&path) {
            Ok(()) => {
                println!("configuration is valid: {}", path.display());
                EXIT_OK
            }
            Err(error) => {
                eprintln!("connduit: {error}");
                EXIT_INVALID_CONFIG
            }
        },
        None => match connduit::run(&path).await {
            Ok(()) => EXIT_OK,
            Err(error) => {
                eprintln!("connduit: {error}");
                exit_code_for(&error)
            }
        },
    }
}

/// How long shutdown waits for queued log lines to reach stderr.
const LOG_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// A configuration problem is a distinct exit code from a startup failure.
fn exit_code_for(error: &connduit::StartupError) -> u8 {
    match error {
        connduit::StartupError::Config(_) | connduit::StartupError::Invalid { .. } => {
            EXIT_INVALID_CONFIG
        }
        _ => EXIT_STARTUP,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use clap::Parser;
    use clap::error::ErrorKind;

    use super::{Cli, Command, EXIT_INVALID_CONFIG, EXIT_OK, EXIT_USAGE, run_and_finish};

    /// A configuration the validator accepts, read from disk as the binary does.
    const VALID_CONFIG: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/valid-one-route.toml"
    );
    /// A path no fixture occupies, so `validate` takes its failure exit.
    const ABSENT_CONFIG: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/no-such-fixture.toml"
    );

    #[test]
    fn the_run_form_takes_a_config_path() {
        let cli = Cli::try_parse_from(["connduit", "--config", "app.toml"]).expect("must parse");

        assert_eq!(cli.config.expect("config").to_string_lossy(), "app.toml");
        assert!(cli.command.is_none(), "no subcommand means run");
    }

    #[test]
    fn the_validate_form_is_a_subcommand() {
        let cli = Cli::try_parse_from(["connduit", "validate", "--config", "app.toml"])
            .expect("must parse");

        assert_eq!(cli.config.expect("config").to_string_lossy(), "app.toml");
        assert!(matches!(cli.command, Some(Command::Validate)));
    }

    #[test]
    fn the_config_flag_is_global() {
        // Accepted before the subcommand, which is what a global flag means.
        let cli = Cli::try_parse_from(["connduit", "--config", "app.toml", "validate"])
            .expect("must parse");

        assert!(matches!(cli.command, Some(Command::Validate)));
    }

    #[test]
    fn version_is_available_to_the_launcher() {
        // Spike S7 proved the npm launcher cannot verify anything without this.
        let error = Cli::try_parse_from(["connduit", "--version"]).expect_err("--version exits");

        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
    }

    #[test]
    fn help_is_available() {
        let error = Cli::try_parse_from(["connduit", "--help"]).expect_err("--help exits");

        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
    }

    #[test]
    fn unknown_subcommands_are_rejected() {
        let error = Cli::try_parse_from(["connduit", "serve"]).expect_err("unknown subcommand");

        assert_eq!(error.kind(), ErrorKind::InvalidSubcommand);
    }

    /// Runs the arguments through the exit path `main` uses, with the flush
    /// recorded rather than performed, and returns the exit code and how many
    /// flushes it ran.
    async fn exit_of(arguments: &[&str]) -> (u8, usize) {
        let cli = Cli::try_parse_from(arguments).expect("must parse");
        let flushes = Cell::new(0_usize);

        // The closure stands in for `connduit::telemetry::flush`; reporting
        // success keeps the warning for a stuck queue out of the test output.
        let code = run_and_finish(cli, |_timeout| {
            flushes.set(flushes.get() + 1);
            true
        })
        .await;

        (code, flushes.get())
    }

    /// Regression for #404: `validate` returned without flushing, so whether a
    /// queued diagnostic survived depended on the detached drain thread winning
    /// a race with process exit.
    ///
    /// The assertion is on the flush, not on stderr, because the line does
    /// reach stderr today: an output assertion passes with the defect present
    /// and so proves nothing. These tests fail on the previous revision, where
    /// only the `run` mode reached the flush.
    #[tokio::test]
    async fn validate_flushes_the_log_queue_on_its_success_exit() {
        let (code, flushes) = exit_of(&["connduit", "validate", "--config", VALID_CONFIG]).await;

        assert_eq!(code, EXIT_OK, "a valid file still exits 0");
        assert_eq!(flushes, 1, "the queue must be written out before exit");
    }

    /// The failure exit matters more than the success one: the lines at risk are
    /// the validation errors the operator ran the command to read.
    #[tokio::test]
    async fn validate_flushes_the_log_queue_on_its_failure_exit() {
        let (code, flushes) = exit_of(&["connduit", "validate", "--config", ABSENT_CONFIG]).await;

        assert_eq!(code, EXIT_INVALID_CONFIG, "a bad file still exits 3");
        assert_eq!(flushes, 1, "the queue must be written out before exit");
    }

    /// The usage exit is reached after telemetry is initialised too, so it owes
    /// the queue the same wait.
    #[tokio::test]
    async fn a_missing_config_flag_flushes_the_log_queue() {
        let (code, flushes) = exit_of(&["connduit"]).await;

        assert_eq!(code, EXIT_USAGE, "a missing --config still exits 2");
        assert_eq!(flushes, 1, "the queue must be written out before exit");
    }
}
