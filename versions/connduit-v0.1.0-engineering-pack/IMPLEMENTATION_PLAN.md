# v0.1.0 Implementation Plan

This plan follows milestones M00–M07 in the authoritative design. Each milestone must end with demonstrable behavior, tests, and matching documentation.

| Milestone | Deliverable | Exit criteria |
|---|---|---|
| M00 | Design freeze and technical spikes S1-S5 and S7 | Owner decisions recorded; HTTP client, I/O deadlines, policy composition, TOML diagnostics, semaphore behavior, and npm process behavior have evidence. |
| M01 | Rust foundation, CI, linting, tests, `lib.rs`, thin CLI | Reproducible local quality gate; startup and CLI behavior tested. |
| M02 | Mock-upstream harness and HTTP listener | Local deterministic backend harness; listener accepts requests and shuts down predictably. |
| M03 | Config parser/validator, router, path normalizer, fuzz targets | Strict schema validation; deterministic routing; normalization property and fuzz tests. |
| M04 | Reverse proxy, header contract, streamed vertical slice | A real request is routed to one backend; request and response bodies stream; HTTP header behavior is tested. |
| M05 | Timeouts, caps, bulkheads, cancellation, stale-connection behavior | Deadlines work at the I/O layer; limits are bounded; cancellation releases permits; only the documented narrow retry occurs. |
| M06 | Errors, graceful shutdown, counters, admin listener, logging | Stable error responses, readiness/draining semantics, bounded telemetry, redaction, and graceful drain are demonstrated. |
| M07 | Docker, release binaries, npm developer channel, docs, support matrix | Clean-environment installs work for every declared target; package/binary versions match; release artifacts have checksums/provenance. |

## Required vertical slice

Before broadening implementation, prove the smallest end-to-end path:

1. Accept one HTTP/1.1 request.
2. Parse and validate the request.
3. Normalize the path and match one configured route.
4. Connect to one configured upstream.
5. Stream the request body upstream.
6. Stream the upstream response to the client.
7. Preserve the documented header and error semantics.
8. Cancel safely and release all permits when either side disconnects.

## Technical spikes

| Spike | Question | Evidence required |
|---|---|---|
| S1 | HTTP client pooling, per-host limits, stale reuse, cancellation | Written behavior table and passing tests. |
| S2 | I/O-level read-idle and write-idle enforcement | Working wrapper; no unacceptable throughput regression. |
| S3 | Policy composition and router choice | Precedence and hook composition demonstrated. |
| S4 | TOML versus YAML error-span quality | Parser decision recorded; TOML remains default unless evidence overturns it. |
| S5 | Semaphore resize and cancellation | Limit-change and permit-release semantics proven. |
| S7 | npm shim signals, exit codes, `--ignore-scripts`, and pnpm | Packaging test matrix passes. |

S6 (TLS provider and cross-compilation) was removed: TLS is excluded from v0.1.0, so a TLS spike cannot gate it. See ADR-0007.

## Implementation rule

Do not build empty scaffolding for future milestones. Create modules when the first behavior is implemented. Do not introduce multi-crate architecture, plugin APIs, or generalized abstractions without a demonstrated need.
