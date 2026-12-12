# Roadmap

**Status:** Proposed. Dates are intentionally omitted; phases exit on evidence, not on a calendar.
**Owner:** Maintainer
**Released:** `v0.1.0` on 2026-12-02, `v0.2.0` on 2026-12-07, `v0.2.1` on 2026-12-08. The phases below record the gates that led to v0.1.0, and Phase 5 states what that release required. **Milestones from 0.3.0 to 1.0 are defined by [ADR-0021](docs/architecture/adr/0021-milestone-structure-to-1.0.md)**, which records why the repository's numbering diverges from the design pack's. The next milestone is `v0.3.0` (static redundancy); its work breakdown is [`docs/implementation/v0.3.0/WORK_BREAKDOWN.md`](docs/implementation/v0.3.0/WORK_BREAKDOWN.md).

The roadmap is a sequence of **risk-reduction gates**. A phase is complete only when its exit criteria are demonstrated and recorded. Features do not start while a blocking gate is open.

---

## Phase 0 — Bootstrap and specification restoration

**Goal:** Make the repository safe to implement in.

| Work item | Exit criterion |
|---|---|
| Restore `DESIGN.md` Baseline 1.1 | Normative spec reviewed, committed, and linked from README |
| Resolve Rust/Node manifest conflict | `Cargo.toml` is the only build manifest; Node scaffolding removed |
| Establish toolchain and CI | `fmt`, `clippy`, `test`, `deny`, `audit` run on every PR |
| Enable secret scanning | GitHub secret scanning and push protection are on |
| Ratify architecture and threat model | `ARCHITECTURE.md` and `THREAT_MODEL.md` reviewed |
| Define quality gates | `QUALITY_GATES.md` enforced in CI |
| Create test harness skeleton | A failing integration test can start a local upstream |
| Record initial ADRs | ADR-0001 through ADR-0004 accepted |

**Blocking:** No production code until the specification and manifest are resolved.

---

## Phase 1 — Deterministic routing

**Goal:** Correct, testable route selection with no silent fallthrough.

Scope:

- configuration parsing and validation for a route table;
- ordered path normalization, exactly once;
- exact match, then longest segment prefix;
- method selection with `405` and `Allow`;
- `404` for unknown routes;
- golden-table and property tests for normalization and determinism.

Exit criteria:

- [ ] All normalization cases in `DESIGN.md` are covered by table tests.
- [ ] Determinism property test passes over generated route tables.
- [ ] Method mismatch always returns `405` with a correct `Allow` header.
- [ ] No route decision depends on hash iteration order.
- [ ] Routing is pure and has no I/O.
- [ ] Fuzz target for path parsing runs clean for 24 hours.

---

## Phase 2 — Transparent forwarding

**Goal:** RFC-compliant request and response forwarding with bounded resources.

Scope:

- upstream connection establishment and pooling;
- request-line and header forwarding;
- hop-by-hop header handling;
- byte-exact query preservation;
- streaming request and response bodies;
- connect, header, idle, and TTFB timeouts;
- single retry on a stale reused connection for idempotent requests.

Exit criteria:

- [ ] Header matrix tests pass for hop-by-hop and `Connection` tokens.
- [ ] Query strings with reserved and percent-encoded characters are preserved byte-for-byte.
- [ ] Body streaming is verified with a payload larger than the buffer budget.
- [ ] Timeout tests use paused time and are deterministic.
- [ ] Retry behavior is proven with a fault-injecting upstream.
- [ ] No non-idempotent request is retried.

---

## Phase 3 — Resource governance and operability

**Goal:** Predictable behavior under saturation and clear operational signals.

Scope:

- file-descriptor and connection budgets;
- in-flight request limits and fail-fast `503`;
- graceful shutdown and draining;
- structured logs with redaction;
- bounded internal counters; no metrics endpoint or tracing export in v0.1.0 (ADR-0007);
- liveness and readiness endpoints;
- configuration validation and startup diagnostics.

