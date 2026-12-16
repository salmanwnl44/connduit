# Architecture Decision Records

An Architecture Decision Record (ADR) captures a decision that is expensive to reverse, the context that forced it, and its consequences. ADRs are the project's memory. Without them, the same debates recur and new contributors (including AI agents) optimize for the wrong constraints.

---

## 1. When an ADR is required

Write an ADR before implementation when the change:

- adds, removes, or replaces a dependency;
- changes a module boundary, dependency direction, or concurrency model;
- changes the public library API, configuration schema, or wire behavior;
- introduces `unsafe`, a new runtime, a background task, or a new network surface;
- changes a security control or trust boundary;
- creates a compatibility or migration obligation;
- chooses between two reasonable architectures with long-term cost.

If you are unsure, write one. A short ADR is cheaper than an unexplained decision.

---

## 2. Lifecycle

| Status | Meaning |
|---|---|
| `proposed` | Under discussion; not binding |
| `accepted` | Ratified; implementation may proceed |
| `rejected` | Considered and declined; kept for history |
| `deprecated` | No longer recommended, but not yet replaced |
| `superseded` | Replaced by a newer ADR; link to it |

Rules:

- ADRs are **immutable** once accepted. Correct the record with a new ADR, not by editing history.
- A superseding ADR must link to the one it replaces.
- A rejected ADR is still valuable; it prevents the same proposal from being re-litigated without new information.
- An ADR without a decision is a discussion document, not an ADR.

---

## 3. Numbering and naming

- Sequential, four digits: `0001`, `0002`, …
- File name: `NNNN-short-kebab-case-title.md`.
- Never reuse a number, even if an ADR is rejected.
- One decision per ADR. If you need "and" in the title, split it.

---

## 4. Format

Copy [`template.md`](template.md). Every ADR contains:

1. **Title and metadata** — number, status, date, deciders, supersedes/superseded by.
2. **Context** — the forces, constraints, and problem. Facts, not preferences.
3. **Decision** — the choice, stated in the active voice.
4. **Consequences** — positive, negative, and neutral outcomes; what becomes easier and harder.
5. **Alternatives considered** — at least one real alternative and why it was rejected.
6. **References** — issues, specs, benchmarks, prior art.

A good ADR can be read in five minutes and still explain the trade-off a year later.

---

## 5. Review

- ADRs are reviewed in a pull request like code.
- Dependency ADRs include license, maintenance, MSRV, binary-size, and security-surface analysis.
- Security ADRs include a threat-model impact statement.
- The maintainer accepts or rejects. For a solo project, apply the 24-hour cooling-off before accepting a high-risk ADR.
- An accepted ADR is linked from `ARCHITECTURE.md` or the relevant document.

---

## 6. Index

There is no ADR-0009. The number was skipped, never used, and is referenced nowhere; it is not a missing document.

