# Work Breakdown — CONNDUIT v0.1.0

**Status:** Implementation baseline (proposed)
**Scope:** v0.1.0 only
**Module map:** [`MODULE_MAP.md`](MODULE_MAP.md)
**Specification:** [`versions/connduit-v0.1.0-engineering-pack/`](../../../versions/connduit-v0.1.0-engineering-pack/)

This document assigns every v0.1.0 work package to a tracked GitHub issue. The issue IDs are stable and are used in branch names, commit messages, and pull requests.

44 task issues across 8 milestones.

---

## 1. Milestones

| Milestone | Name | Exit gate |
|---|---|---|
| M00 | Design freeze and spikes | Owner decisions recorded; each spike has a written behaviour table backed by a passing test or a documented negative result. |
| M01 | Foundation and restructure | fmt, check, clippy, test, docs, deny and audit pass; connduit validate works; JSON logs emit. |
| M02 | Harness and listener | Integration tests run against the harness; bind failure, connection limits and drain are tested. |
| M03 | Config, normalization, routing | Every validation rule has a failing fixture; normalization property and fuzz tests pass; routing table passes. |
| M04 | Proxy vertical slice | End-to-end test proves routing, header policy, request ID, streaming both ways, and mid-stream truncation. |
| M05 | Timeouts, capacity, cancellation, retry | Timeout, capacity, permit-release and retry tests pass using paused time; no test sleeps. |
| M06 | Operations | livez and readyz behave during drain; logs carry required fields and no secrets; counters are bounded. |
| M07 | Packaging and release | Clean installs work on every declared target; versions match; checksums and provenance attached. |

---

## 2. Task issues

### M00 — Design freeze and spikes

Resolve the pack's internal conflicts and produce evidence for the risky mechanisms before implementation.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M00-01 | Resolve the pack's scope conflicts and record the decisions | chore | P0 | — | `versions/connduit-v0.1.0-engineering-pack/VERSION_SCOPE.md`, `versions/connduit-v0.1.0-engineering-pack/IMPLEMENTATION_PLAN.md`, `versions/connduit-v0.1.0-engineering-pack/RELEASE_CHECKLIST.md`, `docs/implementation/v0.1.0/MODULE_MAP.md` |
| M00-02 | Spike S1: client pooling, per-host limits, stale reuse, cancellation | chore | P0 | M00-01 | `docs/architecture/spikes/S1-http-client.md` |
| M00-03 | Spike S2: I/O-level read-idle and write-idle enforcement | chore | P0 | M00-01 | `docs/architecture/spikes/S2-idle-deadlines.md` |
| M00-04 | Spike S3: router and policy composition precedence | chore | P1 | M00-01 | `docs/architecture/spikes/S3-routing-precedence.md` |
| M00-05 | Spike S4: TOML diagnostic quality versus YAML | chore | P1 | M00-01 | `docs/architecture/spikes/S4-config-diagnostics.md` |
| M00-06 | Spike S5: semaphore resize and cancellation semantics | chore | P1 | M00-01 | `docs/architecture/spikes/S5-permits.md` |
| M00-07 | Spike S7: npm shim signals, exit codes, and --ignore-scripts | chore | P2 | M00-01 | `docs/architecture/spikes/S7-npm-shim.md` |

### M01 — Foundation and restructure

Move to the design's module layout, add the CLI surface, and make telemetry and CI ready for the new targets.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M01-01 | Restructure to the design module layout without behaviour change | refactor | P0 | M00-01 | `src/`, `docs/implementation/v0.1.0/MODULE_MAP.md` |
| M01-02 | Dependency decisions and ADRs for property testing, fuzzing, and JSON logs | chore | P0 | M01-01 | `Cargo.toml`, `deny.toml`, `docs/architecture/adr/` |
| M01-03 | Add the validate subcommand and stable exit codes | feature | P0 | M01-01 | `src/cli/`, `src/main.rs` |
| M01-04 | Emit JSON logs through a bounded non-blocking writer | feature | P0 | M01-02 | `src/telemetry/`, `src/main.rs` |
| M01-05 | Extend CI to the Tier 1 targets and fuzz build | chore | P1 | M01-02 | `.github/workflows/ci.yml`, `.github/workflows/release.yml` |

### M02 — Harness and listener

