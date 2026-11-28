# Implementation Plan — CONNDUIT v0.0.1

Implement one small vertical slice at a time. Every phase must compile and pass its relevant tests before moving on.

## M00 — Repository foundation

Deliver:
- one Rust binary package;
- thin `main.rs` and reusable `lib.rs`;
- selected dependencies and feature flags;
- `.gitignore`;
- README and example configuration.

Acceptance:
- `cargo fmt --check` passes;
- `cargo check --all-targets` passes;
- `cargo test --all-targets` passes;
- `cargo clippy --all-targets --all-features -- -D warnings` passes.

## M01 — CLI and configuration

Implement:
- `--config <PATH>`;
- typed Serde configuration;
- TOML loading;
- semantic validation;
- useful startup diagnostics.

Test missing files, malformed TOML, unsupported version, invalid listener address, duplicate IDs, invalid methods, invalid upstream URLs, duplicate prefixes, and missing upstream references.

Acceptance: invalid configuration exits before listener binding.

## M02 — Routing

Implement a pure route matcher.

Test:
- exact prefix;
- child path;
- segment-boundary mismatch;
- longest prefix;
- route miss;
- allowed method;
- method mismatch;
- duplicate prefix rejection.

Acceptance: deterministic route decisions without network I/O.

## M03 — Listener

Implement one Axum HTTP listener and shared application state.

Acceptance:
- binds configured address;
- request reaches handler;
- bind failure exits non-zero with a useful diagnostic;
- Ctrl+C stops the process cleanly.

## M04 — Proxy vertical slice

Implement:
- one shared Reqwest client;
- origin-only upstream target construction;
- request and response header filtering;
- method/path/query forwarding;
- streamed request body;
- upstream execution;
- streamed response body;
- two-backend integration test.

Acceptance: two routes reach different local backends and bodies are not fully buffered.

## M05 — Errors, timeout, and logs

Implement:
- 404 and 405 behavior;
- 502 and 504 behavior;
- JSON gateway error format;
- 10-second response-header deadline;
- structured startup and request outcome logs;
- sensitive-value redaction.

Acceptance: each gateway error has an integration test and a long response stream is not cut off by the response-header deadline.

## M06 — Release verification

Complete:
- request and response streaming tests;
- chunked/unknown-length response test;
- client cancellation test where supported;
- clean-checkout smoke test;
- dependency and license review;
- README and limitation review.

Acceptance: all quality gates pass and the release statement matches tested behavior.

## Change discipline

Use small commits. Do not combine unrelated refactors with feature work. Update configuration documentation and tests whenever an externally visible contract changes.
