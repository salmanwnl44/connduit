# CONNDUIT v0.0.1 — Task Board

Complete tasks in order. A task is not complete until its acceptance checks have actually been run.

## M00 — Repository foundation

- [ ] T001 Create the Rust binary package and `lib.rs`.
- [ ] T002 Create `Cargo.toml` from `Cargo.toml.example` and resolve dependencies.
- [ ] T003 Add `.gitignore` and repository formatting settings only if needed.
- [ ] T004 Verify fmt, check, test, and Clippy commands.
- [ ] T005 Add README and example configuration.

**Exit gate:** clean build and all M00 quality commands pass.

## M01 — CLI and configuration

- [ ] T010 Add `--config <PATH>`.
- [ ] T011 Define typed config structs.
- [ ] T012 Implement TOML loading.
- [ ] T013 Implement semantic validation.
- [ ] T014 Validate origin-only HTTP upstream URLs and route references.
- [ ] T015 Add config tests.

**Exit gate:** invalid config exits before listener bind.

## M02 — Routing

- [ ] T020 Implement segment-boundary prefix matching.
- [ ] T021 Implement longest-prefix selection.
- [ ] T022 Implement explicit method allowlists.
- [ ] T023 Distinguish 404 from 405.
- [ ] T024 Add routing tests.

**Exit gate:** deterministic route decisions tested without network I/O.

## M03 — Listener

- [ ] T030 Start one Axum listener.
- [ ] T031 Add shared application state.
- [ ] T032 Wire request handler to route matcher.
- [ ] T033 Test bind failure and Ctrl+C shutdown.

**Exit gate:** request reaches handler and process stops cleanly.

## M04 — Reverse proxy

- [ ] T040 Build one shared Reqwest client.
- [ ] T041 Build upstream URI from origin-only URL and incoming origin-form path/query.
- [ ] T042 Filter request headers.
- [ ] T043 Forward method and query.
- [ ] T044 Stream request body.
- [ ] T045 Execute upstream request.
- [ ] T046 Filter response headers and append Via.
- [ ] T047 Stream response body.
- [ ] T048 Test two routes against two local backends.

**Exit gate:** end-to-end forwarding works without full-body buffering.

## M05 — Errors and logs

- [ ] T050 Define gateway error types and JSON format.
- [ ] T051 Implement 404 and 405.
- [ ] T052 Map upstream transport errors to 502.
- [ ] T053 Add 10-second response-header deadline and 504.
- [ ] T054 Add structured startup and request outcome logs.
- [ ] T055 Verify sensitive values are not logged.

**Exit gate:** documented error cases are tested and long response streams are not cut off by the response-header timeout.

## M06 — Release verification

- [ ] T060 Add chunked and large-body streaming tests.
- [ ] T061 Add response-stream failure test.
- [ ] T062 Add cancellation test where supported.
- [ ] T063 Run all quality commands.
- [ ] T064 Review dependency tree and licenses.
- [ ] T065 Update README and limitations.
- [ ] T066 Run clean-checkout smoke test.

**Exit gate:** tested behavior matches the v0.0.1 release statement.

## Task report template

```text
Task:
Implemented:
Files changed:
Tests added:
Commands run:
Observed results:
Known limitations:
Status: Planned | Implemented | Tested | Supported
```