A deterministic mock upstream and a listener that accepts within limits and shuts down predictably.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M02-01 | Build the deterministic mock-upstream harness | feature | P0 | M00-03, M01-01 | `tests/support/`, `tests/integration/` |
| M02-02 | Accept connections within the configured connection limit | feature | P0 | M02-01 | `src/listener/` |
| M02-03 | Enforce client header and framing limits | feature | P0 | M02-02 | `src/request/` |
| M02-04 | Graceful shutdown with bounded draining | feature | P0 | M02-02 | `src/listener/`, `src/runtime/` |

### M03 — Config, normalization, routing

Strict v0.1 configuration, one path normalization, and exact or prefix routing with rewrite.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M03-01 | Implement the v0.1 configuration model | feature | P0 | M00-01, M01-01 | `src/config/` |
| M03-02 | Validate the v0.1 configuration with field-level diagnostics | feature | P0 | M03-01 | `src/config/` |
| M03-03 | Normalize the path exactly once | feature | P0 | M03-02, M00-04 | `src/routing/` |
| M03-04 | Match exact and prefix routes and decide methods | feature | P0 | M03-03 | `src/routing/` |
| M03-05 | Implement strip_prefix rewriting | feature | P1 | M03-04 | `src/routing/` |
| M03-06 | Add property and fuzz targets for config, paths, and routing | test | P0 | M03-02, M03-03, M01-02 | `tests/property/`, `fuzz/` |

### M04 — Proxy vertical slice

One real request routed to one backend with the documented header contract and streamed bodies.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M04-01 | Build the request context and generate request IDs | feature | P0 | M02-03, M03-04 | `src/request/`, `src/proxy/` |
| M04-02 | Apply the header contract and Host policy | feature | P0 | M04-01 | `src/proxy/` |
| M04-03 | Execute against a resolved upstream target | feature | P0 | M04-02, M00-02 | `src/upstream/` |
| M04-04 | Stream the request body upstream | feature | P0 | M04-03 | `src/proxy/` |
| M04-05 | Stream the response and truncate on mid-stream failure | feature | P0 | M04-04 | `src/proxy/` |
| M04-06 | Extend the error taxonomy for 413, 501, and 503 | feature | P0 | M04-05 | `src/errors/` |

### M05 — Timeouts, capacity, cancellation, retry

Deadlines at the I/O layer, bounded permits, safe cancellation, and the single documented retry.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M05-01 | Enforce split client-header, connect, and TTFB deadlines | feature | P0 | M04-03 | `src/proxy/`, `src/upstream/` |
| M05-02 | Enforce read-idle and write-idle at the I/O layer | feature | P0 | M00-03, M05-01 | `src/proxy/` |
| M05-03 | Bound global and per-upstream in-flight requests | feature | P0 | M00-06, M04-03 | `src/limits/` |
| M05-04 | Enforce the request body cap | feature | P0 | M05-03 | `src/limits/`, `src/proxy/` |
| M05-05 | Prove permits are released on cancellation | test | P0 | M05-03 | `tests/integration/` |
| M05-06 | Implement the single stale-connection retry | feature | P1 | M00-02, M04-03 | `src/upstream/` |

### M06 — Operations

Admin endpoints, bounded counters, redacted logs, readiness and draining.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M06-01 | Serve the admin listener with livez and readyz | feature | P0 | M02-04, M03-02 | `src/admin/` |
| M06-02 | Add bounded counters for requests, errors, retries, and capacity | feature | P1 | M06-01 | `src/telemetry/` |
| M06-03 | Assert the log field contract and redaction | test | P0 | M01-04, M04-01 | `tests/security/` |
| M06-04 | Document operations: runbook, endpoints, and drain behaviour | docs | P1 | M06-01, M06-02 | `docs/operations/` |
| M06-05 | Confirm the admin listener cannot be exposed publicly by accident | chore | P1 | M06-01 | `src/admin/`, `docs/security/` |

### M07 — Packaging and release

Container image, Tier 1 binaries, npm developer channel, and the release evidence.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M07-01 | Build and smoke-test the container image | chore | P0 | M06-04 | `Dockerfile`, `.github/workflows/release.yml` |
| M07-02 | Publish Tier 1 binaries with checksums and provenance | chore | P0 | M01-05 | `.github/workflows/release.yml` |
| M07-03 | Publish the npm root launcher package | chore | P1 | M00-07, M07-02 | `npm/connduit/` |
| M07-04 | Publish the npm platform packages and selection logic | chore | P1 | M07-03 | `npm/platform/` |
| M07-05 | Finalise the support matrix, changelog, and release checklist | docs | P0 | M07-02, M07-04 | `README.md`, `CHANGELOG.md`, `docs/` |

