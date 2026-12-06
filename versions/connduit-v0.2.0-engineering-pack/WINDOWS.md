# v0.2.0 Windows Contract

**Target:** `x86_64-pc-windows-msvc`, Windows 10 and Windows Server 2019 or later.
**Supersedes for v0.2.0:** ADR-0006 (Windows is not a v0.1.0 target). The promotion is recorded in its own ADR (M00-02).

## What "supported" means

The same behaviour as on Linux and macOS for configuration, routing, forwarding, limits, deadlines, the admin listener, logging, and exit codes. The whole test suite runs on Windows in a required CI job.

## Shutdown

Windows has no `SIGTERM`. The drain is triggered by a console control event:

| Event | Source | Behaviour |
|---|---|---|
| `CTRL_C` | Ctrl+C in the console | drain, exit 0 |
| `CTRL_BREAK` | Ctrl+Break, or a supervisor sending the event to the process group | drain, exit 0 |
| `CTRL_CLOSE` | the console window is closed | drain; Windows ends the process after about five seconds regardless |
| `CTRL_SHUTDOWN` | the system is shutting down | drain within the time Windows allows |

The drain bound is the same ten seconds as elsewhere. Where Windows imposes a shorter limit, Windows wins, and the runbook says so.

`taskkill /F` and `TerminateProcess` end the process without a drain, exactly as `SIGKILL` does on Unix.

## Configuration

- Paths are passed to the operating system unchanged. Diagnostics print them as given.
- A configuration file with CRLF line endings is valid, and diagnostics report the correct line.
- Write paths as TOML literal strings (`'C:\tls\key.pem'`), so backslashes are not read as escapes.
- There is no `RLIMIT_NOFILE`. The connection limit is checked against the same floor used on any platform where the limit cannot be read; the rule is documented in `CONFIG_VALIDATION.md`.

## Differences an operator will notice

- **A refused connection is slow.** Windows retries a refused connection for about two seconds before reporting it. With `upstream_connect` or `upstream_ttfb` at or below two seconds, an upstream that is down is answered `504` (`upstream_connect_timeout` or `upstream_timeout`) where Linux answers `502 upstream_connect`. The gateway does not hide this: the outcome says what was observed.
- **`curl` and a private CA.** The bundled `curl` uses Schannel, which checks revocation and fails silently when the CA publishes no revocation list. Use `--ssl-no-revoke` when testing a listener whose certificate comes from a private CA.

## Distribution

| Channel | Artefact |
|---|---|
| GitHub release | `connduit-<tag>-x86_64-pc-windows-msvc.zip` containing `connduit.exe`, listed in `SHA256SUMS`, with build provenance |
| npm | `@connduit/win32-x64-msvc`, selected by the launcher for `win32` / `x64` |
| crates.io | `cargo install connduit` with the MSVC build tools |

The npm launcher does not forward signals on Windows: the console delivers Ctrl+C and Ctrl+Break to every process attached to it, so the gateway receives the event directly. The launcher waits for the child and returns its exit code.

## Not in v0.2.0

- Running as a Windows service (no Service Control Manager integration).
- Windows on ARM64.
- A container image for Windows.

## Evidence required

- The required `Test (windows-latest)` job passes the full suite.
- A process test on Windows starts the binary, forwards a request, sends `CTRL_BREAK`, and asserts a drained exit 0 (M01-02).
- The release workflow builds the archive; the launcher tests select the Windows package.
