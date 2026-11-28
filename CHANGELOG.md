# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before `1.0.0`, minor versions may contain breaking changes; every breaking change is called out explicitly.

## [Unreleased]

### Added

- Engineering governance baseline: `AGENTS.md`, `CONTRIBUTING.md`, `SECURITY.md`, `ARCHITECTURE.md`, `ROADMAP.md`, and the `docs/` standards suite.- Architecture decision records for decision logging, AI-assisted development, specification-first implementation, and the Rust toolchain baseline.
- Threat model for the gateway's trust boundaries and request-handling risks.
- LLMOps policies for AI-assisted engineering, model/tool governance, evaluation, observability, and prompt/context management.
- Operational runbook and incident-response process.
- Repository configuration: Rust toolchain, formatter, linter, dependency policy, CI, and GitHub templates.
- Crate skeleton: `src/lib.rs` exposes a single `run()` entry point, `src/main.rs` is a thin composition root, and the binary exits non-zero while the gateway is unimplemented.
- Approved dependency baseline resolved and compiled: `axum`, `tokio`, `reqwest`, `serde`, `toml`, `clap`, `anyhow`, `thiserror`, `tracing`, `tracing-subscriber`, `url`, and `http`.
- CLI entry point: `--config <PATH>` is required, with no default and no environment interpolation. Startup reports missing files, TOML syntax errors, unknown fields, and every semantic violation in one pass.
- Configuration validation: all 14 rules from `docs/CONFIGURATION.md` §4, producing typed `SocketAddr`, `Url`, and `Method` values before the listener binds.

### Changed

- Repository bootstrap now treats Rust as the implementation language and records the remaining manifest conflict as a blocking audit item.
- Crate version aligned with the frozen implementation baseline: `0.1.0` → `0.0.1`.
- Package description no longer claims high performance; the v0.0.1 scope forbids performance claims.
- `Cargo.lock` now resolves 132 packages and must stay committed.

### Fixed

- Nothing yet.

### Security

- No runtime code has been released. Security policy and disclosure process are now documented.

## [0.0.1] - 2026-11-29

First functional developer preview. Narrow by design; see the README for the
excluded features.

### Added

- Configuration: strict TOML loading with distinct errors for a missing file,
  malformed TOML, unknown fields, and schema violations; semantic validation of
  all 14 rules with every failure reported in one pass.
- Routing: longest-prefix matching on the raw encoded path at a segment
  boundary, case-sensitive, with an explicit method allowlist and a `405`
  `Allow` header.
- Server: one HTTP/1.1 listener, graceful Ctrl+C shutdown, and a non-zero exit
  on bind failure.
- Forwarding: one shared HTTP client with redirects disabled, origin-only target
  construction that preserves the raw path, hop-by-hop and `Connection`-nominated
  header removal, `Via` appending, streamed request and response bodies, and a
  10-second response-header deadline mapping to `504`/`502`.
- Errors: six stable codes with a JSON body.
- Observability: one structured log event per request with route, method,
  status, duration, and outcome; no credentials, cookies, or query strings.

### Changed

- `README.md` re-encoded from UTF-16LE to UTF-8 and rewritten to describe what
  v0.0.1 actually does, including its limits.

### Security

- No production security claims. The gateway does not terminate TLS, authenticate
  clients, or rate limit.


[Unreleased]: https://github.com/salmanwnl44/connduit/compare/v0.0.1...HEAD
[0.0.1]: https://github.com/salmanwnl44/connduit/releases/tag/v0.0.1
