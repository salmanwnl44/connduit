## Summary

<!-- One paragraph: what changed and why. Link the specification or ADR. -->

## Linked issue

<!-- `Closes #N`, or `Refs #N` when this pull request does not close the issue. The `PR description` check fails without one. -->

Closes #

## Type of change

- [ ] `feat` — user-visible behavior
- [ ] `fix` — bug fix
- [ ] `docs` — documentation
- [ ] `refactor` — no behavior change
- [ ] `test` — tests only
- [ ] `perf` — performance improvement
- [ ] `build` / `ci` / `chore` — maintenance

## Behavior

- **Before:**
- **After:**

## Verification

<!-- Exact commands and results. Do not paste invented output. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`
- [ ] `cargo test --all-features`
- [ ] `cargo doc --no-deps --document-private-items`
- [ ] `cargo deny check`
- [ ] `cargo audit`
- [ ] Not run (reason):

## Risk and rollback

- **Risk:**
- **Rollback:**
- **Waits 24 hours** (`SECURITY.md` 4.11: security-sensitive source under `src/`, or a dependency change that does not fix an advisory): yes / no
- **If yes, second reviewer or cooling-off ends at:**
- **If no, why** (documentation, example, test-only, advisory fix, other source):

## Checklist

- [ ] One logical concern, within the change budget (≤ 400 lines of source and tests), or the description says why it is not split.
- [ ] Tests cover new behavior and failure modes.
- [ ] No test was weakened, skipped, or deleted.
- [ ] Public behavior is documented.
- [ ] `CHANGELOG.md` updated for user-visible changes.
- [ ] ADR added for a dependency, architecture, API, or security change.
- [ ] No secrets, PII, debug artifacts, or unrelated reformatting.
- [ ] Security-sensitive code reviewed line by line.

## Screenshots or logs

<!-- Optional. Redact secrets, tokens, cookies, and personal data. -->

<!-- Required, on a line of its own; the `PR description` check fails without it. Replace the whole line with `AI assistance: none` if no AI tool was used. -->

Assisted-by: <tool>/<model>
