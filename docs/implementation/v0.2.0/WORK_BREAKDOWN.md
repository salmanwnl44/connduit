# Work Breakdown — CONNDUIT v0.2.0

**Status:** Implementation baseline
**Scope:** v0.2.0 only
**Module map:** [`MODULE_MAP.md`](MODULE_MAP.md)
**Specification:** [`versions/connduit-v0.2.0-engineering-pack/`](../../../versions/connduit-v0.2.0-engineering-pack/)

Every v0.2.0 work package is a tracked GitHub issue. The IDs are stable and are used in branch names, commit messages, and pull requests. The machine-readable source is [`issues.json`](issues.json); issue numbers are in [`issue-numbers.json`](issue-numbers.json).

22 task issues across 6 modules.

---

## 1. Modules

| Module | Name | Exit gate |
|---|---|---|
| M00 | Scope and decisions | The scope is published; ADRs for Windows Tier 1 and the TLS stack are accepted; the TLS stack builds on every Tier 1 target. |
| M01 | Windows support | A process test starts, proxies, drains, and exits 0 on Windows; the release workflow produces a Windows archive; the launcher runs it. |
| M02 | Listener TLS | A TLS client completes a request end to end; a stalled handshake is bounded; plaintext on a TLS listener is refused. |
| M03 | Upstream TLS | A request reaches a TLS upstream verified against a configured CA; a bad certificate is a 502 with its own outcome. |
| M04 | Operations and documentation | The runbook, threat model, and migration guide describe v0.2.0 as released. |
| M05 | Release | Versions agree everywhere; the release checklist is walked with evidence; the maintainer tags. |

---

## 2. Task issues

### M00 — Scope and decisions

Fix the v0.2.0 boundary and record the decisions that the other modules depend on.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M00-01 | Publish the v0.2.0 scope and implementation plan | docs | P0 | — | `versions/connduit-v0.2.0-engineering-pack/`, `docs/implementation/v0.2.0/`, `DESIGN.md`, `ROADMAP.md` |
| M00-02 | ADR: promote Windows x64 to a Tier 1 target | docs | P0 | M00-01 | `docs/architecture/adr/` |
| M00-03 | ADR and build spike: the TLS stack and crypto provider | chore | P0 | M00-01 | `docs/architecture/adr/`, `Cargo.toml`, `deny.toml`, `.github/workflows/ci.yml` |

### M01 — Windows support

Make Windows x64 a supported platform: shutdown, validation, release archive, npm package, documentation.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M01-01 | Shut down gracefully on Ctrl+C, Ctrl+Break, and console close on Windows | feature | P0 | M00-02 | `src/lib.rs` |
| M01-02 | Prove start, proxy, drain, and exit codes on Windows with a process test | test | P0 | M01-01 | `tests/` |
| M01-03 | Validate configuration on Windows: CRLF files, paths, and the descriptor budget | feature | P1 | M00-02 | `src/config/`, `docs/operations/CONFIG_VALIDATION.md` |
| M01-04 | Build and release the Windows x64 archive | chore | P0 | M01-02 | `.github/workflows/release.yml`, `.github/workflows/ci.yml`, `docs/operations/RELEASING.md` |
| M01-05 | Ship the Windows npm platform package and launcher support | chore | P1 | M01-04 | `npm/` |
| M01-06 | Document Windows support: matrix, install, and runbook | docs | P1 | M01-04, M01-05 | `docs/operations/SUPPORT_MATRIX.md`, `README.md`, `docs/operations/RUNBOOK.md` |

### M02 — Listener TLS

Terminate TLS on the public listener with operator-supplied certificates.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M02-01 | Configuration for listener TLS: certificate and key, validated at startup | feature | P0 | M00-03 | `src/config/`, `config/connduit.example.toml`, `docs/operations/CONFIG_VALIDATION.md` |
| M02-02 | Terminate TLS on the public listener | feature | P0 | M02-01 | `src/listener/`, `src/lib.rs` |
| M02-03 | Bound the TLS handshake | feature | P0 | M02-02 | `src/listener/` |
| M02-04 | Report the real scheme in forwarding metadata | feature | P1 | M02-02 | `src/forwarding.rs` |
| M02-05 | Listener TLS failure tests | test | P0 | M02-02 | `tests/` |

### M03 — Upstream TLS

Forward to https upstreams with certificate verification on by default.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M03-01 | Accept https upstream URLs with verification on by default | feature | P0 | M00-03 | `src/config/`, `src/forwarding.rs` |
| M03-02 | Custom CA bundle per upstream | feature | P1 | M03-01 | `src/config/`, `src/forwarding.rs` |
| M03-03 | Classify upstream TLS failures | feature | P1 | M03-01 | `src/forwarding.rs`, `src/telemetry/` |
| M03-04 | Upstream TLS test harness | test | P0 | M03-01 | `tests/support/` |

### M04 — Operations and documentation

Document what changed for operators and how to move from v0.1.0.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M04-01 | Runbook, threat model, and operator hardening for TLS and Windows | docs | P1 | M02-05, M03-03, M01-06 | `docs/operations/RUNBOOK.md`, `docs/security/THREAT_MODEL.md`, `SECURITY.md` |
| M04-02 | Migration guide from v0.1.0 to v0.2.0 | docs | P0 | M00-01 | `docs/operations/` |

### M05 — Release

Ship v0.2.0 through the gated release workflow and publish the pending advisories.

| ID | Title | Type | Priority | Depends on | Files |
|---|---|---|---|---|---|
| M05-01 | Set the version to 0.2.0 everywhere | chore | P0 | M01-05, M02-05, M03-04, M04-02 | `Cargo.toml`, `Cargo.lock`, `npm/`, `CHANGELOG.md` |
| M05-02 | Release checklist for v0.2.0 and advisory publication | chore | P0 | M05-01, M04-01 | `docs/operations/RELEASE_CHECKLIST.md` |

---

## 3. Order of work

1. **M00** first: nothing else starts before the scope is published.
2. **M01 (Windows)** next. It needs no new dependency and is the platform this version adds.
3. **M02** and **M03** follow the TLS ADR (M00-03). They are independent of each other after it.
4. **M04** documents what M01 to M03 delivered; the migration guide (M04-02) can start as soon as the scope is published.
5. **M05** is last. The maintainer creates the tag.

One pull request per issue, each carrying the tests its issue names (`AGENTS.md` rules 26 to 28).

## 4. Already delivered on `main`

The correctness and security work that followed the v0.1.0 audit is merged and ships in this version. It is not re-planned here: see `CHANGELOG.md` under Unreleased, and issues #197 to #216.
