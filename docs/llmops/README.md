# LLMOps

**Status:** Binding for AI-assisted engineering; proposed for future AI features
**Owner:** Maintainer

This directory governs how AI is used **to build Connduit** and how AI **inside Connduit** would be operated if it is ever added. The project is a Rust API gateway, not an LLM application. Most of this material is therefore about disciplined AI-assisted software engineering, not about serving models.

---

## 1. Two tracks

| Track | Status | What it covers |
|---|---|---|
| **A. AI-assisted engineering** | Active | Coding agents, review assistants, documentation, test generation, incident analysis |
| **B. AI/LLM features in the product** | Not planned | Any future model call, prompt, embedding, or agent inside the gateway |

Track B requires an ADR before any code is written. Until then, no model SDK, prompt, or provider credential belongs in this repository.

---

## 2. Principles

1. **Human accountability.** A named human owns every change. The model is a tool, not an author of record.
2. **Least privilege.** Agents get the minimum access needed for the task; never production credentials or release authority.
3. **Data minimization.** Send only the context required for the task, at the lowest classification the tool is approved for.
4. **Reproducibility.** Record the tool, model, and version used for consequential work. Pin model versions where the vendor allows it.
5. **Evaluation before deployment.** A model, prompt, or tool change is a change to the system and must be evaluated like one.
6. **Provenance.** Disclose AI assistance in commits and PRs.
7. **Cost awareness.** Token spend is a production cost; it has budgets, alerts, and owners.
8. **Security by default.** Treat model output and retrieved content as untrusted input.

---

## 3. Document map

| Document | Purpose |
|---|---|
| [`AI_ASSISTED_DEVELOPMENT.md`](AI_ASSISTED_DEVELOPMENT.md) | Approved uses, context protocol, provenance, verification, review |
| [`MODEL_AND_TOOL_GOVERNANCE.md`](MODEL_AND_TOOL_GOVERNANCE.md) | Data classification, approved tools, vendor review, model changes |
| [`EVALUATION.md`](EVALUATION.md) | How to evaluate AI-assisted code and future AI features |
| [`OBSERVABILITY_AND_COST.md`](OBSERVABILITY_AND_COST.md) | Token, latency, cost, and quality telemetry |
| [`PROMPT_AND_CONTEXT.md`](PROMPT_AND_CONTEXT.md) | Prompt/context versioning and output contracts (Track B) |

The binding agent contract is [`AGENTS.md`](../../AGENTS.md). This directory explains the why and the operating detail; `AGENTS.md` is the enforcement surface.

---

## 4. Applicability

| Activity | Track A applies | Track B applies |
|---|---|---|
| Generating or editing code | Yes | — |
| Writing tests or docs | Yes | — |
| Reviewing a PR | Yes | — |
| Incident analysis | Yes | — |
| Adding an LLM call to the gateway | — | Yes |
| Storing prompts or embeddings | — | Yes |
| Sending repository data to a vendor | Yes | Yes |

---

## 5. Non-goals

- Building a model training pipeline.
- Operating GPU infrastructure.
- Fine-tuning a model for this project.
- Allowing an agent to merge, release, or administer the repository.

If any of these become necessary, they require an ADR and a dedicated design.

---

## 6. Review cadence

- The approved-tool registry is reviewed quarterly and after any vendor change.
- AI-related incidents are reviewed within five working days.
- Evaluation thresholds are reviewed at every phase gate.
- This directory is updated when a new tool, model class, or data classification is introduced.
