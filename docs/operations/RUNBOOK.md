# Operations Runbook

**Status:** Baseline — thresholds are proposed until ratified in `DESIGN.md`
**Owner:** Maintainer
**Audience:** On-call operator

This runbook is for the person responding to an alert. It assumes the gateway is deployed and observable. If a step requires information that does not exist, that is a telemetry gap and a follow-up action.

---

## 1. Service overview

| Item | Value |
|---|---|
| Service | Connduit API gateway |
| Criticality | Tier 1 — on the request path for all downstream services |
| Repository | `github.com/salmanwnl44/connduit` |
| Runtime | Rust, async, multi-threaded |
| State | Stateless (no database); configuration is loaded at startup |
| Health | `/live` (process), `/ready` (config + listener) |
| Dashboards | Golden signals, routing, upstreams, resources |
| Logs | Structured JSON to stdout |
| Traces | W3C `traceparent`; OTLP export |

---

## 2. First five minutes

When paged, answer these before changing anything:

1. **What changed?** Recent deploy, config change, certificate rotation, upstream change, traffic spike.
2. **What is the blast radius?** Global, one route, one upstream, one region.
3. **Which signal fired?** Errors, latency, saturation, or a dependency.
4. **Is the gateway or the upstream responsible?** Compare gateway overhead with upstream TTFB.
5. **What is the safest mitigation?** Rollback, drain, limit, failover, or wait.

Record the timeline as you go. Memory is unreliable under pressure.

---

## 3. SLOs (proposed)

| SLI | Target | Window | Alert |
|---|---|---|---|
| Availability (non-5xx) | 99.9% | 30 days | Burn rate > 14.4× for 1h |
| Gateway overhead p99 | < 5 ms | 30 days | > 2× baseline for 10 min |
| Upstream TTFB p99 | < 250 ms | 30 days | > 2× baseline for 10 min |
| Config load success | 100% | per deploy | Any failure |

These are placeholders until ratified. Do not treat them as contractual.

---

## 4. Health checks

```bash
curl -fsS http://127.0.0.1:<port>/live
curl -fsS http://127.0.0.1:<port>/ready
```

| Result | Meaning | Action |
|---|---|---|
| `/live` fails | Process or runtime unhealthy | Restart; inspect crash logs |
| `/live` passes, `/ready` fails | Config invalid, listener not bound, or shutting down | Inspect startup logs; do not restart blindly |
| Both pass, traffic fails | Upstream, network, or routing issue | Check upstream and route metrics |

Health endpoints must not depend on upstreams. A healthy gateway with a broken upstream is still "live and ready"; the error rate tells the real story.

---

## 5. Alert playbooks

### 5.1 High error rate (5xx)

**Symptoms:** `connduit_http_requests_total{status_class="5xx"}` above threshold; user reports.

1. Check the deploy timeline. If a deploy preceded the spike, roll back first, diagnose second.
2. Split by route and upstream. Is it global or isolated?
3. Check upstream health and connect errors. If upstream is failing, the gateway is a victim, not the cause.
4. Check for a config change or certificate expiry.
5. Check saturation: in-flight requests, FD usage, pool wait.
6. If the cause is unknown and impact is high, roll back to the last known-good version.

**Do not:** restart repeatedly without capturing logs; disable limits to "see if it helps".

---

### 5.2 Latency regression

1. Compare gateway overhead (request duration minus upstream TTFB) with the baseline.
2. If overhead is flat and TTFB is up, the upstream is slow. Escalate to the upstream owner.
3. If overhead is up, check pool wait, CPU, lock contention, and allocation pressure.
4. Check for a recent config change that added routes or upstreams.
5. If p99 is isolated to one route, inspect that route's upstream and timeouts.

---

### 5.3 File-descriptor exhaustion

**Symptoms:** `connduit_open_file_descriptors` > 90% of budget; accept errors; `EMFILE` in logs.

1. Confirm the process limit (`ulimit -n`) matches the configured budget.
2. Check for connection leaks: pool checked-out vs. returned, long-lived idle connections.
3. Check upstream half-closed connections and missing timeouts.
4. Reduce in-flight limits temporarily to protect the process.
5. Restart only as a last resort; capture a heap/FD snapshot first if possible.

