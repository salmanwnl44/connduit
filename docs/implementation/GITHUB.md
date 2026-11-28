# GitHub Conventions — CONNDUIT v0.0.1

**Status:** Implementation baseline
**Repository:** `salmanwnl44/connduit`
**Issue spec:** [`issues.json`](issues.json)
**Work breakdown:** [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)

This document defines the labels, milestones, issue format, and linking rules used to track the v0.0.1 implementation. The machine-readable source is `issues.json`; the human-readable summary is `WORK_BREAKDOWN.md`.

---

## 1. Labels

### Module labels

| Label | Color | Description |
|---|---|---|
| `module:m00` | `#1D76DB` | Foundation: crate, toolchain, CI |
| `module:m01` | `#0E8A16` | Configuration |
| `module:m02` | `#5319E7` | Routing |
| `module:m03` | `#B60205` | Server and lifecycle |
| `module:m04` | `#D93F0B` | Forwarding |
| `module:m05` | `#FBCA04` | Errors and observability |
| `module:m06` | `#006B75` | Verification and release |

### Type labels

| Label | Color | Description |
|---|---|---|
| `type:feature` | `#0E8A16` | New behavior |
| `type:test` | `#FBCA04` | Test coverage |
| `type:chore` | `#BFD4F2` | Build, tooling, CI |
| `type:docs` | `#0075CA` | Documentation |
| `type:security` | `#B60205` | Security-relevant change |

### Priority labels

| Label | Color | Description |
|---|---|---|
| `priority:p0` | `#B60205` | Blocks the vertical slice |
| `priority:p1` | `#D93F0B` | Required before release |
| `priority:p2` | `#FBCA04` | Nice to have; may slip |

### Area labels

| Label | Color | Description |
|---|---|---|
| `area:foundation` | `#C5DEF5` | Build and repository setup |
| `area:config` | `#BFDADC` | TOML schema and validation |
| `area:routing` | `#D4C5F9` | Path and method matching |
| `area:server` | `#F9D0C4` | Listener, state, shutdown |
| `area:forwarding` | `#FEF2C0` | Upstream client, headers, bodies |
| `area:errors` | `#F7C6C7` | Error taxonomy and mapping |
| `area:observability` | `#C2E0C6` | Logs and redaction |
| `area:ci` | `#E6E6E6` | Continuous integration |
| `area:release` | `#D4C5F9` | Release verification |

### Tracking label

| Label | Color | Description |
|---|---|---|
| `tracking` | `#000000` | Module tracking issue |

---

## 2. Milestones

| Title | Description |
|---|---|
| `M00: Foundation` | Crate, toolchain, CI, repository hygiene |
| `M01: Configuration` | Typed model, loader, validation, fixtures |
| `M02: Routing` | Prefix matcher, longest prefix, methods, tests |
| `M03: Server` | State, listener, handler wiring, shutdown |
| `M04: Forwarding` | Client, target, headers, streaming, timeout |
| `M05: Errors and Observability` | Error taxonomy, mappings, logs, redaction |
| `M06: Verification and Release` | Streaming tests, quality gate, release docs |

The milestone title format is `<module ID>: <module name>`. Milestones are optional in the GitHub UI; the `module:*` labels are authoritative.

---

## 3. Issue title convention

```text
<ID>: <Imperative title>
```

Examples:

- `M00-01: Create crate skeleton and manifest`
- `M01-04: Implement semantic validation and diagnostics`
- `M04-05: Execute upstream request with 10s header deadline`
- `TRACK-M01: Tracking — Configuration`

Do not rename an issue ID after work starts. IDs are referenced from commits, branches, and pull requests.

---

## 4. Issue body convention

Every issue contains the sections defined in [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md) §6:

1. Context
2. Scope (In / Out)
3. Files
4. Implementation notes
5. Acceptance criteria
6. Tests
7. Dependencies
8. Definition of Done
9. References

Use GitHub task lists for acceptance criteria and Definition of Done.

---

## 5. Linking and dependencies

Use explicit text so the relationship is readable without the sidebar:

```markdown
## Dependencies
- Blocked by: #12
- Blocks: #15, #16
```

GitHub's native relationships are also set, so the sidebar and the "blocked" banner work:

- every module tracking issue is the **parent** of its task issues, and each task is a **sub-issue** of exactly one tracking issue;
- every `Blocked by` entry is a native **blocked-by** link on the blocked issue.

The text section and the native links must agree. When a dependency changes, update `issues.json`, then resync (see §9).

When a dependency closes, update the blocked issue. Do not start work on a blocked issue.

---

## 6. Branch and commit convention

Branch:

```text
feat/M01-02-config-model
fix/M04-05-timeout-boundary
test/M06-01-streaming
chore/M00-03-ci
```

Commit:

```text
feat(config): define typed configuration model

Refs #7
```

Conventional Commits are required. One logical change per commit.

---

## 7. Pull request convention

**One pull request per issue.** A PR covers exactly one issue ID.

- Title: `<ID>: <imperative title>`.
- Base: `main`, or the previous issue's branch when stacking.
- Body: use `.github/pull_request_template.md`, and complete every section.
- Close with `Closes #N`. Do not use `Refs #N` for work that is finished.
- Include the `Assisted-by:` trailer when AI assistance was material.
- Keep the diff within the change budget; split otherwise.

### Required PR content

1. **The issue's tests.** If the issue lists tests, the diff contains them. A PR that implements behavior without the tests its issue names is incomplete.
2. **An acceptance table.** One row per acceptance criterion, with the exact command or test that proves it and the observed result. Do not tick a box without evidence.
3. **An honest gap list.** Anything not done, with the reason and the follow-up issue.