---

## 3. Sequencing

Waves follow dependency order. A wave starts only when the previous wave's issues are merged.

| Wave | Issues | Why |
|---|---|---|
| 1 — Decisions | M00-01 | Nothing else is safe until D1–D6 are recorded. |
| 2 — Spikes | M00-02, M00-03, M00-04, M00-05, M00-06, M00-07 | Evidence for the risky mechanisms, before code depends on them. |
| 3 — Foundation | M01-01, M01-02, M01-03, M01-04, M01-05 | Layout, dependencies, CLI, telemetry, CI. |
| 4 — Harness and listener | M02-01, M02-02, M02-03, M02-04 | Real sockets and faults before routing work. |
| 5 — Contract | M03-01, M03-02, M03-03, M03-04, M03-05, M03-06 | Config, normalization, matching, rewrite, property/fuzz. |
| 6 — Vertical slice | M04-01, M04-02, M04-03, M04-04, M04-05, M04-06 | One real request through one backend. |
| 7 — Resilience | M05-01, M05-02, M05-03, M05-04, M05-05, M05-06 | Deadlines, capacity, cancellation, single retry. |
| 8 — Operations | M06-01, M06-02, M06-03, M06-04, M06-05 | Admin, counters, redaction, runbook. |
| 9 — Packaging | M07-01, M07-02, M07-03, M07-04, M07-05 | Image, binaries, npm, release evidence. |

Critical path: `M00-01 -> M01-01 -> M03-01 -> M03-03 -> M04-03 -> M04-05 -> M05-03 -> M07-02`.

---

## 4. Definition of Ready

An issue may move to `In Progress` only when:

- its dependencies are merged;
- the files and interfaces are identified;
- the acceptance criteria are testable;
- the specification reference is linked;
- no unresolved contract ambiguity remains.

If an ambiguity appears, stop and record it in the issue rather than inventing behaviour.

---

## 5. Definition of Done

An issue is closed only when:

- the acceptance criteria are met and demonstrated;
- the required tests exist and pass;
- `cargo fmt`, `clippy -D warnings`, `test`, `doc`, `deny`, and `audit` pass;
- no unrelated files changed;
- the specification and module map remain accurate;
- the task report is posted in the issue;
- the pull request merged with `Closes #N`.

---

## 6. Pack coverage

Every requirement in `VERSION_SCOPE.md` maps to at least one issue:

| Pack area | Issues |
|---|---|
| HTTP/1.1 plaintext client and upstream | M04-03, M04-04, M04-05 |
| One public listener | M02-02 |
| Deterministic routing, methods, normalization, strip | M03-03, M03-04, M03-05 |
| Static upstreams, one target | M03-01, M04-03 |
| DNS at connect time | M04-03 |
| Streaming with backpressure | M04-04, M04-05 |
| Split timeouts | M05-01, M05-02 |
| Limits, bounded resources, cancellation | M05-03, M05-04, M05-05 |
| Narrow stale-connection retry | M05-06 |
| Errors and request IDs | M04-01, M04-06 |
| JSON logs and counters | M01-04, M06-02, M06-03 |
| Admin listener | M06-01, M06-05 |
| TOML validation and `validate` | M03-01, M03-02, M01-03 |
| Graceful shutdown and draining | M02-04, M06-04 |
| Harness and property/fuzz tests | M02-01, M03-06 |
| Docker and release binaries | M07-01, M07-02 |
| npm developer channel | M07-03, M07-04, M00-07 |

---

## 7. Open decisions

Carried in **M00-01** and repeated in [`MODULE_MAP.md`](MODULE_MAP.md) §9:

| ID | Decision | Default if unanswered |
|---|---|---|
| D1 | Config schema version | bump to 2 |
| D2 | Windows support policy | ship best-effort, labelled unsupported |
| D3 | TLS spike S6 | remove |
| D4 | Metrics scope | counters only |
| D5 | Root `DESIGN.md` pointer | yes |
| D6 | `testkit` shape | `tests/support` module |

