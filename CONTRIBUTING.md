# Contributing to Connduit

Connduit is a Rust API gateway where correctness is a feature. A routing bug can expose the wrong service; a header bug can enable request smuggling; a pooling bug can take down an upstream. Contributions are welcome, but they are held to production-infrastructure standards.

This guide covers the human workflow. AI agents must also follow [`AGENTS.md`](AGENTS.md).

---

## 1. Engineering principles

1. **Specification before implementation.** Observable behavior is defined in `DESIGN.md` and ratified by an ADR when it changes.
2. **Correctness over velocity.** A smaller, proven change beats a larger, plausible one.
3. **Small, reversible changes.** One logical concern per pull request.
4. **Tests are evidence.** "It works on my machine" is not evidence.
5. **Security is a requirement, not a review phase.**
6. **Boring technology.** Prefer `std`, well-maintained crates, and explicit code over clever abstractions.
7. **Operability is part of the design.** If it cannot be observed, limited, and rolled back, it is not done.

---

## 2. Prerequisites

| Tool | Purpose | Install |
|---|---|---|
| Rust (stable) | Build and test | `rustup toolchain install stable` |
| `rustfmt` | Formatting | `rustup component add rustfmt` |
| `clippy` | Linting | `rustup component add clippy` |
| `cargo-deny` | License, advisory, and source policy | `cargo install cargo-deny --locked` |
| `cargo-audit` | RustSec advisory scan | `cargo install cargo-audit --locked` |

Optional but recommended: `cargo-nextest`, `cargo-mutants`, `cargo-fuzz`, `cargo-tarpaulin` (or `llvm-cov`).

> **Bootstrap note:** the local `stable` toolchain may need repair (`rustup toolchain install stable --force`). See `docs/engineering/BOOTSTRAP_AUDIT.md`.

---

## 3. Local setup

```bash
git clone https://github.com/salmanwnl44/connduit.git
cd connduit
git config core.hooksPath .githooks
cargo fetch
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

If `Cargo.toml` is absent, the repository is not yet bootstrapped. Do not start implementation until the bootstrap gate in `docs/engineering/BOOTSTRAP_AUDIT.md` is cleared.

---

## 4. Before you code

### 4.1 Definition of Ready

An issue is ready when it contains:

- [ ] the problem and the user-visible impact;
- [ ] acceptance criteria written as observable behavior;
- [ ] explicit non-goals;
- [ ] affected modules and documents;
- [ ] a test plan (unit, integration, property, fuzz, load);
- [ ] security and performance considerations;
- [ ] an owner and a target milestone.

If an issue is not ready, refine it before writing code. This is the single most effective defense against speculative work.

### 4.2 When an ADR is required

Create an ADR in `docs/architecture/adr/` before implementation when the change:

- adds, removes, or replaces a dependency;
- changes a module boundary, concurrency model, or data flow;
- changes the public library API, configuration schema, or wire behavior;
- introduces `unsafe`, a new runtime, or a new background task;
- changes a security control or trust boundary;
- creates a long-lived compatibility obligation.

Copy `docs/architecture/adr/template.md`, number it sequentially, and open it as part of the PR.

---

## 5. Branching and commits

### 5.1 Branches

Trunk-based development with short-lived branches. Branch from `main`, keep the branch under five working days, and rebase before review.

| Prefix | Use |
|---|---|
| `feat/` | New behavior |
| `fix/` | Bug fix |
| `docs/` | Documentation only |
| `refactor/` | Behavior-preserving change |
| `test/` | Test-only change |
| `perf/` | Performance improvement with benchmarks |
| `ci/` | CI/CD change |
| `build/` | Build, toolchain, dependency metadata |
| `chore/` | Maintenance |
| `revert/` | Revert of a specific commit |

Use lowercase kebab-case: `feat/deterministic-route-selection`.

### 5.2 Commit messages

Conventional Commits, imperative mood, ≤ 72 characters in the subject:

```
<type>(<scope>): <summary>

<Why this change is needed. What alternatives were rejected.>