| ADR | Title | Status | Date |
|---|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted | 2026-11-26 |
| [0002](0002-ai-assisted-development-governance.md) | Govern AI-assisted development | Accepted | 2026-11-26 |
| [0003](0003-specification-before-implementation.md) | Specification before implementation | Accepted | 2026-11-26 |
| [0004](0004-rust-toolchain-baseline.md) | Adopt Rust 2024 edition, MSRV 1.85, and a stable toolchain | Accepted | 2026-11-26 |
| [0030](0030-validation-warnings-travel-as-data.md) | Validation warnings travel as data beside the config, not as log lines | Accepted | 2026-12-16 |
| [0029](0029-the-pool-keeps-reqwests-idle-and-dns-staleness-is-unbounded.md) | The upstream pool keeps reqwest's 90-second idle, and DNS staleness is bounded by nothing | Accepted | 2026-12-16 |
| [0028](0028-no-eligible-target-is-its-own-outcome.md) | No eligible target is its own outcome, and its `Retry-After` is the failure window | Accepted | 2026-12-16 |
| [0027](0027-target-health-is-counted-passively.md) | Target health is counted passively, and a lone target fails fast rather than leaving rotation | Accepted | 2026-12-16 |
| [0026](0026-the-round-robin-cursor-is-one-atomic-per-upstream.md) | The round-robin cursor is one atomic per upstream | Accepted | 2026-12-16 |
| [0025](0025-the-throughput-floor-credits-socket-bytes.md) | The response throughput floor is credited by the socket byte counter, not by a completed flush | Accepted | 2026-12-13 |
| [0024](0024-socket-progress-clears-the-write-deadline.md) | A socket byte counter, read across the TLS layer, clears the write deadline | Accepted | 2026-12-11 |
| [0021](0021-milestone-structure-to-1.0.md) | Milestone structure from 0.3.0 to 1.0 | Accepted | 2026-12-10 |
| [0022](0022-cross-target-failover-on-connect.md) | Cross-target fail-over happens on connect failures only | Accepted | 2026-12-10 |
| [0023](0023-minimum-response-throughput.md) | Slow-client protection measures response throughput over a tumbling window | Accepted | 2026-12-10 |
| [0020](0020-framing-refusals-answer-400.md) | Every request-framing refusal answers `400`, not `501` | Accepted | 2026-12-10 |
| [0019](0019-tls-stack.md) | rustls with the aws-lc-rs provider is the TLS stack | Accepted | 2026-12-06 |
| [0018](0018-windows-tier-1.md) | Windows x64 is a Tier 1 target from v0.2.0 | Accepted | 2026-12-06 |
| [0017](0017-retry-only-idempotent-methods.md) | The stale-connection retry applies only to idempotent methods | Accepted | 2026-12-05 |
| [0016](0016-npm-latest-dist-tag.md) | Publish npm packages to the `latest` dist-tag before 1.0 | Accepted | 2026-12-05 |
| [0015](0015-preserve-content-length.md) | Forward a declared `Content-Length` when the body is relayed unchanged | Accepted | 2026-12-05 |
| [0014](0014-content-length-with-transfer-encoding.md) | `Content-Length` with `Transfer-Encoding` is resolved, not rejected | Accepted | 2026-12-05 |
| [0013](0013-sbom-generation.md) | Generate a CycloneDX SBOM with `cargo cyclonedx` | Accepted | 2026-12-03 |
| [0012](0012-stale-connection-retry.md) | The observable predicate for the single stale-connection retry | Accepted | 2026-12-02 |
| [0011](0011-futures-core-guarded-stream.md) | Use `futures-core` for a permit-holding response stream | Accepted | 2026-12-01 |
| [0010](0010-own-http1-connection-loop.md) | Own the HTTP/1 connection loop to enforce the client-header deadline | Accepted | 2026-12-01 |
| [0008](0008-v0.1-test-and-telemetry-dependencies.md) | v0.1.0 test and telemetry dependencies | Accepted | 2026-12-01 |
| [0007](0007-v0.1-pack-reconciliation.md) | Reconcile the v0.1.0 pack's internal conflicts | Accepted | 2026-11-30 |
| [0006](0006-windows-not-a-v0.1-target.md) | Windows is not a v0.1.0 release target | Accepted | 2026-11-30 |
| [0005](0005-v0.1-config-schema-version.md) | v0.1.0 configuration schema becomes version 2 | Accepted | 2026-11-30 |

---

## 7. Anti-patterns

| Anti-pattern | Problem | Fix |
|---|---|---|
| ADR after the fact | Rationalizes a decision instead of evaluating it | Write before implementation |
| No alternatives | Hides the trade-off | Include at least one real alternative |
| No consequences | Pretends the decision is free | List what becomes harder |
| Editing an accepted ADR | Destroys the historical record | Supersede it |
| Decision by document dump | No one can find the decision | One decision, one page |
| ADR for everything | Process overhead | Reserve for expensive-to-reverse choices |
