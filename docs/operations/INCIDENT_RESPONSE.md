# Incident Response

**Status:** Binding
**Owner:** Maintainer
**Goal:** Restore service safely, learn without blame, and prevent recurrence.

An incident is any unplanned degradation of a production service that affects users or violates an SLO. A near miss is handled with the same learning process, without the urgency.

---

## 1. Severity

| Severity | Definition | Response | Communication |
|---|---|---|---|
| **SEV-1** | Full outage, data exposure, or active exploitation | Immediate, all hands | Status page + stakeholder update every 30 min |
| **SEV-2** | Major degradation, one region or critical route | Immediate, on-call + maintainer | Update every 60 min |
| **SEV-3** | Partial degradation, workaround exists | Same business day | Update at milestones |
| **SEV-4** | Minor issue, no user impact yet | Next business day | Ticket only |
| **Near miss** | No impact, but a control nearly failed | Scheduled review | Written note |

When unsure, start one severity higher. It is easier to downgrade than to explain a slow response.

---

## 2. Roles

| Role | Responsibility |
|---|---|
| **Incident commander (IC)** | Owns the timeline, decisions, and communication; does not debug |
| **Operations lead** | Executes mitigation (rollback, drain, scale, config change) |
| **Communications lead** | Updates stakeholders and the status page |
| **Scribe** | Records timestamped actions, hypotheses, and decisions |
| **Subject-matter expert** | Diagnoses the specific subsystem |

For a solo maintainer, one person may hold several roles, but the **scribe** role is never skipped. Write the timeline as you go.

---

## 3. Lifecycle

### 3.1 Detect

- Alert fires, or a user reports an issue.
- Confirm the impact with telemetry, not a single report.
- Assign a severity and an IC.
- Open an incident channel and a timeline document.

### 3.2 Triage

Answer:

1. What is broken, for whom, and since when?
2. What changed recently?
3. Is it the gateway, the upstream, the network, or the configuration?
4. What is the fastest safe mitigation?

Do not debug what you can mitigate. Restore first, diagnose second.

### 3.3 Mitigate

Preferred order:

1. **Roll back** the most recent change.
2. **Drain** the affected instance or route.
3. **Fail over** to a healthy upstream or region.
4. **Shed load** with limits or a defined `503`.
5. **Disable** a feature or route.
6. **Patch forward** only when rollback is impossible and the fix is proven.

Every mitigation is recorded with a timestamp and an expected effect.

### 3.4 Resolve

- Confirm the golden signals return to baseline.
- Keep the observation window open for at least one full traffic cycle.
- Remove temporary mitigations deliberately, one at a time.
- Announce resolution with the current status and known residual risk.

### 3.5 Learn

- Write a blameless postmortem within five working days for SEV-1/SEV-2, and within ten for SEV-3.
- Identify contributing factors, not a single "root cause".
- Assign action items with owners and dates.
- Track them to completion; an unowned action is not an action.

---

## 4. Communication templates

### Initial

```text
[SEV-X] Connduit incident — investigating
Impact: <who/what is affected>
Started: <UTC time>
Current status: <observed symptoms>
Mitigation: <in progress / rolled back / none yet>
Next update: <time>
```

### Update

```text
[SEV-X] Connduit incident — update
Impact: <unchanged / improved / worsened>
Actions taken: <timestamped>
Current hypothesis: <if known>
Next step: <action and owner>
Next update: <time>
```

### Resolution

```text
[SEV-X] Connduit incident — resolved
Duration: <start–end UTC>
Impact: <summary and scope>
Cause: <brief, factual>
Mitigation: <what restored service>
Follow-up: <postmortem date and owner>
```

---

## 5. Postmortem

A postmortem is a learning document, not a punishment.

### Required sections

1. **Summary** — what happened, in plain language.
2. **Impact** — users, duration, SLO burn, data exposure (if any).
3. **Timeline** — timestamped events, decisions, and communications.
4. **Contributing factors** — technical, process, and organizational.
5. **Detection** — how it was found; could it have been faster?
6. **Response** — what worked, what slowed it down.
7. **What went well** — preserve good practice.
8. **Action items** — owner, date, and verification.
9. **Lessons** — what changes in the system or process.

### Rules

- **Blameless.** Focus on conditions and controls, not individuals.
- **Specific.** "Add a test for X" beats "improve testing".
- **Bounded.** Three to seven high-value actions; not a wish list.
- **Verified.** An action is done when its effect is demonstrated.
- **Shared.** Publish internally; redact sensitive detail.

---

## 6. Action item quality

| Weak | Strong |
|---|---|
| "Be more careful" | "Add a regression test for `TE.CL` smuggling; fails on v0.1.0" |
| "Improve monitoring" | "Alert when pool wait p99 > 100 ms for 5 min; link to runbook §5.4" |
| "Update docs" | "Add rollback steps to RUNBOOK §6; verify in the next drill" |
| "Fix the bug" | "Reject duplicate Content-Length; add a contract test; close #123" |

Every action has an owner and a due date. Overdue actions are reviewed weekly.

---

## 7. AI-assisted incident analysis

AI tools may summarize logs or suggest hypotheses, subject to the following:

- Redact secrets, tokens, cookies, and personal data before sending anything to a tool.
- Use only a tool approved for the data classification; see `docs/llmops/MODEL_AND_TOOL_GOVERNANCE.md`.
- Treat model output as a hypothesis, not evidence. Verify against logs and code.
- Record the tool and model in the postmortem if it materially contributed.
- Do not let an agent take mitigation actions during an incident without human approval.

---

## 8. Drills

Run a tabletop exercise before the first production release and quarterly thereafter:

- Simulate an upstream outage, a bad config, a certificate expiry, and a smuggling report.
- Verify that the runbook steps are accurate and the alerts fire.
- Measure time to detect, mitigate, and communicate.
- Record gaps and assign actions.

A runbook that has never been exercised is a hypothesis.

---

## 9. Metrics for the process

| Metric | Target |
|---|---|
| Time to detect (TTD) | < 5 min for SEV-1/2 |
| Time to mitigate (TTM) | < 15 min for SEV-1/2 |
| Postmortem completed | Within 5 working days |
| Action items closed on time | ≥ 90% |
| Repeat incidents from the same cause | 0 |

Trends matter more than a single incident. A rising TTM indicates a tooling or process problem.

---

## 10. Escalation contacts

| Area | Contact |
|---|---|
| Gateway maintainer | `@salmanwnl44` |
| Security | Per `SECURITY.md` (private reporting) |
| Upstream owners | Per service catalog |
| Platform/network | Per platform on-call |
| Privacy/legal | Per organization policy |

Keep this table current. An outdated escalation path is an outage multiplier.
