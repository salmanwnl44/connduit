## Summary

<!-- One paragraph: what changed and why. Link the specification or ADR. -->

## Linked issue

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

## Checklist

- [ ] One logical concern, within the change budget (≤ 400 lines excluding lockfiles/generated).
- [ ] Tests cover new behavior and failure modes.
- [ ] No test was weakened, skipped, or deleted.
- [ ] Public behavior is documented.
- [ ] `CHANGELOG.md` updated for user-visible changes.
- [ ] ADR added for a dependency, architecture, API, or security change.
- [ ] No secrets, PII, debug artifacts, or unrelated reformatting.
- [ ] Security-sensitive code reviewed line by line.

## Screenshots or logs

<!-- Optional. Redact secrets, tokens, cookies, and personal data. -->
