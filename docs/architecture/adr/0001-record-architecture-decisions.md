# ADR-0001: Record architecture decisions

- **Status:** Accepted
- **Date:** 2026-11-26
- **Deciders:** Maintainer
- **Supersedes:** none
- **Superseded by:** none
- **Related:** `docs/architecture/adr/README.md`

## Context

Connduit makes decisions that are expensive to reverse: the runtime, the HTTP stack, the normalization algorithm, the pooling model, and the error contract. Without a durable record, these decisions are rediscovered in code review, re-litigated in issues, and silently contradicted by later changes. AI coding agents amplify the problem: they optimize for local plausibility and have no memory of prior trade-offs unless the trade-offs are written down.

The repository already uses Conventional Commits and a documentation-first posture. It needs a lightweight, reviewable decision log that does not become a bureaucratic artifact.

## Decision

We will record every expensive-to-reverse architectural decision as an Architecture Decision Record in `docs/architecture/adr/`, following the format and lifecycle in `docs/architecture/adr/README.md`.

- One decision per ADR, numbered sequentially.
- ADRs are proposed in a pull request, reviewed like code, and accepted by the maintainer.
- Accepted ADRs are immutable; a later decision supersedes them with a new ADR.
- Dependency, security, API, configuration-schema, and concurrency decisions require an ADR before implementation.
- Every accepted ADR is linked from the relevant architecture or standards document.

## Consequences

### Positive

- Decisions and their trade-offs are discoverable by humans and agents.
- Review focuses on the decision, not on re-deriving context.
- Rejected proposals are preserved, preventing repeated debate.
- Onboarding and incident analysis have a reliable history.

### Negative

- Small process overhead for each significant change.
- Requires discipline to write before implementation, not after.
- ADRs can go stale if not linked and reviewed.

### Neutral

- ADRs live with the code and follow the same review workflow.
- The format is intentionally short; a five-minute read is the target.

## Alternatives considered

### Decision log in commit messages only

- Description: Rely on Conventional Commits and PR descriptions.
- Why rejected: Commit messages explain a change, not the alternatives and long-term consequences. They are hard to discover and are not reviewed as decisions.

### A single evolving `DECISIONS.md`

- Description: Append decisions to one document.
- Why rejected: It becomes a chronological dump with no stable links, no status, and no supersession model. Individual ADRs are easier to review and cite.

### No formal decision record

- Description: Keep decisions in the maintainer's head and in code.
- Why rejected: This is the failure mode the project is trying to avoid, especially with AI-generated changes.

## Validation

- Every dependency and architecture PR links to an ADR.
- A quarterly review confirms accepted ADRs are still reflected in `ARCHITECTURE.md`.
- A superseded decision is traceable through links in both directions.

## References

- `docs/architecture/adr/README.md`
- `docs/architecture/adr/template.md`
- `ARCHITECTURE.md` §12
