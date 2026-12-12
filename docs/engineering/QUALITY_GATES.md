# Quality Gates

**Status:** Binding
**Owner:** Maintainer
**Applies to:** every commit, pull request, and release.

A quality gate is a checkpoint that cannot be skipped silently. If a gate fails, the change does not advance. If a gate must be waived, the waiver is written, time-bound, approved, and tracked.

---

## 1. Gate model

| Gate | When | Blocking | Evidence |
|---|---|---|---|
| G0 — Pre-commit | Before every commit | Yes (hook or manual) | Command output |
| G1 — Pull request | On every push | Yes (CI + review) | CI run on the exact SHA |
| G2 — Merge | Before merge to `main` | Yes | Green CI, approval, checklist |
| G3 — Release | Before a tag or artifact | Yes | Release checklist, scans, rollback plan |

A gate is satisfied only by evidence produced from the revision being advanced. "It passed earlier" is not evidence.

---

## 2. G0 — Pre-commit

Run locally before committing:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --locked
```

The last command is the one G1 runs as its `docs` job, and it is listed here
because a public item's documentation may not link to a private one -- a
mistake that renders correctly in an editor and fails only under
`-D warnings`. `--document-private-items` is what makes it bite: without that
flag rustdoc cannot resolve the private target at all, reports something
weaker, and the failure does not reproduce locally.

The repository includes a fast hook at `.githooks/pre-commit`. Enable it with `git config core.hooksPath .githooks`. The hook is a convenience, not a substitute for CI.

Optional but recommended for staged files: `cargo deny check`, `cargo audit`, and a secret scan.

**Rules**

- Do not use `--no-verify` to bypass hooks. Fix the cause.
- Do not commit generated files, build output, `.env` files, or editor state.
- A commit must build on its own. Broken intermediate commits are not allowed on shared branches.

---

## 3. G1 — Pull request

### 3.1 Automated checks

| Check | Command / tool | Blocking | Notes |
|---|---|---|---|
| Formatting | `cargo fmt --all -- --check` | Yes | No style debate in review |
| Lints | `cargo clippy --all-targets --all-features -- -D warnings` | Yes | Warnings are errors |
| Unit and integration tests | `cargo test --all-features` | Yes | Includes doctests |
| Documentation build | `cargo doc --no-deps --document-private-items` | Yes | Broken links fail |
| Dependency policy | `cargo deny check` | Yes | Licenses, advisories, sources, bans |
| Security advisories | `cargo audit` | Yes | No known vulnerabilities |
| MSRV | `cargo +<msrv> check` | Yes | Once MSRV is fixed |
| Secret scan | GitHub secret scanning + push protection (or `gitleaks` locally) | Yes | No credentials |
| Coverage (advisory) | `cargo llvm-cov` | No, until baseline | Reported, not used as a target |
| Benchmarks (advisory) | `cargo bench` comparison | No, until baseline | Required for `perf/` changes |
| Fuzzing | `cargo fuzz`, bounded corpus runs | Yes | Four targets, 2000 runs each |

### 3.2 CI jobs and required status checks

Every job in `.github/workflows/ci.yml` is listed here. "Required" means the
job is a required status check in the branch protection of `main`, so a pull
request cannot merge while it fails. This table is the source of truth; branch
protection must match it. Only the maintainer changes branch protection
(`AGENTS.md` rule 23).

| CI job (check name) | Required | Guards |
|---|---|---|
| `Format` | Yes | formatting |
| `Clippy` | Yes | lints as errors |
| `Test (ubuntu-latest)`, `Test (windows-latest)`, `Test (macos-latest)` | Yes | the test suite on three platforms |
| `MSRV (1.85)` | Yes | the minimum supported Rust version |
| `Docs` | Yes | rustdoc with warnings as errors |
| `Dependency policy` | Yes | `cargo deny` |
| `Security audit` | Yes | RustSec advisories |
| `Fuzz` | Yes | fuzz targets build and survive bounded runs |
| `Container` | Yes | the image builds, runs non-root, answers health checks, drains |
| `SBOM` | Yes | the CycloneDX document generates and matches the manifest |
| `Build aarch64-unknown-linux-gnu`, `Build x86_64-unknown-linux-musl`, `Build aarch64-apple-darwin` | Yes | every release target compiles |
| `npm shim (linux)` | Yes | the npm launcher: signals, exit codes, platform selection |
| `Example (ubuntu-latest)`, `Example (windows-latest)` | Yes | the built binary end to end: `examples/storefront/check.mjs` and `examples/ai-gateway/check.mjs` against real backends, TLS, and config files |
| `PR description` (workflow `PR hygiene`) | Yes | the description links its issue and discloses AI assistance (`AGENTS.md` rules 21 and 26) |

A job added to the workflow is added to this table and to branch protection in
the same change, or the pull request states why it is advisory.

To apply the list (maintainer):

```bash
gh api --method PATCH repos/salmanwnl44/connduit/branches/main/protection/required_status_checks --input - <<'JSON'
{"strict": true, "contexts": ["Format", "Clippy", "Test (ubuntu-latest)", "Test (windows-latest)", "Test (macos-latest)", "MSRV (1.85)", "Docs", "Dependency policy", "Security audit", "Fuzz", "Container", "SBOM", "Build aarch64-unknown-linux-gnu", "Build x86_64-unknown-linux-musl", "Build aarch64-apple-darwin", "npm shim (linux)", "Example (ubuntu-latest)", "Example (windows-latest)", "PR description"]}
JSON
```

### 3.3 Human checks

| Check | Blocking |
|---|---|
| One logical concern, within change budget | Yes |
| Tests cover new behavior and failure modes | Yes |
| No weakened or deleted tests | Yes |
| Public behavior documented | Yes |
| `CHANGELOG.md` updated for user-visible change | Yes |
| ADR for dependency/architecture/security change | Yes |
| No secrets, PII, or debug artifacts | Yes |
| Diff reviewed line by line | Yes |
| AI assistance disclosed | Yes |

### 3.4 Review requirement

- At least one approving review from a code owner.
- Security-sensitive changes: second reviewer or 24-hour cooling-off for a solo maintainer.
- The reviewer must be able to explain the change. Approval is not a rubber stamp.

See `docs/engineering/CODE_REVIEW.md`.

---

## 4. G2 — Merge

Before merging:

- [ ] CI is green on the exact SHA.
- [ ] At least one approval is present.
- [ ] All review threads are resolved.
- [ ] The branch is rebased on `main` and has no conflicts.
- [ ] The PR description states behavior, verification, risk, and rollback.
- [ ] Commit messages follow Conventional Commits.
- [ ] No merge commits if the repository uses squash merge.
- [ ] The change is within budget or the exception is recorded.

**Merge strategy:** squash merge to `main`, with a Conventional Commit subject. The squashed commit must retain the `Assisted-by:` trailer when applicable.

**Branch protection:** `main` requires a pull request, a green status check, one approval, resolved conversations, and no force pushes. Administrators are not exempt.

---

## 5. G3 — Release

Release gates are cumulative and stricter:

| Check | Blocking | Evidence |
|---|---|---|
| All G0–G2 gates pass | Yes | CI run |
| `cargo deny` and `cargo audit` clean | Yes | Reports attached |
| Full test suite on supported platforms | Yes | CI matrix |
| Fuzz targets clean for the agreed duration | Yes | Fuzz report |
| Load/soak results within budget | Yes | Benchmark report |
| No open High/Critical security findings | Yes | Issue tracker |
| `CHANGELOG.md` complete | Yes | Reviewed diff |
| Version and tag are correct | Yes | `cargo metadata` |
| SBOM generated | Yes | Artifact |
| Artifact checksum/signature | Yes (once supported) | Verification instructions |
| Rollback rehearsed | Yes | Runbook entry |
| Post-release verification plan | Yes | Checklist |

Details: `docs/engineering/RELEASE_ENGINEERING.md`.

---

## 6. Coverage policy

Coverage is a diagnostic, not a target to be gamed.

| Area | Target | Enforcement |
|---|---|---|
| Overall line coverage | ≥ 80% | Advisory until baseline, then blocking |
| `routing`, normalization, header handling | ≥ 90% branch | Blocking once tests exist |
| `forwarding` error and retry paths | ≥ 90% branch | Blocking once tests exist |
| `config` validation | ≥ 90% branch | Blocking once tests exist |
| Generated or trivial code | Excluded | Documented exclusions only |

Rules:

- Do not add tests that assert nothing or only execute code.
- Do not exclude a module from coverage without a written justification.
- A decrease in coverage requires an explanation in the PR.
- Mutation testing (`cargo-mutants`) is encouraged for critical modules; surviving mutants are reviewed, not blindly killed.

---

## 7. Performance policy

- Every performance claim needs a benchmark and a reproducible command.
- A change that regresses a tracked benchmark by more than **5%** requires an ADR or an explicit, time-bound waiver.
- Benchmarks must use a stable environment and report variance.
- Do not optimize without a profile. Record the profile and the hypothesis.
- Allocation counts in the request hot path are reviewed for every forwarding change.

---

## 8. Security policy

A change is blocked if it:

- introduces a known vulnerability in a dependency;
- weakens header validation, normalization, or framing checks;
- adds `unsafe` without an ADR and safety proof;
- logs secrets, cookies, authorization headers, or full URLs with credentials;
- adds an unbounded queue, buffer, or retry loop;
- bypasses a timeout or resource limit;
- expands a trust boundary without a threat-model update.

Security findings are never waived by the author alone. The maintainer records the risk acceptance.

---

## 9. Waivers

A waiver is an explicit, temporary acceptance of a failed gate. It is not a silent skip.

Required fields:

```markdown
### Waiver: <gate / check>
- Scope: <commit, PR, or release>
- Reason: <why the gate cannot be met now>
- Risk: <what could go wrong>
- Compensating control: <what reduces the risk>
- Expiry: <date or milestone>
- Approver: <name>
- Tracking issue: <link>
```

Rules:

- Waivers expire. An expired waiver is a failure.
- Security and supply-chain gates cannot be waived by the author.
- A waiver is recorded in the PR and, for releases, in the release notes.
- Repeated waivers for the same gate trigger a process fix, not another waiver.

---

## 10. Definition of Done

A change is done when:

- [ ] Acceptance criteria are met and demonstrated.
- [ ] Tests cover new behavior and failure modes.
- [ ] G0 and G1 pass locally and in CI.
- [ ] Documentation and changelog are updated.
- [ ] An ADR exists for architectural, dependency, or security decisions.
- [ ] No secrets, debug artifacts, or unrelated changes are present.
- [ ] The diff is within budget or justified.
- [ ] A human has reviewed and can explain the change.
- [ ] AI assistance is disclosed.
- [ ] Rollback is understood.

---

## 11. Evidence standard

Acceptable evidence:

- a CI run URL or log tied to the exact SHA;
- a command and its output, including the exit code;
- a benchmark report with environment and variance;
- a fuzz report with duration and corpus;
- a signed artifact with a checksum.

Unacceptable evidence:

- "It works locally" without output;
- a screenshot of a passing test from another commit;
- an assertion that a tool was run;
- a benchmark without a baseline;
- a review comment that says "LGTM" with no inspection.

---

## 12. Gate ownership

| Gate | Owner | Escalation |
|---|---|---|
| G0 | Author | Maintainer |
| G1 | Author + reviewer | Maintainer |
| G2 | Reviewer / maintainer | Maintainer |
| G3 | Maintainer | Maintainer + security reviewer |

The maintainer may add gates. Removing a gate requires an ADR.
