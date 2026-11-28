# ADR-0001: Technology Stack for v0.0.1

- **Status:** Accepted for v0.0.1
- **Date:** 2026-11-26

## Context

The first release needs an asynchronous HTTP listener and client, TOML configuration, a CLI, structured logs, and streaming request/response bodies. The stack should minimize plumbing while keeping the project small.

## Decision

| Responsibility | Choice | Reason |
|---|---|---|
| Language | Rust stable | Memory safety, native binary, explicit types |
| Async runtime | Tokio | Async execution and timeout primitive |
| HTTP server | Axum | Small HTTP server API built on Hyper |
| HTTP client | Reqwest | Shared async client and streamed response support |
| Config | Serde + TOML | Typed, readable config |
| CLI | Clap derive | Typed command-line parsing |
| Errors | thiserror + anyhow | Domain errors and process-boundary reporting |
| Logs | tracing + tracing-subscriber | Structured diagnostics |
| Tests | Rust test framework + Tokio tests | Unit and async integration coverage |

## Proposed manifest

`Cargo.toml.example` is the dependency baseline. Verify exact feature names against the selected crate versions and compile the project before implementation proceeds.

## HTTP client timeout rule

Do not configure Reqwest's total request timeout for the response-header deadline. Wrap the `execute` future in `tokio::time::timeout`; this future resolves when the response headers are available. Consume the response body outside that timeout so long-lived streams are not cut off.

## Alternatives

### Hyper directly

Hyper offers lower-level control but requires more server and body plumbing. Revisit only if Axum/Reqwest cannot meet a demonstrated requirement.

### Node.js gateway

Not selected for the core engine. A future npm launcher may start the Rust binary, but Node.js will not implement the gateway itself.

### Tower middleware framework

Not needed for the first release. Introduce only if a concrete behavior requires it.

## Consequences

Benefits:
- Small async Rust stack.
- Faster path to a tested reverse proxy.
- Shared HTTP client can reuse connections.
- Less protocol plumbing in application code.

Trade-offs:
- Axum/Reqwest body adapters require careful testing.
- Framework behavior must be checked against locked versions.
- Lower-level control may require a later measured redesign.

## Revisit when

- Required streaming semantics cannot be met.
- A required protocol feature is unsupported.
- Profiling shows a material limitation.
- Security review identifies an unconfigurable unsafe behavior.
