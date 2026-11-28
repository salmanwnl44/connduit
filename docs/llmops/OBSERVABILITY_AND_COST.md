# AI Observability and Cost

**Status:** Binding for AI-assisted engineering; proposed for future AI features
**Owner:** Maintainer
**Companion:** [`docs/engineering/OBSERVABILITY.md`](../engineering/OBSERVABILITY.md) covers gateway telemetry. This document covers AI usage.

AI usage is production spend and a security surface. It needs the same treatment as any other dependency: measured, budgeted, alerted, and reviewed.

---

## 1. What to measure

### 1.1 Track A — AI-assisted engineering

| Signal | Why | Source |
|---|---|---|
| Tool and model used | Provenance and failure analysis | `Assisted-by:` trailer |
| Sessions per change | Effort and cost attribution | Tool dashboard |
| Tokens in/out | Cost | Tool dashboard |
| Cost per merged PR | Budget and ROI | Tool dashboard + git |
| Agent-reported test runs | Compliance with `AGENTS.md` | PR description |
| Escaped defects with AI involvement | Control effectiveness | Incident review |
| Review time per AI-assisted PR | Hidden cost | PR metrics |

Do not rank individuals by token spend. Use the data to manage budgets, tooling, and process quality.

### 1.2 Track B — AI features

| Signal | Labels | Notes |
|---|---|---|
| `ai_requests_total` | `model`, `prompt_version`, `result` | Result: ok, error, refusal, timeout |
| `ai_tokens_input_total` | `model`, `prompt_version` | Bounded labels only |
| `ai_tokens_output_total` | `model`, `prompt_version` | |
| `ai_request_duration_seconds` | `model`, `prompt_version` | Histogram |
| `ai_cost_total` | `model`, `environment` | Derived from tokens and price table |
| `ai_tool_calls_total` | `tool`, `result` | For agentic features |
| `ai_structured_output_invalid_total` | `prompt_version`, `reason` | Schema failures |
| `ai_cache_hits_total` | `cache_type` | If caching is used |
| `ai_guardrail_violations_total` | `category`, `severity` | Safety and policy |

Never label by user ID, prompt text, raw input, or request ID. High-cardinality data belongs in logs or traces, not metrics.

---

## 2. Privacy and retention

- **Do not log prompt or response bodies by default.** They may contain source code, user data, or secrets.
- If logging is required for evaluation, use a dedicated store with classification, access control, retention, and deletion.
- Redact secrets, tokens, cookies, and personal data before storage.
- Record metadata (model, token counts, latency, outcome) without content.
- Honor the retention policy of the approved tool; do not create a shadow copy in logs.
- Delete eval data on schedule; keep only the minimum needed for regression.

---

## 3. Budgets and alerts

| Budget | Scope | Alert |
|---|---|---|
| Daily token/cost | Per tool / per environment | 50%, 80%, 100% |
| Monthly cost | Project | 50%, 80%, 100% |
| Per-task cost (Track B) | Feature | Exceeds budget for 5 min |
| Per-request tokens | Track B | p95 exceeds budget |
| Agent loop | Per session | Two failed attempts without progress |

Rules:

- Every approved tool has an owner and a monthly budget.
- A 100% alert is a stop condition, not a suggestion.
- Cost anomalies are investigated like latency anomalies: find the cause, not just the bill.
- Budget changes are recorded; do not silently raise a limit to silence an alert.

---

## 4. Tracing and correlation

Track B:

- Create a span for each model call and each tool call.
- Correlate with the application trace via `trace_id`.
- Record model, prompt version, token counts, latency, and outcome as span attributes.
- Do not record prompt or response content in spans.

Track A:

- Link the PR to the tool session where the tool supports it.
- Record the model version in the provenance trailer.
- For incidents, preserve the session metadata (redacted) before it expires.

---

## 5. Dashboards

### Track A

1. Cost by tool and month.
2. Cost per merged PR.
3. AI-assisted PR share and review time.
4. Escaped defects with AI involvement.

### Track B

1. Request rate, error rate, refusal rate.
2. Token usage and cost per successful task.
3. Latency p50/p95/p99.
4. Structured-output validity.
5. Guardrail violations by category.
6. Cache hit rate.

---

## 6. Incident signals

| Signal | Possible cause | First action |
|---|---|---|
| Cost spike | Runaway loop, retry storm, larger context | Stop the job; inspect token counts |
| Latency spike | Provider degradation, larger prompts | Check provider status; enable fallback |
| Refusal spike | Prompt/model change, policy shift | Compare prompt versions; roll back |
| Structured-output failures | Model change, schema drift | Validate schema; pin model |
| Guardrail violations | Injection, adversarial input | Enable blocking; review logs |
| Token growth per request | Context accumulation | Trim history; summarize; cap |

Every signal maps to a runbook entry before launch.

---

## 7. Reporting cadence

- **Weekly (Track A):** spend vs. budget, notable incidents, tool issues.
- **Monthly:** cost per merged PR, escaped defects, review-time trend.
- **Quarterly:** tool registry review, budget reset, eval threshold review.
- **Per release (Track B):** eval delta, cost/latency report, guardrail summary.

Reports are short and decision-oriented. A dashboard nobody reads is not observability.

---

## 8. Current status

Track A is active. No tool is approved yet (see [`MODEL_AND_TOOL_GOVERNANCE.md`](MODEL_AND_TOOL_GOVERNANCE.md)), so there is no production AI spend to report. Track B is not planned and has no telemetry. Adding it requires an ADR and the metrics above.
