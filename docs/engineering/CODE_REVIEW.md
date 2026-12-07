# Code Review

**Status:** Binding
**Owner:** Maintainer
**Goal:** Catch defects that tests cannot, preserve architectural integrity, and keep the change understandable to the next engineer.

Review is a technical activity, not a politeness ritual. "LGTM" without inspection is a process failure.

---

## 1. Responsibilities

### Author

- Keep the change small, focused, and within budget.
- Provide a description that states problem, behavior, evidence, risk, and rollback.
- Run the gates before requesting review.
- Self-review the diff before assigning a reviewer.
- Respond to every comment, even with "won't fix, because…".
- Disclose AI assistance and be able to explain every line.

### Reviewer

- Review the change, not the author.
- Verify the claims against the code and evidence.
- Check the architecture, not just the syntax.
- Identify risks the author may have normalized.
- Approve only when you understand the change and accept the risk.
- Block on correctness, security, and operability, not on taste.

### Maintainer

- Owns the final decision on waivers and risk acceptance.
- Ensures gates are enforced consistently.
- Prevents review debt from accumulating.
- Escalates disagreements to an ADR, not a longer thread.

---

## 2. Review scope and size

| Change size | Expected review time | Requirement |
|---|---|---|
| ≤ 100 lines | ≤ 30 minutes | One reviewer |
| 101–400 lines | ≤ 2 hours | One reviewer, focused |
| 401–800 lines | Same day | Justify size; consider splitting |
| > 800 lines | — | Split, unless mechanical/generated |

A reviewer who cannot review a change properly in the allotted time should ask for a split, not skim.

---

## 3. Severity labels

Use these prefixes in review comments:

| Label | Meaning | Merge impact |
|---|---|---|
| `blocker:` | Correctness, security, data loss, or broken build | Must fix |
| `major:` | Architectural violation, missing test, operability gap | Must fix or waive |
| `minor:` | Maintainability issue, unclear name, missing doc | Should fix |
| `nit:` | Style or preference | Optional |
| `question:` | Request for understanding | Author answers |
| `praise:` | Specific good practice | None |

Do not use "nit" to disguise a blocker. Do not use "blocker" for style.

---

## 4. Review rubric

### 4.1 Correctness

- Does the change do what the description says?
- Are edge cases handled: empty input, maximum size, malformed input, cancellation, timeout, partial failure?
- Are errors propagated with context, or swallowed?
- Is there any new panic, overflow, unbounded allocation, or blocking call?
- Does the change preserve the invariants in `ARCHITECTURE.md`?

### 4.2 Tests

- Do tests fail without the change?
- Do they assert behavior rather than implementation?
- Are failure paths tested, not just the happy path?
- Are tests deterministic, isolated, and free of `sleep`?
- Is the regression test present for a bug fix?

### 4.3 Security

- Does the change touch a trust boundary in `docs/security/THREAT_MODEL.md`?
- Is untrusted input validated before use?
- Are headers, paths, and bodies handled without injection or smuggling risk?
- Are secrets absent from logs, errors, and fixtures?
- Does it add a dependency, `unsafe`, or a new network surface?

### 4.4 Performance and resources

- Is there an allocation or copy in the hot path that could be avoided?
- Is every queue, buffer, and pool bounded?
- Is every wait bounded by a timeout?
- Is there a benchmark for a performance claim?
- Does it introduce lock contention or head-of-line blocking?

### 4.5 Operability

- Can a failure be diagnosed from logs, metrics, and traces?
- Are errors mapped to stable status codes and error codes?
- Is there a rollback path?
- Does it change startup, shutdown, or configuration behavior?
- Is there a runbook impact?

### 4.6 API and compatibility

- Is the public API change documented and justified?
- Is the configuration schema change versioned?
- Is the wire behavior change specified in `DESIGN.md`?
- Is a deprecation path defined?

### 4.7 Documentation

- Are public items documented?
- Is the changelog updated for user-visible behavior?
- Is an ADR present for a decision?
- Do docs match the code, or do they describe an earlier design?

### 4.8 Scope and hygiene

- Is the change one logical concern?
- Is it within the change budget?
- Are there unrelated reformatting, renames, or deletions?
- Are debug artifacts, commented-out code, or TODOs without owners present?
- Is AI assistance disclosed?

---

## 5. AI-generated code

AI-assisted changes receive the same review as human changes, plus the following:

