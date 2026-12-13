# Observability

**Status:** Binding
**Owner:** Maintainer
**Scope:** logs, metrics, traces, health checks, SLOs, and alerting for Connduit.

If an operator cannot tell what the gateway is doing, the gateway is not operable. Observability is designed with the feature, not added after an incident.

---

## 1. Signals

| Signal | Purpose | Backend (proposed) |
|---|---|---|
| Structured logs | Discrete events, errors, lifecycle | JSON to stdout, collected by the platform |
| Metrics | Rates, latency, saturation, errors | Prometheus-compatible endpoint |
| Traces | Per-request timing and causality | OTLP, W3C `traceparent` |
| Health | Liveness and readiness | HTTP endpoints |
| Profiles (optional) | CPU and memory diagnosis | On-demand, not always-on |

The exact exporters are an open decision in `ARCHITECTURE.md`. The field contract below applies regardless of backend.

---

## 2. Logging

### 2.1 Format

- One JSON object per line to stdout. No multi-line messages.
- UTC timestamps in RFC 3339 with milliseconds.
- Stable field names; do not rename fields casually.
- `level`, `timestamp`, `target`, `message`, `request_id`, `route_id`, `upstream_id`, `upstream_target`, `status`, `duration_ms`, `error_code`.

`upstream_target` is the origin URL of the target that selection chose for the
request, and `-` where no target was chosen. It is a log field and never a
metric label; see section 3.3. `target` is the emitting module, which is why
the selected target is not called that.

A request that failed over to another target (ADR-0022) names **one** target,
the one the reported outcome belongs to: the target that served it when the
second attempt succeeded, and the target of the last attempt when both failed.
It is not a list, and the target it failed over *from* is not reported. Use
`retries_total` and the `forwarded_after_retry` outcome to see that a second
attempt happened at all.

### 2.2 Levels

| Level | Use |
|---|---|
| `error` | Request failed in a way that needs attention; startup failure; invariant violation |
| `warn` | Degraded behavior, retry, limit approached, deprecated config |
| `info` | Lifecycle: start, ready, shutdown, config loaded (redacted) |
| `debug` | Diagnostic detail, disabled by default in production |
| `trace` | Per-step detail, never enabled in production without sampling |

### 2.3 Rules

- **Never log** authorization headers, cookies, API keys, session IDs, full request bodies, or query strings that may contain tokens.
- Redact at the logging boundary, not at each call site. One redaction function, tested.
- Log a failure once, at the boundary. Do not log and re-log as the error propagates.
- Do not log per-byte or per-header events in the hot path.
- Do not use user-controlled values as metric labels or log field keys.
- Include a correlation ID on every request-scoped event.
- Errors include a stable `error_code`; messages may change, codes may not.
- A request outcome is one of a fixed, enumerated set (`Outcome` in
  `src/telemetry/counters.rs`), so no request can create a new series. A new
  outcome is appended to the enum, never inserted: the discriminant is the
  counter index and `Outcome::ALL` fixes the order `/stats` reports. The newest
  is `client_too_slow`, for a connection cut by the response throughput floor
  (ADR-0023).

### 2.4 Example

```json
{
  "timestamp": "2026-11-26T12:34:56.789Z",
  "level": "warn",
  "target": "connduit::forwarding",
  "message": "upstream request timed out",
  "request_id": "01J...",
  "route_id": "api-v1",
  "upstream_id": "api-primary",
  "upstream_target": "http://127.0.0.1:3001/",
  "phase": "ttfb",
  "duration_ms": 3001,
  "error_code": "UPSTREAM_TTFB_TIMEOUT"
}
```

---

## 3. Metrics

### 3.1 Naming

`connduit_<subsystem>_<name>_<unit>` in Prometheus snake_case:

- `connduit_http_requests_total`
- `connduit_http_request_duration_seconds`
- `connduit_http_response_bytes_total`
- `connduit_upstream_connect_duration_seconds`
- `connduit_upstream_pool_connections`
- `connduit_upstream_retries_total`
- `connduit_inflight_requests`
- `connduit_open_file_descriptors`
- `connduit_config_reload_total`

### 3.2 Required labels

| Label | Cardinality | Notes |
|---|---|---|
| `method` | ~9 | Normalized method |
| `route` | bounded | Route ID, not raw path |
| `status_class` | 5 | `2xx`, `3xx`, `4xx`, `5xx` |
| `upstream` | bounded | Upstream ID, not address |
| `result` | bounded | `ok`, `timeout`, `connect_error`, `protocol_error` |

### 3.3 Cardinality rules

- Never label by raw path, user ID, IP address, header value, or request ID.
- Never label by **upstream target**. The number of targets is configuration,
  so a per-target label makes cardinality grow with the config file. The
  chosen target is reported in the access log (`upstream_target`), which is
  per request and already unbounded; the counters stay a fixed array of
  outcomes.
- Cap the number of routes and upstreams; reject configuration that exceeds the cap.
- Use histograms with explicit buckets tuned to the SLO, not default buckets.
- Aggregate high-cardinality dimensions in logs, not metrics.

### 3.4 Required metrics

