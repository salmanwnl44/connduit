# Connduit Engineering Documentation

This directory is the operating system for the project: how decisions are made, how code is written, how quality is proven, and how the service is run. It exists so that a new contributor — human or AI — can make a correct change without asking the maintainer.

---

## Start here

| You are… | Read, in order |
|---|---|
| A new contributor | `README.md` → `CONTRIBUTING.md` → `ARCHITECTURE.md` → `docs/engineering/CODING_STANDARDS.md` |
| An AI coding agent | `AGENTS.md` → `SECURITY.md` → `docs/engineering/QUALITY_GATES.md` → task-specific docs |
| A reviewer | `docs/engineering/CODE_REVIEW.md` → `docs/engineering/QUALITY_GATES.md` → `ARCHITECTURE.md` |
| An operator | `docs/operations/RUNBOOK.md` → `docs/operations/INCIDENT_RESPONSE.md` → `SECURITY.md` |
| A security researcher | `SECURITY.md` → `docs/security/THREAT_MODEL.md` |
| Evaluating AI usage | `docs/llmops/README.md` → `docs/llmops/AI_ASSISTED_DEVELOPMENT.md` |

---

## Document map

### Governance and process

| Document | Purpose | Owner |
|---|---|---|
| [`AGENTS.md`](../AGENTS.md) | Binding contract for AI coding agents | Maintainer |
| [`CLAUDE.md`](../CLAUDE.md) | Claude Code entry point; delegates to `AGENTS.md` | Maintainer |
| [`.github/copilot-instructions.md`](../.github/copilot-instructions.md) | GitHub Copilot entry point; delegates to `AGENTS.md` | Maintainer |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | Human contribution workflow | Maintainer |
| [`CODE_OF_CONDUCT.md`](../CODE_OF_CONDUCT.md) | Community standards | Maintainer |
| [`SECURITY.md`](../SECURITY.md) | Disclosure, secure development, operator hardening | Maintainer |
| [`ROADMAP.md`](../ROADMAP.md) | Phase gates and exit criteria | Maintainer |
| [`CHANGELOG.md`](../CHANGELOG.md) | User-visible change history | Maintainer |

### Architecture and decisions

| Document | Purpose |
|---|---|
| [`DESIGN.md`](../DESIGN.md) | Normative protocol and behavior specification (**currently empty — blocker**) |
| [`ARCHITECTURE.md`](../ARCHITECTURE.md) | Component model, invariants, dependency rules |
| [`docs/architecture/README.md`](architecture/README.md) | How the design documents fit together |
| [`docs/architecture/adr/`](architecture/adr/README.md) | Architecture decision records |
| [`docs/security/THREAT_MODEL.md`](security/THREAT_MODEL.md) | Assets, trust boundaries, threats, mitigations |

### Engineering standards

| Document | Purpose |
|---|---|
| [`docs/engineering/QUALITY_GATES.md`](engineering/QUALITY_GATES.md) | What must pass, at which stage, with which evidence |
| [`docs/engineering/CODING_STANDARDS.md`](engineering/CODING_STANDARDS.md) | Rust style, error handling, async, dependencies, unsafe |
| [`docs/engineering/TESTING_STRATEGY.md`](engineering/TESTING_STRATEGY.md) | Test layers, determinism, coverage, fuzzing, load |
| [`docs/engineering/CODE_REVIEW.md`](engineering/CODE_REVIEW.md) | Review rubric, severity, AI-generated code policy |
| [`docs/engineering/OBSERVABILITY.md`](engineering/OBSERVABILITY.md) | Logs, metrics, traces, SLOs, redaction |
| [`docs/engineering/RELEASE_ENGINEERING.md`](engineering/RELEASE_ENGINEERING.md) | Versioning, release checklist, rollback, supply chain |
| [`docs/engineering/BOOTSTRAP_AUDIT.md`](engineering/BOOTSTRAP_AUDIT.md) | Current repository gaps and blocking actions |

### AI / LLMOps

| Document | Purpose |
|---|---|
| [`docs/llmops/README.md`](llmops/README.md) | Scope and principles for AI in this project |
| [`docs/llmops/AI_ASSISTED_DEVELOPMENT.md`](llmops/AI_ASSISTED_DEVELOPMENT.md) | Approved uses, context protocol, provenance, verification |
| [`docs/llmops/MODEL_AND_TOOL_GOVERNANCE.md`](llmops/MODEL_AND_TOOL_GOVERNANCE.md) | Approved tools, data classification, vendor review |
| [`docs/llmops/EVALUATION.md`](llmops/EVALUATION.md) | Evaluation for AI-assisted code and future AI features |
| [`docs/llmops/OBSERVABILITY_AND_COST.md`](llmops/OBSERVABILITY_AND_COST.md) | Token, latency, cost, and quality telemetry |
| [`docs/llmops/PROMPT_AND_CONTEXT.md`](llmops/PROMPT_AND_CONTEXT.md) | Prompt/context versioning and output contracts |

### Operations

| Document | Purpose |
|---|---|
| [`docs/operations/RUNBOOK.md`](operations/RUNBOOK.md) | Alerts, diagnostics, rollback, escalation |
| [`docs/operations/INCIDENT_RESPONSE.md`](operations/INCIDENT_RESPONSE.md) | Severity, roles, lifecycle, postmortems |

---

## Document status legend

| Status | Meaning |
|---|---|
| **Normative** | Defines required behavior; conflicts are resolved in its favor |
| **Binding** | Defines required process; deviation needs a recorded exception |
| **Descriptive** | Explains the system; may lag the code and must be updated with it |
| **Proposed** | Not yet ratified; do not treat as a requirement |
| **Deprecated** | Kept for history; superseded by a linked document |

`DESIGN.md` is normative. Everything else either supports it, records a decision, or explains how to verify it.

---

## Precedence

When documents conflict, resolve in this order:

1. `SECURITY.md`
2. `DESIGN.md`
3. Accepted ADRs
4. `ARCHITECTURE.md`
5. `AGENTS.md`
6. `CONTRIBUTING.md` and engineering standards
7. Tool defaults

Stop and escalate on material conflicts. Do not silently pick one.

---

## Maintenance rules

- **Every behavior change updates the document that defines it.** Documentation drift is a defect.
- **Every architectural decision gets an ADR.** If it is not in an ADR, it is not a decision.
- **Every document has an owner and a last-reviewed date.** Review quarterly and after any incident.
- **No orphan documents.** Every file is linked from this index or from a parent document.
- **No duplicated canonical rules.** Link to the source of truth; short summaries with links are allowed.
- **Delete rather than archive.** Git history is the archive; stale docs are worse than missing ones.
- **Write for the next engineer.** Concrete rules, examples, and failure modes beat aspirational prose.

---

## Current blocking gaps

The bootstrap blockers recorded in [`docs/engineering/BOOTSTRAP_AUDIT.md`](engineering/BOOTSTRAP_AUDIT.md) are resolved:

1. `DESIGN.md` is no longer empty. It points at the frozen v0.0.1 specification and states that Baseline 1.1 is not yet defined.
2. The Node scaffolding has been removed; the repository is a Rust crate only.

The audit document is kept as a record of the state at audit time, not as current guidance.