1. **Provenance.** The PR or commit includes `Assisted-by: <tool>/<model>`.
2. **Understanding.** The author can explain the design, edge cases, and failure modes without reading from the diff.
3. **Hallucination check.** Verify every imported API, crate, function signature, and configuration key exists.
4. **Test integrity.** Confirm tests were not weakened, skipped, or generated to match the implementation.
5. **Scope.** Confirm the agent did not perform drive-by refactors or add speculative abstraction.
6. **Security.** Review security-sensitive code line by line; do not accept "the model handled it".
7. **Walkthrough.** A reviewer may request a live or written walkthrough. Refusal is a blocker.

A reviewer must never approve a change they do not understand, regardless of who or what wrote it.

---

## 6. Solo maintainer protocol

A single-maintainer project cannot have independent review. Compensate with process:

- **Cooling-off:** a change to security-sensitive source, and a dependency change that does not fix a published advisory, waits 24 hours between the pull request opening and its merge. `SECURITY.md` 4.11 defines security-sensitive source and lists what does not wait (documentation, examples, test-only changes, advisory fixes).
- **Self-review record:** the PR description includes a completed self-review checklist. When an agent merges under the maintainer's delegation, it posts its self-review as a comment review first; GitHub does not let an account approve its own pull request, and a self-review is not an independent one.
- **Second-pass diff:** review the diff in a separate session, not immediately after writing it.
- **External review:** for Critical security changes, request review from a trusted external engineer before release.
- **CI is non-negotiable:** no local-only merges.

This is not a substitute for independent review, but it prevents the most common solo failure: merging while still in the mindset that produced the change.

---

## 7. Review workflow

1. **Triage** — Is the PR ready? Is the description complete? Is CI green?
2. **Understand** — Read the description, linked issue, and ADR. Restate the goal in your own words.
3. **Architecture** — Check boundaries, dependencies, and invariants before line-level details.
4. **Correctness** — Follow the data path. Look for edge cases and failure modes.
5. **Tests** — Verify they would fail without the change. Look for gaps.
6. **Security and operability** — Apply the rubric.
7. **Line-level** — Naming, comments, duplication, clarity.
8. **Decision** — Approve, request changes, or comment. State the reason.

Do not review in file order. Follow the behavior.

---

## 8. Writing review comments

Good comments are specific, actionable, and explain why:

```text
blocker: `select_route` iterates a HashMap, so two routes with equal prefix
length can win nondeterministically. The spec requires deterministic selection.
Use a sorted Vec or order by (length, declaration index). Add a property test.
```

Poor comments:

```text
This is wrong.
Can you fix this?
Nit: I would do it differently.
```

Rules:

- Quote the line or link to it.
- State the impact, not just the preference.
- Suggest a direction when possible, but do not demand your exact implementation.
- Separate blocking from optional feedback.
- Ask questions instead of assuming intent.
- Praise specific good decisions; it reinforces the standard.

---

## 9. Author responses

- Every comment gets a response: fixed, won't fix (with reason), or follow-up (with issue).
- Do not resolve a thread without addressing it.
- If you disagree, explain the trade-off and escalate to the maintainer or an ADR.
- Do not force-push during review unless necessary; it destroys the reviewer's context. Use fixup commits, then squash at merge.

---

## 10. Approval criteria

Approve when:

- the change is correct and the evidence is sufficient;
- the architecture and invariants are preserved;
- security and operability risks are addressed or explicitly accepted;
- tests cover the behavior and failure modes;
- documentation and changelog are updated;
- the change is within scope and budget;
- you can explain the change to someone else.

Do not approve because:

- CI is green (necessary, not sufficient);
- the author is senior or trusted;
- the change is urgent;
- the model generated it;
- it is late in the day and you want to unblock.

---

## 11. Post-merge

- Verify the change in the target environment if it affects operations.
- Watch error rate, latency, and saturation for the defined observation window.
- If a defect escapes, write a regression test before the fix and add a postmortem action if the process failed.
- Update the review checklist if the same class of defect recurs.

---

## 12. Review anti-patterns

| Anti-pattern | Consequence | Fix |
|---|---|---|
| Rubber-stamping | Defects reach production | Require a walkthrough or a second reviewer |
| Bikeshedding style | Wastes time, misses design issues | Let `rustfmt` decide style |
| Reviewing only the diff | Misses missing context and tests | Read the issue, spec, and tests |
| Expanding scope in review | PR grows, review stalls | File follow-ups; keep the change focused |
| Blocking on preference | Erodes trust | Label as `nit` and move on |
| Silent approval of AI code | Accountability gap | Require explanation and provenance |
| Reviewing after merge | No gate | Enforce branch protection |
