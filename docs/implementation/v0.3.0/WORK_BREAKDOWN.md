# Work Breakdown — CONNDUIT v0.3.0

**Status:** Implementation baseline
**Scope:** v0.3.0 only. Later releases are listed in [ADR-0021](../../architecture/adr/0021-milestone-structure-to-1.0.md) and are out of scope here.
**Theme:** Static redundancy — two or more backends behind one upstream.
**Milestone structure:** [ADR-0021](../../architecture/adr/0021-milestone-structure-to-1.0.md)
**Specification:** `versions/connduit-v0.1.0-engineering-pack/DESIGN.md` (normative), `versions/connduit-v0.2.0-engineering-pack/VERSION_SCOPE.md:32` (what deferred)

Every work package is a tracked GitHub issue. IDs are stable and are used in branch names, commit messages, and pull requests.

---

## 0. The constraint that shapes this plan

Root `DESIGN.md:87-92`:

> "Beyond the v0.2.0 pack — HTTP/2, authentication, general retries, multiple targets, health checks, reload, metrics export — is not specified. Do not infer it."

`CLAUDE.md` makes that binding. So for every feature below, the first work package is a **decision**, not code. Where this document states behaviour that the design does not specify, it is marked **[DECISION]** and names the question. Nothing marked `[DECISION]` may be implemented until it is answered and recorded in an ADR.

This is why v0.3.0 is scoped to multiple targets rather than to all six deferred features: multiple targets is the only one whose schema the design already shaped (DESIGN:546-555), so it carries the fewest open decisions.

---

## 1. Modules

| Module | Name | Exit gate |
|---|---|---|
| M00 | Decisions and ADRs | Every `[DECISION]` in this document is answered and recorded; no implementation issue is open against an unanswered decision. |
| M01 | Snapshot handle | `AppState` holds only shared handles; a request captures its configuration once; a benchmark or allocation count shows the per-request route-table copy is gone; no behaviour changes. |
| M02 | Multiple targets | A configuration with two targets under one upstream validates; `ValidatedUpstream` carries a target list; the breaking library change is in the changelog. |
| M03 | Round-robin selection | Requests to one upstream reach both targets in rotation; the chosen target is in the access log and not in the counters; no eligible target answers `503` with its own outcome. |
| M04 | Slow-client protection | A client that reads slower than the configured floor is cut with its own outcome; a client stalled while the gateway owes it nothing is not; off by default. |
| M05 | Carried-forward work | Every item in section 5 is either closed or has a milestone. Nothing from the 0.2.x backlog is lost. |
| M06 | Verification and release | The v0.3.0 gates in section 6 pass with recorded evidence. |

---

## 2. M00 — Decisions and ADRs

No code in M01-M04 starts before the decision it depends on is recorded.

