# Model and Tool Governance

**Status:** Binding
**Owner:** Maintainer
**Default posture:** deny. A tool is not approved because it is popular, free, or already installed.

AI tools are third-party processors with access to source code, architecture, and potentially secrets. They are governed like any other supplier with access to production-adjacent systems.

---

## 1. Data classification

| Class | Definition | Examples | Allowed tool class |
|---|---|---|---|
| **Public** | Already public or intended for publication | README, published docs, open issues | Any approved tool |
| **Internal** | Non-public but low sensitivity | Private source, internal docs, roadmap | Approved tool with no-training and retention controls |
| **Confidential** | Sensitive business or security material | Threat model, incident details, credentials-adjacent config | Approved enterprise tool under contract; case-by-case approval |
| **Restricted** | Regulated or highly sensitive | Customer data, secrets, private keys, production credentials | **Never** sent to an AI tool |

Rules:

- Classify before you paste. If unsure, treat as Confidential.
- Never send Restricted data, even to an approved tool.
- Redact logs and traces before analysis.
- Do not use production data to improve a prompt or debug a model.
- A tool approved for Public is not thereby approved for Internal.

---

## 2. Approval record

No tool is approved until a record exists in this table. Add a row through a PR and have it reviewed.

| Tool | Vendor | Approved classes | Model(s) | Retention / training | Owner | Review date |
|---|---|---|---|---|---|---|
| _Example: IDE agent_ | _Vendor_ | _Public, Internal_ | _Pinned model ID_ | _No training; 30-day retention_ | _Maintainer_ | _YYYY-MM-DD_ |

The table is intentionally empty at bootstrap. Use the checklist below to create the first records.

---

## 3. Vendor review checklist

Before approving a tool:

- [ ] Data processing agreement or equivalent terms are available.
- [ ] The vendor states whether inputs are used for training; opt-out is available.
- [ ] Retention period is documented and acceptable; deletion is possible.
- [ ] Data residency meets the project's obligations.
- [ ] Subprocessors are listed and acceptable.
- [ ] Breach notification terms are defined.
- [ ] Authentication supports SSO/MFA and scoped tokens.
- [ ] Audit logs are available for organizational use.
- [ ] The tool can be removed without locking project data in a proprietary format.
- [ ] The vendor has a security contact and a disclosure policy.
- [ ] The model version can be pinned or changes are announced.
- [ ] The tool's own dependencies and extensions are understood.

If any item is unknown, the tool is not approved for Internal or Confidential data.

---

## 4. Model change management

A model upgrade is a behavior change, even when the code is unchanged.

1. **Pin** the model version for consequential work where the vendor supports it.
2. **Record** the model ID in the provenance trailer.
3. **Evaluate** the new version against the relevant eval set before adopting it for security-sensitive or high-volume work. See [`EVALUATION.md`](EVALUATION.md).
4. **Canary** the change on a small scope; compare output quality and failure modes.
5. **Roll back** if the eval delta is negative or unexplained.
6. **Announce** the change in the PR or operations log.

Do not silently upgrade a model used for code review or security analysis.

---

## 5. Access control

- Use a dedicated account or workspace for project work; do not mix personal and project data.
- Grant the minimum scope: read the repository, run tests, edit files. No organization admin.
- Never grant production credentials, cloud control-plane access, package-registry publish tokens, or secret-manager write access.
- Use short-lived tokens and rotate them.
- Revoke access when a tool is retired or a contributor leaves.
- Separate the human's credentials from the agent's; an agent must not inherit the ability to push to protected branches.

---

## 6. Logging and audit

- Record which tool and model were used for consequential changes (provenance trailer).
- Keep tool-side audit logs where available; do not rely on them as the only record.
- Do not log prompt or response bodies by default; they may contain sensitive context.
- If prompts are logged for evaluation, redact secrets and classify the log store accordingly.
- Retain records for the period required by the project's policy; delete on schedule.

---

## 7. Prohibited tools and configurations

- Tools that train on inputs by default with no opt-out, for Internal or above.
- Browser extensions or plugins with broad read access to repositories, unless reviewed.
- "Free" proxies or gateways that forward prompts to unknown providers.
- Agents with unrestricted shell access on a machine holding production credentials.
- Auto-merge bots for security-sensitive paths.
- Any tool that cannot state its retention and training policy.

---

## 8. Exceptions

An exception is time-bound and written:

```markdown
### Exception: <tool / data class>
- Scope:
- Reason:
- Compensating control:
- Expiry:
- Approver:
- Tracking issue:
```

Exceptions for Restricted data are not granted.

---

## 9. Review cadence

- Quarterly: confirm each approved tool still meets the checklist.
- On vendor change: re-review retention, training, and subprocessors.
- On incident: revoke, investigate, and update the registry.
- On new data class: verify the mapping before use.

---

## 10. Current status

| Item | Status |
|---|---|
| Approved tools | None recorded at bootstrap |
| Data classification | Defined above |
| Vendor review | Not yet performed |
| Model pinning | Required for consequential work |
| Audit log | Provenance trailer in commits/PRs |

Until a tool is recorded, restrict it to Public data and non-security-sensitive work. Record the tool before using it on Internal or Confidential material. This is deliberately conservative; it prevents accidental leakage before the first vendor review.