- request rate by route, method, status class;
- request duration histogram by route;
- in-flight requests;
- upstream connect, TTFB, and total duration;
- pool size, checked-out connections, wait time;
- retries by reason;
- open file descriptors;
- configuration load/reload success and failure;
- process CPU and memory (from the runtime or platform).

---

## 4. Tracing

- Propagate W3C `traceparent` and `tracestate`.
- Create a server span for the inbound request and a client span for each upstream attempt.
- Span attributes: `http.request.method`, `url.path` (normalized, no query secrets), `http.response.status_code`, `connduit.route_id`, `connduit.upstream_id`, `connduit.retry.count`.
- Do not record request or response bodies.
- Sample at the head with a configurable ratio; support tail sampling in the collector for errors and slow requests.
- A trace must show where time was spent: receive, normalize, route, pool wait, connect, TTFB, stream.

---

## 5. Health checks

| Endpoint | Semantics | Must not |
|---|---|---|
| `/live` | Process is running and the runtime is healthy | Depend on upstreams or config reload |
| `/ready` | Listener is bound, config is valid, shutdown not started | Depend on upstream availability |

- Health endpoints are served on a separate listener or an internal interface.
- They return a small JSON body with a status and a build identifier.
- They are not authenticated by default, but they must not expose configuration or secrets.
- A failing readiness check removes the instance from rotation; it does not restart the process.

---

## 6. SLOs and error budgets

Proposed until ratified in `DESIGN.md`:

| SLI | Target | Window |
|---|---|---|
| Availability (non-5xx / total) | 99.9% | 30 days |
| Gateway overhead p99 | < 5 ms | 30 days |
| Upstream TTFB p99 | < 250 ms (depends on upstream) | 30 days |
| Configuration load success | 100% | per deploy |

Rules:

- SLOs are measured at the gateway, not inferred from upstream dashboards.
- Every SLO has an error budget and an alert at 50% and 100% burn.
- A burn-rate alert pages; a single spike does not.
- When the budget is exhausted, feature work pauses until reliability is restored.

---

## 7. Alerts

Every alert must be actionable, owned, and linked to a runbook section.

| Alert | Condition (proposed) | Severity | First action |
|---|---|---|---|
| High error rate | 5xx > 5% for 5 min | Page | Check upstream health and recent deploys |
| Latency regression | p99 overhead > 2× baseline for 10 min | Page | Check saturation and pool wait |
| FD exhaustion | > 90% of budget for 5 min | Page | Inspect connection leaks and limits |
| Pool saturation | Wait time p99 > 100 ms for 5 min | Ticket | Review upstream latency and pool size |
| Retry spike | Retries > 1% of requests for 10 min | Ticket | Check stale connection churn |
| Config reload failure | Any failure | Ticket | Validate config; previous snapshot remains active |
| Certificate expiry | < 14 days | Ticket | Rotate certificate |
| Slow-client cuts | `client_too_slow` > 0.1% of requests for 10 min | Ticket | The response throughput floor is cutting real clients: compare with `client_abort`, then lower `limits.min_response_rate`. The 10 s window is fixed (ADR-0023), and what it counts is bytes the socket accepted, below TLS (ADR-0025) |
| Cost anomaly (AI tooling) | > 150% of daily budget | Ticket | See `docs/llmops/OBSERVABILITY_AND_COST.md` |

Alerts must include a link to the runbook, the affected SLO, and the dashboard panel.

---

## 8. Dashboards

Minimum dashboard:

1. **Golden signals:** rate, errors, duration, saturation.
2. **Routing:** requests by route, 404/405 rates, normalization rejects.
3. **Upstreams:** connect latency, TTFB, pool usage, retries, failures by upstream.
4. **Resources:** in-flight requests, FDs, memory, CPU, buffer pool.
5. **Lifecycle:** startups, shutdowns, config loads, build version.
6. **SLO:** burn rate and remaining budget.

Dashboards are code (JSON or a provisioning file) and are reviewed like code.

---

## 9. Redaction and privacy

- Maintain one redaction utility with tests for headers, query parameters, and bodies.
- Redact `Authorization`, `Cookie`, `Set-Cookie`, `Proxy-Authorization`, and any header matching a configured sensitive list.
- Do not log raw query strings by default; log the route and a hash or a redacted form.
- Do not log IP addresses unless required for security and permitted by policy; if required, document retention.
- Treat logs as production data: access-controlled, retained per policy, and deletable.

---

## 10. Incident diagnostics

When paged, an operator should be able to answer within five minutes:

1. What changed? (deploy, config, upstream, traffic)
2. Is the failure global, per route, or per upstream?
3. Is it errors, latency, or saturation?
4. Is the gateway or the upstream responsible?
5. What is the safest mitigation: rollback, drain, limit, or failover?

If the telemetry cannot answer these, the incident review adds a telemetry action item.

---

## 11. Telemetry quality gates

- [ ] Every new error path has a stable error code and a log event.
- [ ] Every new route/upstream dimension is bounded.
- [ ] Every new timeout or limit has a metric.
- [ ] No secret or high-cardinality value is logged or labeled.
- [ ] The dashboard and runbook are updated.
- [ ] The alert (if any) has a runbook link and an owner.
- [ ] Logs are valid JSON and parse in CI.
- [ ] Metrics are registered and exposed in a test.
