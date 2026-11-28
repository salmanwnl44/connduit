# Work Breakdown — CONNDUIT v0.0.1

**Status:** Implementation baseline
**Scope:** v0.0.1 only
**Module map:** [`MODULE_MAP.md`](MODULE_MAP.md)
**Machine-readable spec:** [`issues.json`](issues.json)
**Live issue numbers:** [`issue-numbers.json`](issue-numbers.json)

This document assigns every module and logical submodule to a tracked GitHub issue. Each ID below is annotated with its live issue number; the machine-readable map is [`issue-numbers.json`](issue-numbers.json). The issue IDs are stable and are used in branch names, commit messages, and pull requests.

---

## 1. Milestones

| Milestone | Name | Exit gate |
|---|---|---|
| M00 | Foundation | Crate builds; formatting, lints, tests, and CI are configured |
| M01 | Configuration | Invalid config exits before listener bind; fixtures pass |
| M02 | Routing | Deterministic route decisions tested without network I/O |
| M03 | Server | Request reaches the handler; bind failure and Ctrl+C behave correctly |
| M04 | Forwarding | Two routes reach two local backends without full-body buffering |
| M05 | Errors and observability | Documented error cases are tested; logs are structured and redacted |
| M06 | Verification and release | All quality gates pass; release statement matches tested behavior |

---

## 2. Task issues