Example acceptance table:

```markdown
| Criterion | Evidence | Result |
|---|---|---|
| Missing file returns a typed error | `reports_a_missing_file_as_not_found` | PASS |
| Unknown field is distinct from syntax | `reports_an_unknown_field_as_its_own_error` | PASS |
```

### Closing rule

An issue is closed **only** by a merged pull request containing `Closes #N`. Do not close an issue by hand, and do not close it because the work is committed on a branch.

Local commits are not evidence. A branch can be lost, unpushed work has no review, and "`cargo` passed on my machine" is not the same as CI passing on the merge target. Closing on local work also unblocks downstream issues against code that nobody has approved.

If an issue was closed prematurely, reopen it and record why.

### Exception

An issue whose requirement was already satisfied before it was opened cannot produce a PR. Close it with the evidence attached and state that no files changed. Record the exception in the close comment, because the audit trail otherwise looks like an unexplained gap.

### Stacked PRs and issue closure

GitHub creates the automatic closing link only when the PR targets the repository's **default branch**. Measured on this repository:

| PR | Base | `closingIssuesReferences` |
|---|---|---|
| #40 | `main` | `#3` (linked) |
| #41 | `feat/M00-01-crate-skeleton` | empty |
| #42 | `feat/M01-02-config-model` | empty |

A PR stacked on another feature branch therefore merges **without closing its issue**. Manage it in this order:

1. Merge parent first, following the dependency graph.
2. Retarget the child PR to `main` once its parent has merged. Its diff stays scoped to its own issue, because the parent's commits are now on `main`.
3. Before merging, confirm the link exists:

   ```bash
   gh pr view <N> --json baseRefName,closingIssuesReferences
   ```

   `closingIssuesReferences` must contain the issue ID. If it is empty, the issue will not close.
4. After merging, confirm the issue closed:

   ```bash
   gh issue view <N> --json state
   ```
5. If the issue did not close, fix the PR link or retarget and merge again. Never close it by hand.

### Dependency lifecycle

`blocked by` is informational. GitHub does not prevent merging a PR whose issue is blocked, so the graph is only as correct as the merge discipline behind it.

- An issue is blocked while any issue it is `blocked by` is open.
- Merging a blocker's PR closes that blocker, which satisfies the link automatically.
- Do not remove `blocked by` links by hand. They record why the order existed.
- Do not merge an issue's PR while the issue is still blocked, unless the graph itself is wrong; fix the graph first and record why.

Reconcile drift before starting a work session:

```bash
# Closed issues with no merged closing PR — these should not exist.
gh issue list --state closed --limit 500 \
  --json number,closedByPullRequestsReferences \
  --jq '.[] | select((.closedByPullRequestsReferences | length) == 0) | .number'
```

If that prints an issue, reopen it: its work is either unmerged or was closed by mistake.

---

## 8. Project board

Recommended columns:

| Column | Meaning |
|---|---|
| Backlog | Not ready; dependencies open |
| Ready | Dependencies closed; acceptance criteria testable |
| In Progress | One owner; branch exists |
| In Review | PR open; CI running |
| Done | Issue closed and gate passed |

Do not move an issue to Ready while a dependency is open.

---

## 9. Labels, milestones, and issue creation

Everything below is already created in `salmanwnl44/connduit`:

| Artifact | Count | Source |
|---|---:|---|
| Labels | 25 | `issues.json` → `labels` |
| Milestones | 7 | `issues.json` → `modules` |
| Task issues | 30 | `issues.json` → `tasks` |
| Tracking issues | 7 | `issues.json` → `modules` |

The ID → issue number map is [`issue-numbers.json`](issue-numbers.json). Issue numbers start at `#3` because `#1` predates this plan and `#2` was consumed during creation.

Inspect the current state:

```bash
gh auth status
gh label list --limit 200
gh milestone list --state all
gh issue list --state all --limit 500
```

### Changing an issue

`issues.json` is the source of truth. Never edit a generated issue body by hand, and never create an issue that is not in `issues.json`.

1. Edit `docs/implementation/issues.json`.
2. Regenerate bodies from the spec with the resync mode of `create-issues.mjs`. It rewrites every body in place, resolving dependency IDs to `#N`, and never creates duplicates.
3. Update the affected table in `WORK_BREAKDOWN.md`.
4. Commit the spec and the docs together.

New issues are created with `gh issue create --body-file`; existing titles are skipped, so the script is idempotent. Dependency and sub-issue links are applied separately and are also idempotent:

```bash
gh issue edit 23 --add-blocked-by 19,20,21,22   # M04-05 blocked by M04-01..04
gh issue edit 37 --add-sub-issue 19,20,21       # M04 tasks under the M04 tracker
```

To create one issue manually:

```bash
gh issue create \
  --repo salmanwnl44/connduit \
  --title "M01-02: Define typed configuration model" \
  --body-file /tmp/M01-02.md \
  --label module:m01 \
  --label type:feature \
  --label priority:p0 \
  --label area:config \
  --milestone "M01: Configuration"
```

---

## 10. Sync policy

- `issues.json` is the canonical machine-readable spec.
- `WORK_BREAKDOWN.md` is the human-readable summary.
- When an issue changes materially, update both in the same commit.
- Do not create issues that are not in `issues.json`; add them there first.
- Do not delete an issue ID; close it with a reason.
- Close issues through a merged PR, never by hand (see §7).

---

## 11. References

- [`MODULE_MAP.md`](MODULE_MAP.md)
- [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)
- [`TRACEABILITY.md`](TRACEABILITY.md)
- [`issues.json`](issues.json)
- [`issue-numbers.json`](issue-numbers.json)
