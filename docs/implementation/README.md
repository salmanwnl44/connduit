# Implementation Planning — CONNDUIT v0.0.1

**Status:** Implementation baseline
**Scope:** v0.0.1 only
**Specification:** [`versions/connduit-v0.0.1-engineering-pack/`](../../versions/connduit-v0.0.1-engineering-pack/)

This directory turns the frozen v0.0.1 specification into modules, work packages, and tracked GitHub issues. It does not implement gateway behavior.

---

## Documents

| Document | Purpose |
|---|---|
| [`MODULE_MAP.md`](MODULE_MAP.md) | Physical and logical module design, boundaries, interfaces, invariants |
| [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md) | Milestones, 30 task issues, 7 tracking issues, sequencing, Definition of Ready/Done |
| [`TRACEABILITY.md`](TRACEABILITY.md) | Capability, error-code, and invariant coverage |
| [`GITHUB.md`](GITHUB.md) | Labels, milestones, issue/PR conventions, sync policy |
| [`issues.json`](issues.json) | Machine-readable issue specification used to create GitHub issues |
| [`issue-numbers.json`](issue-numbers.json) | Stable ID → live GitHub issue number map, plus tracking issues |
| [`v0.1.0/`](v0.1.0/) | v0.1.0 module map, work breakdown, and 44 issues (see below) |
| [`v0.2.0/`](v0.2.0/) | v0.2.0 module map, work breakdown, and issues |
| [`v0.3.0/`](v0.3.0/) | v0.3.0 work breakdown — static redundancy |
| [`v0.4.0/`](v0.4.0/) | v0.4.0 work breakdown — adaptive resilience (planning) |

---

## Reading order

1. [`MODULE_MAP.md`](MODULE_MAP.md) — understand the boundaries before assigning work.
2. [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md) — understand the sequence and dependencies.
3. [`TRACEABILITY.md`](TRACEABILITY.md) — confirm every requirement has an owner.
4. [`GITHUB.md`](GITHUB.md) — follow the tracking conventions.
5. [`issues.json`](issues.json) — the source for automated issue creation.

---

## Module summary

| Module | Name | Primary files |
|---|---|---|
| M00 | Foundation | `Cargo.toml`, toolchain, CI |
| M01 | Configuration | `src/config.rs` |
| M02 | Routing | `src/routing.rs` |
| M03 | Server | `src/main.rs`, `src/lib.rs` |
| M04 | Forwarding | `src/forwarding.rs` |
| M05 | Errors and observability | `src/error.rs`, log call sites |
| M06 | Verification and release | `tests/`, `README.md`, `CHANGELOG.md` |

---

## Implementation rule

The specification is frozen. Do not invent behavior to fill a gap. If an ambiguity appears:

1. Record it in the issue.
2. Stop and ask for a decision.
3. Update the specification and this plan in the same change.

---

## Status

| Item | State |
|---|---|
| Module design | Complete — 7 modules, flat file layout, split triggers defined |
| Work assignment | Complete — 30 task issues in 7 modules |
| Tracking | Complete — 7 tracking issues, one per module |
| GitHub artifacts | Created — 25 labels, 7 milestones, 37 issues, native dependency and sub-issue links |
| Implementation | Not started |

Issue numbers:

| Module | Tracking issue | Tasks | Issue range |
|---|---|---|---|
| M00 Foundation | #33 | 3 | #3–#5 |
| M01 Configuration | #34 | 5 | #6–#10 |
| M02 Routing | #35 | 4 | #11–#14 |
| M03 Server | #36 | 4 | #15–#18 |
| M04 Forwarding | #37 | 7 | #19–#25 |
| M05 Errors and observability | #38 | 3 | #26–#28 |
| M06 Verification and release | #39 | 4 | #29–#32 |

The first issue to work is `M00-01` (#3). `M01` does not start until `M00-01` builds.

---

## v0.1.0

Shipped. Each release from v0.1.0 on has its own plan set; this one's was:

| Document | Purpose |
|---|---|
| [`v0.1.0/MODULE_MAP.md`](v0.1.0/MODULE_MAP.md) | Architecture derived from the v0.1.0 pack |
| [`v0.1.0/WORK_BREAKDOWN.md`](v0.1.0/WORK_BREAKDOWN.md) | 44 work packages across M00-M07 |
| [`v0.1.0/issues.json`](v0.1.0/issues.json) | Machine-readable issue specification |
| [`v0.1.0/issue-numbers.json`](v0.1.0/issue-numbers.json) | ID to GitHub issue number map |

Start with **M00-01**, which resolves the pack's internal conflicts. Nothing in M03 or later should begin until those decisions are recorded.

---

## v0.2.0 and later

The milestone sequence through 1.0 is [ADR-0021](../architecture/adr/0021-milestone-structure-to-1.0.md). Each release's plan set lives beside its version:

| Release | Theme | Plan |
|---|---|---|
| v0.2.0 | Upstream TLS, plus Windows as a Tier 1 platform ([ADR-0018](../architecture/adr/0018-windows-tier-1.md)) | [`v0.2.0/WORK_BREAKDOWN.md`](v0.2.0/WORK_BREAKDOWN.md), [`v0.2.0/MODULE_MAP.md`](v0.2.0/MODULE_MAP.md) |
| v0.3.0 | Static redundancy — two or more backends behind one upstream | [`v0.3.0/WORK_BREAKDOWN.md`](v0.3.0/WORK_BREAKDOWN.md) |
| v0.4.0 | Adaptive resilience — per-target health state, DNS policy | [`v0.4.0/WORK_BREAKDOWN.md`](v0.4.0/WORK_BREAKDOWN.md) |

From v0.3.0 the plan set is the work breakdown alone: the module map and the two JSON files were an artefact of bulk issue creation, and issues are now filed as the plan identifies them.

---

## Open decisions

These are unresolved and block the *start of code*, not the plan itself. They are carried into the next version:

1. **Version number** — root `Cargo.toml` says `0.1.0`; the frozen spec is `0.0.1`.
2. **Spec location** — root `DESIGN.md` is empty; the normative design lives in `versions/connduit-v0.0.1-engineering-pack/DESIGN.md`.
3. **License** — the pack defers it; root has MIT.
4. **Quality gates** — keep `cargo deny`/`cargo audit`, and whether fuzz/property testing is deferred with a written waiver.

---

## Resolved decisions

- **Timeout test seam:** the 10-second upstream-headers deadline is fixed in production but injected as a `Duration` internally, so tests use a short value instead of sleeping for 10 real seconds. This satisfies both the v0.0.1 timeout contract and the repository's no-sleep/determinism rule. See `M04-05` (#23) and `M06-01` (#29).
- **400/500 coverage:** the pack defined these error codes but did not assign them; `M05-02` (#27) now owns them.
- **Log assertions:** the pack required structured logs but no field-level test; `M05-03` (#28) now owns it.
