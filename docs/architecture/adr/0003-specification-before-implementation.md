# ADR-0003: Specification before implementation

- **Status:** Accepted
- **Date:** 2026-11-26
- **Deciders:** Maintainer
- **Supersedes:** none
- **Superseded by:** none
- **Related:** `DESIGN.md`, `docs/engineering/BOOTSTRAP_AUDIT.md`, `ROADMAP.md`

## Context

The README declares Connduit to be at **Baseline 1.1, frozen for v0.1 implementation**, and names `DESIGN.md` as the normative specification. In the repository, `DESIGN.md` is a zero-byte file added by commit `1f541d3` ("docs: add design baseline v1.1 specification"). The normative behavior — normalization order, route precedence, method selection, header handling, retry conditions, limits, and error contracts — is therefore absent.

At the same time, `src/*.rs` exist as empty placeholders and AI agents are available to generate plausible implementations. Without a rule, the likely outcome is code that encodes guesses, tests that encode the same guesses, and a specification reconstructed after the fact from the implementation. That inverts the source of truth and makes correctness unverifiable.

## Decision

We will not implement observable gateway behavior until the normative specification is restored and ratified.

1. **`DESIGN.md` is the source of truth for behavior.** Code and tests conform to it; it does not conform to them.
2. **No behavior implementation while the spec is missing.** Bootstrap work (documentation, toolchain, CI, manifests) may proceed; routing, forwarding, normalization, limits, and error behavior may not.
3. **Assumptions are explicit.** If the spec is silent, the implementation stops and the gap is escalated. A guess is recorded as an open question, not encoded as behavior.
4. **Tests are derived from the spec.** Each normative requirement maps to at least one test. A behavior without a requirement is either removed or added to the spec through review.
5. **Spec changes are reviewed like code.** A behavior change updates `DESIGN.md` and the tests in the same PR.
6. **Exceptions require an ADR.** A time-boxed spike may be approved to reduce uncertainty, but it is not merged as production behavior and does not establish precedent.

## Consequences

### Positive

- Behavior is reviewable before it is expensive to change.
- Tests verify requirements instead of ratifying guesses.
- AI agents have a clear boundary: they can scaffold, but they cannot invent protocol semantics.
- The project avoids a costly rewrite after the spec is recovered.

### Negative

- Implementation is blocked until the specification is restored.
- Restoring and ratifying the spec takes time and review.
- Some exploratory work must be labeled as a spike and discarded or promoted deliberately.

### Neutral

- The repository can still improve its tooling, documentation, and CI during the block.
- The rule applies equally to humans and agents; it is not an AI-specific restriction.

## Alternatives considered

### Implement from the README summary

- Description: Treat the README's feature list as sufficient specification.
- Why rejected: The README is a summary. It does not define ordering, edge cases, status codes, or limits. Implementing from it would produce plausible but unverifiable behavior.

### Reconstruct the spec from the implementation

- Description: Write code first, then document what it does.
- Why rejected: This makes the implementation self-justifying. Bugs become "specified" behavior, and there is no independent basis for review.

### Proceed with clearly marked TODOs

- Description: Implement with TODO markers where the spec is silent.
- Why rejected: TODOs in protocol code are indistinguishable from defects in production. The gaps are too central to be deferred.

## Validation

- The bootstrap gate in `docs/engineering/BOOTSTRAP_AUDIT.md` remains open until `DESIGN.md` is restored and reviewed.
- Every Phase 1+ PR links to the relevant `DESIGN.md` section.
- A spec-to-test traceability check is added before v0.1.
- Any spike is labeled, time-boxed, and not merged as production behavior.

## References

- `DESIGN.md` (currently empty)
- `README.md` (declares Baseline 1.1)
- `docs/engineering/BOOTSTRAP_AUDIT.md` P0-1
- `ROADMAP.md` Phase 0
- `AGENTS.md` §3 and §14