| ID | Decision | Blocks | Status |
|---|---|---|---|
| D01 | Milestone structure through 1.0 | every issue's milestone | **Answered** — ADR-0021 |
| D02 | Reload trigger on Windows | M05 (0.5.0 work) | **Answered** — named pipe with an ACL. See D02a |
| D03 | Upstream mutual TLS placement | nothing | **Answered** — backlog, no milestone |
| D04 | Rewrite producing a leading `//` | #329 | **Answered** — `400` (#337) |
| D05 | Status for a framing refusal | #359 | **Answered** — `400` for all (ADR-0020) |
| **D02a** | **[DECISION]** tokio exposes no safe way to set a named-pipe ACL: `create_with_security_attributes_raw` is `pub unsafe fn` and this crate sets `unsafe_code = "forbid"`. Options: (a) an `unsafe` block with an ADR, a `// SAFETY:` proof, tests and Miri per `SECURITY.md` 4.10, plus relaxing the lint; (b) a dependency that builds the security descriptor safely, with an ADR and supply-chain review; (c) the default DACL plus `first_pipe_instance(true)` and `reject_remote_clients(true)`, with the trust model documented — **note this is not equivalent to POSIX `0600`** and must not be described as such | 0.5.0 reload | **Open** |
| D06 | Cross-target fail-over | M03 | **Answered** — **connect failures only**, keeping the existing bodyless-and-idempotent restriction. This is exactly what DESIGN:277-279 permits ("target selection, connection, request-header send, and response-header acquisition"), so no design divergence and no ADR of divergence is needed; M03-04 records the choice. A target that accepts the connection and then misbehaves is **not** retried — a TTFB timeout means the upstream may already have acted. `is_retryable_stale` (`src/lib.rs:1073`) is extended to connect failures only |
| D07 | Target identity | M02, M03 | **Answered** — **the target URL is the stable key**, and duplicate target URLs within one upstream are rejected (four analogous duplicate checks already exist: listener name, upstream id, route id, route path). No new required field. Consistent with DESIGN:704, which already puts the target URL in the reload fingerprint, so a URL change resets that target's state — exactly what DESIGN:701 says a stable-ID change should do. An optional display name, which DESIGN:700 says must *not* reset state, stays out of scope |
| **D08** | **[DECISION]** Rotation cursor: one `AtomicUsize` per upstream (strict rotation, shared-cache contention) or per connection (cheaper, weaker fairness)? Design silent | M03 | **Open** |
| D09 | Client pooling | M02 | **Answered** — **one client per distinct TLS configuration within an upstream.** Targets whose trust settings match share a client; a differing `ca_file` gets its own. Required for correctness: `ca_file` is a `TargetConfig` field documented "trusted for this target" (`src/config/mod.rs:158`) while `upstream_for` keys on upstream id (`src/lib.rs:144`), so a single per-upstream client would silently apply the wrong trust roots. In the common case where targets share a CA this is still one client, which saves memory — **not** descriptors: measured, an extra client costs zero descriptors and about 33 KiB, and the same targets under traffic hold the same connections under either keying (#412, `docs/engineering/TARGET_RESOURCE_COST.md`) |
| D10 | `ValidatedUpstream` reshape | M02 | **Answered** — **reshape to `targets: Vec<ValidatedTarget>` and accept the breaking library change**, with a `CHANGELOG.md` note. Permitted pre-1.0; ADR-0021 makes the public API a commitment at 1.0, so the window closes then. Measured blast radius: **19 integration test files** construct `ValidatedUpstream` as a struct literal (not "roughly fifteen" as first estimated). No facade and no parallel representation — two shapes of the same thing can disagree |
| **D11** | **[DECISION]** No-eligible-target `503`: a new `no_target` outcome, and what `Retry-After` value? DESIGN:781-782 allows `Retry-After` but names no value | M03 | **Open** |
| **D12** | **[DECISION]** Slow-client protection: what is measured (bytes per second over what window, which direction, after what grace period), is it off by default, and are per-route overrides in scope? The design names the feature (DESIGN:988) and specifies no parameter | M04 | **Open** |
| **D13** | **[DECISION]** #322 — an expired `read_idle` on a request body answers `400` with outcome `client_abort`. Should it be `408` with its own outcome, or is `400` intended and the runbook corrected? Needed before M04 so the two do not contradict | M04 | **Open** |
| **D14** | **[DECISION]** #333 — the write deadline must move below TLS so only bytes the socket accepted count as progress. It then shares a wrapper with the read gate and the shutdown linger. Needed before M04 for the same reason | M04 | **Open** |

---

## 3. Task issues

### M01 — Snapshot handle

Behaviour-neutral. Ships alone, before any feature, because it touches the security-sensitive request path and is only reviewable while it changes nothing.

| ID | Title | Type | Depends on | Files |
|---|---|---|---|---|
| M01-01 | Make `AppState` hold only shared handles | refactor | — | `src/lib.rs` |
| M01-02 | Capture the configuration snapshot once per request | refactor | M01-01 | `src/lib.rs` |
| M01-03 | Correct the `AppState` cloning doc comment | docs | M01-01 | `src/lib.rs:56` |

**Why.** `AppState` derives `Clone` and holds `routes: routing::RouteTable` (an owned `Vec<Route>`, each `Route` owning `String`s and a `Vec<Method>`) and `upstream_overrides: HashMap<String, Upstream>` (owned). Axum clones the state once in `Handler::call` and again in the `State` extractor, so **every request deep-copies the route table and the override map**. The doc comment at `src/lib.rs:56` says cloning is cheap because "the route table holds no request state" — true about state, irrelevant to allocation.

M01-03 exists because the comment is wrong either way, and a wrong comment about a hot path is how the next reader stays wrong.

This refactor is also the prerequisite for 0.5.0: DESIGN:190 requires a request to capture its snapshot once by `Arc` for its whole lifetime, and DESIGN:745 requires a live generation count, which cannot be counted honestly while every request clones.

### M02 — Multiple targets

| ID | Title | Type | Depends on | Files |
|---|---|---|---|---|
| M02-01 | Accept more than one target per upstream | feature | D07, D10 | `src/config/validation.rs` |
| M02-02 | Reshape `ValidatedUpstream` to carry a target list | feature | M02-01 | `src/config/validation.rs`, ~15 test files |
| M02-03 | Key upstream clients per target | feature | D09, M02-02 | `src/forwarding.rs`, `src/lib.rs` |
| M02-04 | Resolve the upstream index at snapshot build time | refactor | M01-02, M02-02 | `src/lib.rs:1114` |
| M02-05 | Record the file-descriptor cost of N targets | docs | M02-03 | `src/config/budget.rs`, config reference |

**No schema version bump.** DESIGN:546-555 made targets objects in v0.1 deliberately "to avoid a breaking schema change". `src/config/mod.rs:146` already parses `targets: Vec<TargetConfig>`; `src/config/validation.rs:592` rejects any count but one and lines 646-667 flatten `targets[0]`. So this is a validation rule and a type reshape, not a migration.

M02-04 exists because `forward` currently finds the upstream by linear scan over `config.upstreams` on every request and treats a miss as `500`.

### M03 — Round-robin selection

| ID | Title | Type | Depends on | Files |
|---|---|---|---|---|
| M03-01 | Round-robin target selection | feature | D08, M02-02 | `src/lib.rs`, new selection module |
| M03-02 | Answer `503` when no target is eligible | feature | D11 | `src/lib.rs`, `src/errors/mod.rs`, `src/telemetry/counters.rs` |
| M03-03 | Add the chosen target to the access log | feature | M03-01 | `src/telemetry/access.rs` |
| M03-04 | Decide and record cross-target fail-over | ADR | D06 | `docs/architecture/adr/` |
| M03-05 | Document that a dead target keeps its share until 0.4.0 | docs | M03-01 | config reference, `CHANGELOG.md` |

**Constraints from the design, not to be "improved" on:**
- The chosen target goes in the **access log** (DESIGN:899) and **not** in the counters — DESIGN:885 restricts counter labels to route ID, upstream ID, and status class. Cardinality stays bounded by construction.
- Selection must not be influenced by request data (DESIGN:811). The only input is the route's upstream id.
- A per-upstream cap does **not** isolate individual targets (DESIGN:529-531). `src/capacity.rs` stays keyed by upstream id. Per-target limits are 0.7.0.
- Plain round-robin only. Power-of-two-choices and weights are 0.7.0 (DESIGN:1005-1006).

M03-05 is required for honesty: without the health machine, a dead target still receives one request in N. That is a documented limitation of 0.3.0, not a defect.

### M04 — Slow-client protection

| ID | Title | Type | Depends on | Files |
|---|---|---|---|---|
| M04-01 | Settle the `read_idle` expiry status (#322) | ADR | D13 | `docs/architecture/adr/`, `docs/operations/RUNBOOK.md` |
| M04-02 | Move the write deadline below TLS (#333) | fix | D14 | `src/idle.rs` |
| M04-03 | Minimum-throughput protection, opt-in | feature | D12, M04-02 | `src/idle.rs`, `src/telemetry/counters.rs` |
| M04-04 | Un-ignore the #333 regression test | test | M04-02 | existing `#[ignore]`d test |

**Order matters.** #333 lands before M04-03: the write deadline currently clears whenever `poll_write` returns `Ready`, and `tokio-rustls` returns `Ready` once plaintext is buffered, so a throughput measure built on top of it would measure bytes TLS accepted rather than bytes the socket took.

**The trap.** The measurement predicate must match `ReadIdleGate::is_suspended` (`src/idle.rs:97`). A client owes nothing while the gateway waits for a capacity slot or an upstream connection; #308 exists because that distinction was wrong before. A naive bytes-per-second measure that runs during suspended periods reintroduces it.

M04-04 is listed separately because the regression test for #333 **already ships `#[ignore]`d** carrying the issue number. It is the acceptance test, and it would otherwise be forgotten.

### M05 — Carried-forward work

See section 5. Each item is an issue with a milestone, or is closed.

### M06 — Verification and release

| ID | Title | Type | Depends on | Files |
|---|---|---|---|---|
| M06-01 | Mutation pass over `src/config/validation.rs` | test | — | `tests/` |
| M06-02 | Mutation pass over each new module | test | M03, M04 | `tests/` |
| M06-03 | Throughput and memory run against the 0.2.1 baseline | test | M01, M03 | `examples/delivery-platform` |
| M06-04 | Release checklist with evidence | release | all | `docs/operations/` |

---

## 4. Verification standard

Per work package, from #360 and `docs/engineering/TESTING_STRATEGY.md`:

1. A behavioural test in `tests/` that **fails before the change**, with that evidence in the pull request. Not a test that merely passes afterwards.
2. A mutation pass over each new or materially changed module, with survivors triaged in the pull request as real gap, unkillable, or trivial. Method and running tally in #349.
3. For anything touching capacity, deadlines, or memory: a run of `examples/delivery-platform` with throughput and memory figures against the section 8.1 baseline.
4. `CHANGELOG.md` and the configuration reference updated in the **same** pull request as the behaviour.
5. Security-sensitive source — connection handling and deadlines, TLS, routing and normalization, request framing, header policy — waits 24 hours between the pull request opening and its merge (`SECURITY.md` 4.11). M01, M03, and M04 are all in that set.

**The standard that found the most:** every one of the seven real gaps the mutation campaign has found was a return value nothing asserted, on a line coverage reported as exercised. Not one was a missing branch. Coverage percentage is not the discriminator.

---

## 5. Carried-forward register — nothing is lost

Everything outstanding at 0.2.1, with its destination. Items marked **untracked** had no issue before this plan.

### Open issues

| # | What | Destination |
|---|---|---|
| #322 | `read_idle` expiry answers `400`/`client_abort`; should it be `408`? | 0.3.0, D13 / M04-01 |
| #323 | Limit connections per client address | 0.6.0 (access control), needs a design note |
| #324 | Fail fast for an upstream refusing connections | 0.4.0, absorbed as the first slice of the health machine |
| #329 | `strip_prefix` can produce a `//` target | **closing** with #337 |
| #330 | Items 2 and 3: malformed first chunk gets no `502`; `Host: localhost:99999` accepted | 0.3.0, M05 |
| #333 | `write_idle` takes two periods over TLS | 0.3.0, D14 / M04-02 |
| #349 | Mutation and coverage campaign | 0.3.0, M06-01 |
| #350 | Unused `Connected` impls, stale doc comment | 0.3.0, M05 — API decision |
| #354 | Mutation-run failure modes documented | **verify and close** — #355 implemented all three bullets but said `Refs` not `Closes` |
| #358 | `client()`/`with_header_timeout` have no production caller | answered: the unreachable items are removed, the test-only ones documented. `Connected` impls (#350) still open |
| #359 | Status for an unsupported transfer coding | **closed** by ADR-0020 |
| #360 | v0.3.0 plan and its three decisions | **closing** — superseded by this document and ADR-0021 |
| #363 | Framing refusals: connection lifecycle and which layer answers | 0.3.0, M05 |
| #364 | Empty `Transfer-Encoding` list element (RFC 9110 5.6.1) | 0.3.0, M05 |
| #188, #189 | Trusted publishing for npm and crates.io | 0.8.0 (operations); both blocked on manual registry configuration |

### Untracked items — these would have been lost

| What | Where it lives today | Destination |
|---|---|---|
| **GHSA-rjmc-4vp8-37w5** — draft advisory. Client-address headers other than `X-Forwarded-For` (`X-Real-IP`, `True-Client-IP`, `X-Client-IP`, `X-Forwarded-Port`, `X-Forwarded-Server`, `Via`) pass through from untrusted clients. Needs a maintainer decision: vulnerability or documented limitation, and which names are stripped | a draft security advisory, no issue | **new issue, 0.3.0** — it is a header-policy decision and header policy is already in scope |
| **npm `0.1.0` deprecation not done** | `docs/operations/RELEASE_CHECKLIST.md:147` | **new issue, 0.8.0** |
| **Reopen the `time` / GHSA-r6v5-fh4h-64xc dismissal when the MSRV rises above 1.85** | a Dependabot dismissal comment | **new issue, no milestone** — conditional |
| **`src/config/validation.rs` mutation pass, 123 mutants, never run** | a comment on #349 | 0.3.0, M06-01 |
| **The `#[ignore]`d #333 regression test already in the tree** | a comment on #333 | 0.3.0, M04-04 |
| **Upstream mutual TLS belongs to no release** | #360 Problem 1 | backlog, no milestone (D03) |
| **Design `v0.3` access control and `v0.4` traffic management had no repository milestone** | nowhere | 0.6.0 and 0.7.0 (ADR-0021) |
| **ADR index omitted 0005-0013; there is no ADR-0009** | `docs/architecture/adr/README.md` | **fixed in this change** |
| **`connduit validate` does not flush the log queue** — `main.rs:69-78` returns without `finish()`. Tested: the line still reached stderr, so this is a latent race, not an observable defect | nowhere | **new issue, 0.3.0, low priority** |
| **Dead public surface:** `listener::DEFAULT_MAX_CONNECTIONS`, `serve_limited`, `tls::client_config()`, `AppState::client()` | nowhere | removed, #358. `Upstream::retries()` was **not** dead -- `tests/retry_tests.rs` asserts on it -- and is documented instead |
| **The design's 4-second upstream pool idle default was never implemented** — `build_client_with_roots` leaves reqwest's 90-second default, so a pooled connection can outlive a DNS change | DESIGN:571 vs `src/forwarding.rs:243` | **new issue, 0.4.0** — it belongs with DNS policy |

---

## 6. Release gates for v0.3.0

- [ ] Every `[DECISION]` in section 2 answered and recorded in an ADR.
- [ ] `AppState` holds only shared handles; no per-request route-table copy.
- [ ] Two targets under one upstream validate, and requests reach both in rotation.
- [ ] No eligible target answers `503` with its own outcome and a documented `Retry-After`.
- [ ] The chosen target appears in the access log and in no counter label.
- [ ] Slow-client protection cuts a client below the floor and spares one the gateway owes nothing to; off by default.
- [ ] #333 fixed and its `#[ignore]`d test passing without the attribute.
- [ ] A mutation pass over `src/config/validation.rs` and over every new module, survivors triaged.
- [ ] Throughput and memory against the 0.2.1 baseline, recorded.
- [ ] Every item in section 5 closed or carrying a milestone.
- [ ] `CHANGELOG.md` records the `ValidatedUpstream` breaking library change.
