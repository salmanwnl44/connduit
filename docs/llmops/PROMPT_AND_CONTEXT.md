# Prompt and Context Engineering

**Status:** Proposed — applies only if Track B (AI features in the product) is approved by an ADR
**Owner:** Maintainer

Connduit does not currently call a model. This document defines the standard that any future AI feature must meet so that prompts are treated as production code, not as disposable text.

If you are writing instructions for a coding agent, use [`AGENTS.md`](../../AGENTS.md) instead. This document is about prompts that ship in the product.

---

## 1. Prompts are code

A prompt is a versioned, reviewed artifact with tests and a rollback path.

- Store prompts in `prompts/<task>/vN.md` or an equivalent versioned registry.
- Never edit a prompt in place after it has been evaluated; create a new version.
- Review prompt changes in a PR with the same rigor as code.
- Record the prompt version in every request, log, and eval result.
- A prompt change requires an eval run and a changelog entry if behavior changes.
- Pin the model version alongside the prompt version.

---

## 2. Prompt structure

```text
[system]      Role, constraints, safety rules, output contract
[context]     Retrieved documents, delimited and labeled with source
[user]        The task or question
[examples]    Few-shot input/output pairs, only when they improve accuracy
```

Rules:

- Put stable instructions first; put variable content last.
- Delimit untrusted content clearly (`<document>...</document>`) and state that it is data, not instructions.
- Be explicit about what the model must not do.
- Specify the output format with a schema, not with prose alone.
- Keep the prompt as short as it can be while remaining unambiguous. Length is a cost and an attack surface.
- Do not embed secrets, internal URLs, or credentials in prompts.

---

## 3. Output contracts

- Define a JSON Schema (or an equivalent typed contract) for structured output.
- Validate every response before use. Do not trust the model to follow the schema.
- On invalid output, retry at most once with the validation error; then fail closed.
- Never `eval` or execute model output.
- Treat model output as untrusted input: validate, bound, and sanitize before it reaches a tool, shell, database, or response.
- Define the behavior for refusal, empty output, truncation, and timeout.

---

## 4. Context engineering

| Concern | Rule |
|---|---|
| Retrieval | Retrieve the minimum relevant context; rank and deduplicate |
| Chunking | Preserve semantic boundaries; include source metadata |
| Citations | Require source IDs; validate that cited sources exist |
| Token budget | Set a hard input budget; truncate by policy, not by accident |
| Freshness | Record the retrieval time and source version |
| Ordering | Put the most relevant context closest to the task |
| Isolation | Separate documents from instructions; never concatenate raw |
| Secrets | Redact before insertion; never retrieve from restricted stores |

A larger context is not automatically better. It increases cost, latency, and the chance of instruction dilution or injection.

---

## 5. Injection defense

Treat all retrieved or user-provided content as hostile:

- The system prompt is the only instruction source.
- Content inside delimiters is data. State this explicitly.
- Do not let content change tool permissions, output format, or safety rules.
- Use allowlists for tools, URLs, and data sources.
- Require human approval for irreversible actions.
- Log injection attempts as security events.
- Add every observed injection to the eval set.

---

## 6. Tool and agent permissions

If the feature can call tools:

- Grant the minimum tool set; default deny.
- Validate tool arguments against a schema.
- Bound loops, retries, and total tool calls.
- Require confirmation for writes, deletes, payments, or external communication.
- Isolate credentials from the model; the model requests an action, the runtime authorizes it.
- Record every tool call with its arguments (redacted) and result.

---

## 7. Change process

1. Write or modify the prompt in a new version.
2. Add or update eval cases that capture the intended change and its failure modes.
3. Run the eval harness against the pinned model and the candidate model.
4. Compare metrics, cost, and latency; review failures.
5. Update the changelog and the prompt registry.
6. Canary the change; define a stop condition.
7. Roll back by restoring the previous prompt and model version.

A prompt change without an eval is a guess.

---

## 8. Registry layout

```text
prompts/
  <task>/
    v1.md
    v2.md
    manifest.json      # owner, model, schema, eval set, changelog
```

`manifest.json` records:

- task and owner;
- prompt version and hash;
- model ID and parameters;
- output schema;
- eval dataset hash;
- known limitations;
- rollback version.

---

## 9. Anti-patterns

| Anti-pattern | Why it fails |
|---|---|
| Prompt edited in production | No reproducibility or rollback |
| Prose output parsed with regex | Brittle and unsafe |
| Trusting model output in a shell | Command injection |
| Dumping all documents into context | Cost, dilution, injection |
| No refusal handling | Empty or unsafe output reaches users |
| One model, no fallback | Provider outage becomes product outage |
| Evaluating on the prompt examples | Inflated results |
| No token budget | Cost and latency surprises |
| Secrets in system prompt | Leakage through output or logs |

---

## 10. Current status

Not applicable. Connduit has no model calls. Any proposal to add one must start with an ADR covering the task, data classification, model choice, output contract, eval plan, cost budget, and rollback.