---

### 5.4 Pool saturation

1. Check upstream latency and error rate. A slow upstream holds connections.
2. Check pool size and wait time. Is the pool too small for the traffic, or is traffic abnormal?
3. Check for connection churn: stale connections, TLS handshake failures, DNS issues.
4. Increase the pool only if the upstream can handle it; otherwise shed load.
5. Verify that retries are not amplifying the load.

---

### 5.5 Memory growth

1. Confirm growth is real and not a sawtooth from allocator behavior.
2. Check in-flight requests and body buffering. A streaming bug can retain bodies.
3. Check pool and buffer bounds.
4. Capture a profile if the tooling is available.
5. If growth is unbounded, roll back and reproduce in staging.

---

### 5.6 Configuration load failure

1. Read the startup error; it should identify the key and the reason.
2. Validate the config against the schema.
3. If reload is supported, confirm the previous snapshot is still active.
4. Fix the config and reload; do not restart into a known-bad config.
5. Add the failing case to the config test suite.

---

### 5.7 Certificate expiry

1. Confirm the expiry date and the affected listener.
2. Rotate the certificate and reload.
3. Verify the served chain and expiry.
4. Confirm the alert resets.
5. Add the rotation to the maintenance calendar.

---

### 5.8 Upstream outage

1. Confirm the upstream is down, not the network path.
2. Check whether failover is configured and whether it is safe to use.
3. If no failover, return a defined `503` with a stable error code; do not retry aggressively.
4. Communicate the dependency outage to the upstream owner.
5. After recovery, verify latency and error rate return to baseline.

---

## 6. Deploy and rollback

### Deploy

1. Confirm the artifact is the reviewed release and the checksum matches.
2. Confirm the config is valid and compatible with the new version.
3. Deploy to one instance or a canary first.
4. Verify `/ready`, error rate, latency, and saturation for the observation window.
5. Promote progressively. Stop on SLO burn.

### Rollback

1. Identify the last known-good artifact and config.
2. Roll back the binary first; config rollback only if the old binary requires it.
3. Verify `/ready` and the golden signals.
4. Record the rollback time and reason.
5. Preserve logs and traces from the failed version before cleanup.

**Target:** rollback decision within 5 minutes; completed within 15 minutes.

---

## 7. Scaling

- Scale horizontally when CPU or in-flight requests are the bottleneck and the upstream can handle more connections.
- Scale the pool only with upstream agreement; a larger pool can worsen an upstream outage.
- Do not scale to compensate for a leak; fix the leak.
- Record the scaling decision and its effect.

---

## 8. Maintenance

- Certificate rotation: before 14 days remaining.
- Dependency updates: weekly review; security updates immediately.
- Config review: before every change; validate in staging.
- Runbook review: quarterly and after every incident.
- Alert review: quarterly; delete alerts nobody acts on.

---

## 9. Escalation

| Situation | Escalate to |
|---|---|
| Gateway defect or crash | Maintainer |
| Upstream outage | Upstream owner |
| Network or DNS | Platform/network team |
| Security incident | Security contact per `SECURITY.md` |
| Data exposure | Security + privacy owner |
| Prolonged outage | Incident commander per `INCIDENT_RESPONSE.md` |

Escalate early. A second pair of eyes is cheaper than a longer outage.

---

## 10. Post-incident

- Preserve logs, metrics, traces, and the exact versions involved.
- Write a timeline before the details fade.
- Follow `INCIDENT_RESPONSE.md` for the postmortem.
- Add a regression test or a telemetry improvement for every actionable finding.
- Update this runbook if a step was missing or wrong.

---

## 11. Known gaps

- SLO thresholds are proposed, not ratified.
- No production deployment exists yet.
- The configuration format and reload semantics are undecided.
- The observability exporter is undecided.

Each gap is tracked in `ARCHITECTURE.md` §14 and `docs/engineering/BOOTSTRAP_AUDIT.md`.
