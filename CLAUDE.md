# Claude Code Instructions

The binding contract for AI agents in this repository is [`AGENTS.md`](AGENTS.md). Read it before the first edit, then read the task-specific documents it lists.

Do not duplicate rules here. If a rule needs to change, change `AGENTS.md` through a pull request.

Quick start:

1. [`AGENTS.md`](AGENTS.md) — workflow, non-negotiables, handoff format.
2. [`SECURITY.md`](SECURITY.md) — data handling and security boundaries.
3. [`docs/engineering/QUALITY_GATES.md`](docs/engineering/QUALITY_GATES.md) — what must pass.
4. The relevant `DESIGN.md`, ADR, or module documentation for the task.

`DESIGN.md` is populated and normative. It points at the released v0.1.0 pack;
read it before changing behaviour, and do not invent behaviour it does not
specify. The bootstrap-era note in
[`docs/engineering/BOOTSTRAP_AUDIT.md`](docs/engineering/BOOTSTRAP_AUDIT.md)
describes the repository at audit time, not today.