Exit criteria:

- [ ] Saturation tests show bounded memory and fail-fast behavior.
- [ ] Graceful shutdown drains within the deadline and exits correctly.
- [ ] Logs contain no secrets, cookies, or authorization headers.
- [ ] Counters cover rate, errors, duration, saturation, and retries with bounded cardinality.
- [ ] A runbook exists for every alert.

---

## Phase 4 — Hardening

**Goal:** Survive adversarial input and realistic load.

Scope:

- fuzzing for request-line, headers, path, and configuration;
- request-smuggling regression suite;
- property tests for invariants;
- load, soak, and spike tests;
- benchmark baseline and regression gate;
- threat-model review and penetration test;
- dependency and supply-chain audit.

Exit criteria:

- [ ] Fuzz targets run for 72 hours with no crashes or leaks.
- [ ] Smuggling matrix passes (CL/TE conflicts, obfuscated headers, duplicate headers).
- [ ] p99 overhead and allocation budgets are recorded and met.
- [ ] A 24-hour soak shows stable memory and FD usage.
- [ ] No open High/Critical security findings.
- [ ] SBOM and signed artifacts are produced.

---

## Phase 5 — v0.1 release

**Goal:** A reproducible, supportable pre-release.

Exit criteria:

- [ ] All prior gates closed.
- [ ] `CHANGELOG.md` complete and reviewed.
- [ ] Migration and configuration reference published.
- [ ] Release checklist executed, including rollback rehearsal.
- [ ] Known limitations documented.
- [ ] Post-release verification plan agreed.

---

## Milestones after 0.2.x

The phases above are the v0.1.0 risk-reduction gates and are kept as the record of how that release was reached. Releases from 0.3.0 onward are grouped by [ADR-0021](docs/architecture/adr/0021-milestone-structure-to-1.0.md):

| Release | Theme |
|---|---|
| 0.3.0 | Static redundancy — multiple targets, round-robin, slow-client protection |
| 0.4.0 | Adaptive resilience — per-target health, DNS policy |
| 0.5.0 | Safe reload — state registry, reload, state continuity, old-generation monitoring |
| 0.6.0 | Access control — API keys, rate limiting, CORS, secret references, audit events |
| 0.7.0 | Traffic management — power-of-two-choices, weights, retry budgets, outlier ejection |
| 0.8.0 | Operations |
| 0.9.0 | Hardening and release candidate |
| 1.0.0 | Stable — the public API and configuration schema become compatibility commitments |

**"Static redundancy" is 0.3.0's milestone name, not a claim about its behaviour.** 0.3.0 spreads an upstream's load across its targets and checks nothing: a target that is down keeps its full share of the rotation, so with `N` targets and one down roughly `1/N` of that upstream's requests fail. Per-target health is 0.4.0. The limitation, and the one narrow fail-over that does exist ([ADR-0022](docs/architecture/adr/0022-cross-target-failover-on-connect.md)), are stated in [`docs/operations/CONFIG_VALIDATION.md`](docs/operations/CONFIG_VALIDATION.md).

Root [`DESIGN.md`](DESIGN.md) states that everything beyond the v0.2.0 pack is unspecified and must not be inferred. Each release above therefore begins with decisions recorded as ADRs, not with code; the open ones are listed in the work breakdown for the release in hand.

---

## Explicit non-goals for v0.1

- plugin ecosystem or middleware API;
- control plane or dynamic service discovery;
- authentication and authorization policy;
- rate limiting, caching, or billing;
- multi-tenant administration;
- Kubernetes operator;
- GUI or dashboard.

These are candidates for post-v0.1 ADRs, not implicit commitments.

---

## How the roadmap changes

- A phase can be reordered only by an accepted ADR.
- Scope is removed more readily than it is added. A phase that grows loses items to a later phase.
- Exit criteria are evidence-based. "Mostly done" is not done.
- The roadmap is reviewed at every release and after every incident.
