# Bootstrap Audit

**Date:** 2026-11-26
**Branch:** `feat/baseline-v0.1-crate`
**Auditor:** Engineering bootstrap
**Status:** **Blocked** — two P0 findings must be closed before implementation.

This audit records the state of the repository before implementation. It exists so that the project does not build on an empty specification or a contradictory toolchain. Findings are evidence-based; resolved items state what changed.

---

## 1. Executive summary

At audit time, the repository was a documentation and scaffolding skeleton: no Rust manifest, no executable behavior, no tests, and no CI. The README declared a frozen Baseline 1.1 specification, but `DESIGN.md` was a zero-byte file. The repository also contained Node.js scaffolding (`package.json`, `package-lock.json`) for a project described as a Rust API gateway.

This bootstrap added the Rust manifest, toolchain, CI, and governance documentation. **P0-1 remains open**, and **P0-2 is only partially resolved** because the Node files are still present. The project is therefore still not ready for implementation.

---

## 2. Findings

| ID | Severity | Finding | Evidence | Required action | Status |
|---|---|---|---|---|---|
| P0-1 | Critical | Normative specification is empty | `DESIGN.md` is 0 bytes at `1f541d3`; README calls it Baseline 1.1 and normative | Restore the reviewed Baseline 1.1 content; ratify it; link it from the README | **Open — blocked** |
| P0-2 | Critical | Rust/Node manifest conflict | `package.json` describes a Rust gateway but sets `"type": "commonjs"`, `"main": "index.js"`, and `"test": "node --test"`; `package-lock.json` exists | Make `Cargo.toml` the only build manifest; remove Node scaffolding after confirmation | **Partially resolved** — `Cargo.toml` added; Node files still present |
| P1-3 | High | Source modules are placeholders | `src/config.rs`, `src/error.rs`, `src/forwarding.rs`, and `src/routing.rs` are 0 bytes; `src/lib.rs` and `src/main.rs` contain bootstrap documentation only | Keep as placeholders; do not implement until P0-1 is closed | Accepted for bootstrap |
| P1-4 | High | `.gitignore` is empty | 0-byte `.gitignore` | Add Rust, editor, OS, secret, and coverage ignores | **Resolved** |
| P1-5 | High | README is UTF-16LE with BOM | First bytes `FF FE`; many tools treat it as binary | Convert to UTF-8 without BOM; preserve content | **Resolved** |
| P1-6 | High | No Rust toolchain, formatter, linter, or CI | No `Cargo.toml`, `rust-toolchain.toml`, `rustfmt.toml`, `.github/workflows/` | Add manifest, pinned toolchain, formatter, linter, and CI | **Resolved** |
| P1-7 | High | No license file despite MIT metadata | `package.json` says MIT; no `LICENSE` | Add the MIT license text | **Resolved** |
| P2-8 | Medium | No tests, benchmarks, or fuzz targets | No `tests/`, `benches/`, `fuzz/` | Create the harness with the first behavior; fuzz before v0.1 | Open — Phase 0/1 |
| P2-9 | Medium | No engineering, security, or operations documentation | No `docs/` | Add governance, standards, threat model, runbook, and LLMOps policies | **Resolved** |
| P2-10 | Medium | No contribution or review scaffolding | No PR/issue templates, `CODEOWNERS`, or dependabot | Add templates and ownership | **Resolved** |
| P2-11 | Medium | Branch and untracked state are inconsistent | Work is on `feat/baseline-v0.1-crate`; `src/` and docs are untracked | Commit the bootstrap on a dedicated branch; merge via PR | Open — process |
| P2-12 | Medium | Secret scanning and push protection are not configured | No repository settings file can enable them | Enable GitHub secret scanning and push protection in repository settings | Open — settings |
| P3-13 | Low | `package.json` keywords contain literal quotes | `"\"api-gateway\""` | Remove with the Node scaffolding | Open |

---

## 3. What was done in this bootstrap

### Added

- `AGENTS.md` — binding AI-agent contract.
- `CLAUDE.md`, `.github/copilot-instructions.md` — tool entry points that delegate to `AGENTS.md`.
- `CONTRIBUTING.md` — human workflow, Definition of Ready, commit and review rules.
- `SECURITY.md` — disclosure, secure development, AI data handling, operator hardening.
- `ARCHITECTURE.md` — component model, invariants, dependency rules, open questions.
- `ROADMAP.md` — phase gates with evidence-based exit criteria.
- `CHANGELOG.md` — Keep a Changelog baseline.
- `CODE_OF_CONDUCT.md` — Contributor Covenant 2.1.
- `LICENSE` — MIT.
- `docs/` — engineering standards, ADRs, threat model, LLMOps policies, operations.
- `Cargo.toml` — minimal Rust manifest, edition 2024, MSRV 1.85, no dependencies.
- `Cargo.lock` — generated, committed for reproducible builds.
- `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `deny.toml`.
- `.editorconfig`, `.gitattributes`, `.gitignore`.
- `.githooks/pre-commit` — fast local gate for formatting, lints, and tests.
- `.github/` — CI, PR template, issue templates, `CODEOWNERS`, dependabot.

### Deliberately not done

- **`DESIGN.md` was not filled.** Inventing a normative specification would be worse than leaving it empty. The author must restore the reviewed Baseline 1.1 content.
- **`package.json` was not deleted.** It is tracked user work. Removal should be confirmed and done in a dedicated commit.
- **No gateway behavior was implemented.** The source files remain placeholders.
- **No dependencies were added.** Runtime, HTTP, and error-handling crates require ADRs.

---

## 4. Bootstrap exit criteria

The bootstrap gate is closed when:

- [ ] `DESIGN.md` contains the reviewed Baseline 1.1 specification.
- [ ] `Cargo.toml` is the only build manifest; Node scaffolding is removed.
- [ ] `cargo fmt --check`, `cargo clippy -D warnings`, and `cargo test` pass locally and in CI.
- [ ] `cargo deny check` and `cargo audit` pass.
- [ ] GitHub secret scanning and push protection are enabled.
- [ ] The README is UTF-8, links resolve, and the project status is accurate.
- [ ] The bootstrap changes are committed on a branch and merged through a PR.
- [ ] The first ADRs are accepted.
- [ ] The threat model and quality gates are reviewed.

---

## 5. Risks if the blockers are ignored

| Risk | Consequence |
|---|---|
| Implementing against an empty spec | Behavior is invented, unreviewable, and likely wrong; tests encode guesses |
| Two package manifests | CI and local builds diverge; contributors run the wrong toolchain |
| No CI or lints | Defects and style drift accumulate before the first release |
| No threat model | Smuggling and normalization bugs are discovered in production |
| AI agents without a contract | Plausible code, weakened tests, and unreviewable diffs |
| No rollback or runbook | An incident becomes an outage with no safe mitigation |

---

## 6. Recommended next actions

1. Restore `DESIGN.md` from the design review record and ratify it.
2. Remove `package.json` and `package-lock.json` in a dedicated commit (confirm first).
3. Confirm the gates pass on the PR; they pass locally as of this audit.
4. Commit the bootstrap on a branch and open a PR using the template.
5. Review and accept ADR-0001, ADR-0002, ADR-0003, and ADR-0004.
6. Add the first failing integration test for route selection (Phase 1).
