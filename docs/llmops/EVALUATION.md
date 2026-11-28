# Evaluation

**Status:** Binding for AI-assisted code; proposed for future AI features
**Owner:** Maintainer

"Evaluation" means different things for the two AI tracks. For AI-assisted engineering, the evaluation is the repository's existing test and review system. For AI features inside the product, it is a dedicated harness with datasets, metrics, and release gates.

Do not substitute a model's self-assessment, a demo, or a vibe for either.

---

## 1. Track A — Evaluating AI-assisted code

The unit of evaluation is the **change**, not the model. A change is evaluated by:

| Signal | What it proves | Gate |
|---|---|---|
| Failing test before the fix | The change addresses a real behavior | PR |
| Passing unit/integration/contract tests | The behavior works | PR |
| Property and fuzz tests | Invariants hold beyond examples | PR / pre-release |
| `clippy -D warnings` | No known lint-level defects | PR |
| Coverage delta | New paths are exercised | Advisory, then blocking |
| Mutation testing (critical modules) | Tests detect injected faults | Advisory |
| Human review | Design, security, and operability | PR |
| Benchmark delta | No unexplained regression | `perf/` and pre-release |
| Incident outcome | The change behaves in production | Post-release |

Rules:

- **No LLM-as-judge for correctness.** A model cannot certify that a gateway routes correctly. Tests and humans do.
- **No "the model reviewed it" approval.** Review assistance is input, not sign-off.
- **No aggregate score without per-case evidence.** A percentage hides the one case that matters.
- **Evaluate the diff, not the prompt.** A good prompt does not excuse a bad change.

### 1.1 AI-specific regression checks

For changes generated or substantially edited by an agent, add:

- [ ] A test that fails on the parent commit and passes on the change.
- [ ] A check that no test assertions were weakened.
- [ ] A compile check proving every imported API exists.
- [ ] A dependency diff; any addition has an ADR.
- [ ] A scope diff; no unrelated files.
- [ ] A security review for trust-boundary changes.

---

## 2. Track B — Evaluating AI features

Track B applies only if an ADR adds a model call, prompt, embedding, or agent to the product. The following is the standard it must meet.

### 2.1 Evaluation set design

| Property | Requirement |
|---|---|
| Representative | Covers the real input distribution, not just easy examples |
| Adversarial | Includes injection, malformed input, ambiguity, and edge cases |
| Regression | Every production defect becomes a case |
| Holdout | A set not used during prompt development |
| Versioned | Dataset hash recorded with every result |
| Labeled | Ground truth reviewed by a human |
| Sized | Enough cases to detect a meaningful delta; report confidence |

Minimum: 100 cases for a narrow task; more for open-ended generation. A set that fits in a prompt is a demo, not an eval.

### 2.2 Metrics

Choose metrics that map to user-visible outcomes:

- task success rate;
- exact match or normalized match, where applicable;
- pass@k for generation tasks;
- retrieval recall/precision for RAG;
- groundedness and citation accuracy;
- refusal correctness (refuse when appropriate, answer when appropriate);
- structured-output validity;
- latency p50/p95/p99;
- cost per successful task;
- safety violations.

Do not optimize a single metric in isolation. A model that answers everything has high success and terrible refusal correctness.

### 2.3 LLM-as-judge

Allowed only with guardrails:

- Calibrate the judge against human labels on a sample; report agreement.
- Use a rubric with explicit criteria and examples.
- Randomize order and blind model identity where possible.
- Spot-check a human sample every run.
- Never use a judge as the sole gate for security, safety, or correctness-critical behavior.
- Record the judge model and prompt version.

### 2.4 Reproducibility

- Pin the model version.
- Set temperature to 0 where the task allows; record the value.
- Record the seed if supported.
- Hash the prompt template and dataset.
- Record the harness version and environment.
- Store raw outputs (redacted) for failed cases.

A result that cannot be reproduced is an anecdote.

### 2.5 Release gates

| Gate | Requirement |
|---|---|
| No regression | No primary metric drops by more than the agreed threshold |
| Safety | Zero Critical safety violations; High violations triaged |
| Structured output | ≥ 99% schema-valid, or a documented fallback |
| Latency | p95 within the product budget |
| Cost | Within the per-task budget |
| Human review | A sample reviewed by a human before launch |
| Rollback | Previous model/prompt can be restored within the defined window |

Thresholds are set per feature in the ADR. A change that fails a gate does not ship because it "feels better".

### 2.6 Online evaluation

- Canary a small traffic slice.
- Compare guardrail metrics: error rate, refusal rate, latency, cost, user-reported defects.
- Define a stop condition before launch.
- Keep the previous version warm for rollback.
- Review the canary after a full traffic cycle, not after an hour.

### 2.7 Red teaming

Before launch, test:

- prompt injection through user input and retrieved documents;
- data exfiltration through tool calls or output;
- jailbreaks and policy bypass;
- hallucinated citations or facts;
- unsafe tool invocation;
- resource exhaustion through long inputs or loops.

Findings become eval cases and regression tests.

---

## 3. Harness layout (Track B)

```text
evals/
  datasets/
    <task>/
      cases.jsonl
      manifest.json        # hash, version, owner, classification
  prompts/
    <task>/
      v1.md
      v2.md
  harness/
    run.py                 # or Rust binary; pinned dependencies
    metrics.py
    judge.md               # rubric and calibration notes
  results/
    <date>-<model>-<prompt>/
      summary.json
      failures.jsonl
      environment.json
```

Rules:

- Datasets are versioned and classified; no Restricted data.
- Prompts are code: reviewed, versioned, and never edited in place after a run.
- Results are immutable; a re-run gets a new directory.
- Failures are retained for analysis, redacted as needed.

---

## 4. Statistical discipline

- Report the number of cases and a confidence interval, not just a mean.
- Do not claim an improvement from a difference smaller than the noise floor.
- Use paired comparisons on the same cases where possible.
- Separate "no regression" from "improvement"; both need evidence.
- Beware of benchmark contamination and overfitting to the eval set.

---

## 5. Cost and latency budgets

Every Track B feature defines:

- maximum input and output tokens per request;
- maximum tool calls per request;
- p95 latency budget;
- cost per successful task;
- retry and fallback policy.

A feature that exceeds its budget is a defect, even if quality is high.

---

## 6. Anti-patterns

| Anti-pattern | Why it fails |
|---|---|
| Demo-driven evaluation | A few cherry-picked examples prove nothing |
| LLM judge as sole gate | Correlated bias and no ground truth |
| One aggregate score | Hides critical failures |
| Unversioned prompts | Results cannot be reproduced |
| Evaluating on training examples | Inflated, misleading results |
| Ignoring cost and latency | A quality win that is unshippable |
| No rollback | A bad model change becomes an outage |
| Skipping red teaming | Injection and exfiltration ship silently |

---

## 7. Current status

Track A is active and enforced through `QUALITY_GATES.md`. Track B is not planned; no eval harness exists yet. Adding one requires an ADR that defines the task, data classification, metrics, thresholds, and rollback.