Refs: #123
Assisted-by: <tool>/<model>
```

| Type | Meaning |
|---|---|
| `feat` | User-visible behavior |
| `fix` | Bug fix |
| `docs` | Documentation |
| `refactor` | No behavior change |
| `test` | Tests only |
| `perf` | Performance |
| `build` | Build system or dependencies |
| `ci` | CI configuration |
| `chore` | Maintenance |
| `revert` | Revert |

Scopes: `routing`, `forwarding`, `config`, `error`, `observability`, `security`, `docs`, `ci`, `deps`.

One commit should build and pass tests. Do not commit broken intermediate states to a shared branch.

---

## 6. Pull requests

### 6.1 Requirements

- One logical concern, ≤ 400 changed lines excluding lockfiles and generated files.
- Tests for new behavior and regressions.
- Documentation updated in the same PR.
- `CHANGELOG.md` entry for user-visible changes.
- ADR for architectural decisions.
- No secrets, debug artifacts, or unrelated reformatting.
- Green CI on the exact commit being reviewed.
- AI assistance disclosed with `Assisted-by:`.

### 6.2 Description

Use `.github/pull_request_template.md`. A reviewer must be able to answer, from the description alone:

1. What problem does this solve?
2. What is the observable behavior before and after?
3. How is it proven?
4. What can go wrong, and how is it rolled back?

### 6.3 Draft and ready states

Open a draft PR early for design feedback. Mark it ready only when the local gates pass and the description is complete. Do not request review on a red build.

---

## 7. Review

- Every PR needs at least one approving review.
- Security-sensitive changes (normalization, header parsing, TLS, auth, secrets) need a second reviewer or a 24-hour cooling-off period for a solo maintainer.
- Reviewers use the rubric and severity labels in `docs/engineering/CODE_REVIEW.md`.
- Authors respond to every comment, even if the response is "won't fix, because…".
- Approval means "I understand this and accept the risk", not "CI is green".

A reviewer may request a walkthrough of AI-generated code. The author must be able to explain the design, edge cases, and failure modes without reading from the diff.

---

## 8. Quality gates

The full gate model is in `docs/engineering/QUALITY_GATES.md`. The minimum local gate is:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo deny check
cargo audit
```

CI must pass on the exact SHA. A previously green run on an earlier commit does not count.

---

## 9. Dependencies

- `std` first; justify every crate.
- No dependency without an ADR.
- License must be on the allowlist in `deny.toml`.
- `cargo deny check` and `cargo audit` must be clean.
- Disable default features unless the ADR explains why they are needed.
- Do not add a dependency for something that is fewer than ~100 lines of clear, testable code.
- Git and path dependencies are forbidden in release builds.

---

## 10. Documentation

Documentation is part of the change, not a follow-up:

| Change | Update |
|---|---|
| Public API | Rustdoc, `ARCHITECTURE.md` if structural |
| Behavior | `DESIGN.md`, tests, `CHANGELOG.md` |
| Decision | New or superseding ADR |
| Operations | `docs/operations/` |
| Security | `SECURITY.md`, `docs/security/THREAT_MODEL.md` |
| AI usage | `docs/llmops/` |

Write for the next engineer, not for the model that generated the text. Prefer concrete examples and explicit constraints over marketing language.

---

## 11. AI-assisted contributions

AI assistance is allowed and encouraged for exploration, test drafting, documentation, and mechanical refactors. It is not a substitute for understanding.

- Follow `AGENTS.md` and `docs/llmops/AI_ASSISTED_DEVELOPMENT.md`.
- Disclose the tool and model in the commit or PR.
- The human author owns the change and must be able to defend every line.
- Do not paste secrets, customer data, or confidential code into an unapproved tool.
- Do not let an agent merge, release, or change branch protection.
- Review AI output for invented APIs, hallucinated dependencies, weakened tests, and plausible-but-wrong edge cases.

---

## 12. Releases

Releases follow `docs/engineering/RELEASE_ENGINEERING.md`. Only maintainers release. A release requires a green pipeline, a completed changelog, a security scan, and a rollback plan.

---

## 13. Community

- Be direct, specific, and kind.
- Critique the change, not the person.
- Assume good faith, but require evidence.
- Follow `CODE_OF_CONDUCT.md`.
- Report vulnerabilities privately per `SECURITY.md`; never in a public issue.

---

## 14. Questions

Open a discussion or an issue with the `question` label. For design proposals, open a draft ADR rather than a long issue thread; decisions need a durable home.