| ID | Title | Module | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|---|
| M00-01 (#3) | Create crate skeleton and manifest | M00 | feature | P0 | — | `Cargo.toml`, `src/lib.rs`, `src/main.rs` |
| M00-02 (#4) | Configure toolchain, formatting, and lints | M00 | chore | P0 | M00-01 | `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `Cargo.toml` |
| M00-03 (#5) | Add CI quality gates and repository hygiene | M00 | chore | P0 | M00-02 | `.github/workflows/ci.yml`, `.gitignore`, `.editorconfig`, `.gitattributes`, `deny.toml` |
| M01-01 (#6) | Implement `--config <PATH>` CLI entry | M01 | feature | P0 | M00-01 | `src/main.rs`, `src/lib.rs` |
| M01-02 (#7) | Define typed configuration model | M01 | feature | P0 | M00-01 | `src/config.rs` |
| M01-03 (#8) | Implement strict TOML loader | M01 | feature | P0 | M01-02 | `src/config.rs` |
| M01-04 (#9) | Implement semantic validation and diagnostics | M01 | feature | P0 | M01-02, M01-03 | `src/config.rs` |
| M01-05 (#10) | Add configuration fixtures and unit tests | M01 | test | P0 | M01-03, M01-04 | `tests/config_tests.rs` |
| M02-01 (#11) | Implement segment-boundary prefix matcher | M02 | feature | P0 | M00-01 | `src/routing.rs` |
| M02-02 (#12) | Implement longest-prefix route table | M02 | feature | P0 | M02-01 | `src/routing.rs` |
| M02-03 (#13) | Implement method allowlist and 404/405 decision | M02 | feature | P0 | M02-01 | `src/routing.rs` |
| M02-04 (#14) | Add table-driven routing tests | M02 | test | P0 | M02-01, M02-02, M02-03 | `tests/routing_tests.rs` |
| M03-01 (#15) | Build shared application state | M03 | feature | P0 | M01-04, M02-02 | `src/lib.rs`, `src/main.rs` |
| M03-02 (#16) | Start the Axum listener | M03 | feature | P0 | M03-01 | `src/main.rs`, `src/lib.rs` |
| M03-03 (#17) | Wire the handler to the router | M03 | feature | P0 | M02-03, M03-02 | `src/main.rs`, `src/lib.rs` |
| M03-04 (#18) | Add graceful shutdown and process tests | M03 | test | P1 | M03-03 | `src/main.rs`, `tests/forwarding_integration.rs` |
| M04-01 (#19) | Create one shared Reqwest client | M04 | feature | P0 | M00-01 | `src/forwarding.rs` |
| M04-02 (#20) | Build origin-only upstream URI | M04 | feature | P0 | M01-04 | `src/forwarding.rs` |
| M04-03 (#21) | Filter request and response headers, append `Via` | M04 | feature | P0 | M04-02 | `src/forwarding.rs` |
| M04-04 (#22) | Stream the request body | M04 | feature | P0 | M03-03, M04-02 | `src/forwarding.rs` |
| M04-05 (#23) | Execute upstream request with 10s header deadline | M04 | feature | P0 | M04-01, M04-02, M04-03, M04-04 | `src/forwarding.rs` |
| M04-06 (#24) | Stream the response body | M04 | feature | P0 | M04-05 | `src/forwarding.rs` |
| M04-07 (#25) | Add two-backend integration tests | M04 | test | P0 | M04-06, M03-03 | `tests/forwarding_integration.rs` |
| M05-01 (#26) | Define error taxonomy and JSON body | M05 | feature | P0 | M00-01 | `src/error.rs` |
| M05-02 (#27) | Map statuses and codes | M05 | feature | P0 | M05-01, M02-03, M04-05 | `src/error.rs`, `src/forwarding.rs` |
| M05-03 (#28) | Add structured logs and redaction tests | M05 | test | P1 | M05-01, M03-03, M04-05 | `src/main.rs`, `src/forwarding.rs`, `tests/forwarding_integration.rs` |
| M06-01 (#29) | Add chunked, large-body, and early-chunk tests | M06 | test | P1 | M04-06, M04-07 | `tests/forwarding_integration.rs` |
| M06-02 (#30) | Add stream-failure and cancellation tests | M06 | test | P1 | M04-06 | `tests/forwarding_integration.rs` |
| M06-03 (#31) | Run full quality gate and clean-checkout smoke test | M06 | chore | P0 | All implementation issues | CI, `tests/` |
| M06-04 (#32) | Review dependencies/licenses and finalize release docs | M06 | docs | P1 | M06-03 | `deny.toml`, `README.md`, `CHANGELOG.md` |

---

## 3. Tracking issues

Each module has one tracking issue that links its task issues and states the exit gate.

| ID | Title | Module | Labels |
|---|---|---|---|
| TRACK-M00 (#33) | Tracking: M00 — Foundation | M00 | `tracking`, `module:m00`, `area:foundation` |
| TRACK-M01 (#34) | Tracking: M01 — Configuration | M01 | `tracking`, `module:m01`, `area:config` |
| TRACK-M02 (#35) | Tracking: M02 — Routing | M02 | `tracking`, `module:m02`, `area:routing` |
| TRACK-M03 (#36) | Tracking: M03 — Server | M03 | `tracking`, `module:m03`, `area:server` |
| TRACK-M04 (#37) | Tracking: M04 — Forwarding | M04 | `tracking`, `module:m04`, `area:forwarding` |
| TRACK-M05 (#38) | Tracking: M05 — Errors and Observability | M05 | `tracking`, `module:m05`, `area:errors` |
| TRACK-M06 (#39) | Tracking: M06 — Verification and Release | M06 | `tracking`, `module:m06`, `area:release` |

---

## 4. Sequencing

### Wave 1 — Foundation

`M00-01` → `M00-02` → `M00-03`

No gateway code starts until the crate builds and the quality commands exist.

### Wave 2 — Pure logic

`M01-02` → `M01-03` → `M01-04` → `M01-05`

`M02-01` → `M02-02` → `M02-03` → `M02-04`

Configuration and routing are pure and can proceed in parallel after `M00-01`.

### Wave 3 — Server shell

`M03-01` → `M03-02` → `M03-03` → `M03-04`

The listener returns a placeholder response until `M04` lands. Do not add an admin or health endpoint.

### Wave 4 — Forwarding

`M04-01` → `M04-02` → `M04-03` → `M04-04` → `M04-05` → `M04-06` → `M04-07`

This is the critical path. `M04-05` is the highest-risk issue because it combines body streaming, Reqwest, and the response-header deadline.

### Wave 5 — Errors and observability

`M05-01` → `M05-02` → `M05-03`

Error mapping can start after `M05-01`; log assertions need the handler and forwarding paths.

### Wave 6 — Verification and release

`M06-01` → `M06-02` → `M06-03` → `M06-04`

No release statement until `M06-03` passes from a clean checkout.

---

## 5. Labels

The label taxonomy, colors, and milestones are defined in [`GITHUB.md`](GITHUB.md). Every task issue receives:

- one `module:mNN` label;
- one `type:*` label;
- one `priority:*` label;
- one or more `area:*` labels.

Tracking issues additionally receive `tracking`.

---

## 6. Issue body template

Every issue body contains these sections. `issues.json` supplies the values.

```markdown
## Context
Why this work exists and which module it belongs to.

## Scope
### In
- What this issue implements.

### Out
- What is deliberately excluded.

## Files
- Paths expected to change.

## Implementation notes
- Constraints, traps, and decisions.

## Acceptance criteria
- [ ] Observable, testable outcomes.

## Tests
- Unit, integration, or manual tests required.

## Dependencies
- Blocked by: #N or "none".
- Blocks: #N or "none".

## Definition of Done
- [ ] Acceptance criteria met.
- [ ] Tests added or updated and passing.
- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --all-targets --all-features -- -D warnings` passes.
- [ ] `cargo test --all-features` passes.
- [ ] No scope creep; v0.0.1 exclusions respected.
- [ ] Documentation updated if behavior or configuration changed.

## References
- Specification paths.
```

---

## 7. Definition of Ready

An issue may move to `In Progress` only when:

- its dependencies are closed;
- the files and interfaces are identified;
- the acceptance criteria are testable;
- the specification reference is linked;
- no unresolved contract ambiguity remains.

If an ambiguity appears, stop and record it in the issue rather than inventing behavior.

---

## 8. Definition of Done

An issue is closed only when:

- the acceptance criteria are met and demonstrated;
- the required tests exist and pass;
- the full quality gate passes locally or in CI;
- no unrelated files changed;
- the specification and module map remain accurate;
- the task report is posted in the issue.

---

## 9. Mapping to the specification task board

| Spec task | Issue |
|---|---|
| T001 | M00-01 (#3) |
| T002 | M00-01 (#3) |
| T003 | M00-03 (#5) |
| T004 | M00-02 (#4), M00-03 (#5) |
| T005 | M00-03 (#5), M01-05 (#10) |
| T010 | M01-01 (#6) |
| T011 | M01-02 (#7) |
| T012 | M01-03 (#8) |
| T013 | M01-04 (#9) |
| T014 | M01-04 (#9) |
| T015 | M01-05 (#10) |
| T020 | M02-01 (#11) |
| T021 | M02-02 (#12) |
| T022 | M02-03 (#13) |
| T023 | M02-03 (#13) |
| T024 | M02-04 (#14) |
| T030 | M03-02 (#16) |
| T031 | M03-01 (#15) |
| T032 | M03-03 (#17) |
| T033 | M03-04 (#18) |
| T040 | M04-01 (#19) |
| T041 | M04-02 (#20) |
| T042 | M04-03 (#21) |
| T043 | M04-04 (#22), M04-05 (#23) |
| T044 | M04-04 (#22) |
| T045 | M04-05 (#23) |
| T046 | M04-03 (#21) |
| T047 | M04-06 (#24) |
| T048 | M04-07 (#25) |
| T050 | M05-01 (#26) |
| T051 | M05-02 (#27) |
| T052 | M05-02 (#27) |
| T053 | M05-02 (#27), M04-05 (#23) |
| T054 | M05-03 (#28) |
| T055 | M05-03 (#28) |
| T060 | M06-01 (#29) |
| T061 | M06-02 (#30) |
| T062 | M06-02 (#30) |
| T063 | M06-03 (#31) |
| T064 | M06-04 (#32) |
| T065 | M06-04 (#32) |
| T066 | M06-03 (#31) |
