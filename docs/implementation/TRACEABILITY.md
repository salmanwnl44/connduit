# Traceability — CONNDUIT v0.0.1

**Status:** Implementation baseline
**Scope:** v0.0.1 only
**Module map:** [`MODULE_MAP.md`](MODULE_MAP.md)
**Work breakdown:** [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)

This document proves that every v0.0.1 capability, error code, and invariant has an owner and a verification path. If a row has no issue or no test, the plan is incomplete.

---

## 1. Capability coverage

| Capability | Description | Module | Issues | Verification |
|---|---|---|---|---|
| P01 | CLI `--config <PATH>` | M01, M03 | M01-01, M03-02 | CLI tests, `--help`, missing argument |
| P02 | TOML parse and validation before bind | M01 | M01-02, M01-03, M01-04, M01-05 | Fixture tests for every rule |
| P03 | One HTTP/1.1 listener | M03 | M03-02 | Bind test, request reaches handler |
| P04 | Longest path-prefix routing | M02 | M02-01, M02-02, M02-04 | Table-driven routing tests |
| P05 | Explicit method allowlist | M02 | M02-03, M02-04 | 405 + `Allow` tests |
| P06 | One origin-only HTTP upstream per route | M01, M04 | M01-04, M04-02 | Validation fixtures, URI tests |
| P07 | Preserve method, path, query, status, headers | M04 | M04-02, M04-03, M04-05, M04-07 | Two-backend integration tests |
| P08 | Stream request and response bodies | M04, M06 | M04-04, M04-06, M06-01 | Early-chunk, chunked, large-body tests |
| P09 | Stable route and upstream errors | M05 | M05-01, M05-02 | Error mapping tests |
| P10 | Structured startup and request logs | M05 | M05-03 | Log-field and redaction tests |
| P11 | Unit and local integration tests | M06 | M01-05, M02-04, M04-07, M06-01, M06-02, M06-03 | Full gate |

---

## 2. Error code coverage

| Status | Code | Condition | Issues | Test |
|---:|---|---|---|---|
| 400 | `bad_request` | Invalid request target detected by the handler | M05-01, M05-02 | Integration test for absolute-form/malformed target |
| 404 | `route_not_found` | No configured route matches | M02-03, M05-02 | Routing and integration tests |
| 405 | `method_not_allowed` | Path matched, method denied | M02-03, M05-02 | `Allow` header test |
| 500 | `internal_error` | Unexpected internal failure | M05-01, M05-02 | Fault-injection test |
| 502 | `upstream_error` | Upstream transport/protocol failure | M04-05, M05-02 | Connection-refused test |
| 504 | `upstream_timeout` | Response-header deadline exceeded | M04-05, M05-02 | Delayed-header test |

Parser-level malformed HTTP rejected by Hyper before the handler is outside the JSON guarantee. This is documented in `DESIGN.md` §9 and `HTTP_BEHAVIOR.md` §8.

---

## 3. Invariant coverage

| ID | Invariant | Owner | Verification |
|---|---|---|---|
| I1 | Configuration is validated before the listener binds. | M01, M03 | M01-04, M03-02 |
| I2 | Route matching is deterministic and performs no I/O. | M02 | M02-04 |
| I3 | No client-supplied absolute URL selects an upstream. | M04 | M04-02 |
| I4 | Request and response bodies are streamed, not collected. | M04 | M04-04, M04-06, M06-01 |
| I5 | The 10s deadline covers dispatch through response headers only. | M04 | M04-05, M06-01 |
| I6 | Hop-by-hop and `Connection`-nominated headers are removed. | M04 | M04-03 |
| I7 | No secrets, cookies, authorization values, or full query strings are logged. | M05 | M05-03 |
| I8 | Gateway errors use stable codes and never expose internals. | M05 | M05-01, M05-02 |
| I9 | One Reqwest client is shared for the process lifetime. | M04 | M04-01, M03-01 |
| I10 | No retries, redirects, TLS, auth, metrics, or admin API in v0.0.1. | All | Scope review in every PR |

---

## 4. Specification task coverage

The pack’s `TASKS.md` uses `T001`–`T066`. The mapping is recorded in [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md) §9. Every spec task maps to at least one issue.

New issues added beyond the pack’s task board:

| Issue | Why it exists |
|---|---|
| M05-02 | The pack defines 400 and 500 but its task board did not assign them explicitly. |
| M05-03 | The pack requires structured logs but did not require a log-field/redaction test. |
| M02-04 | The pack’s routing rules include root `/`, case sensitivity, percent-encoding, and trailing slash; the test matrix did not list them explicitly. |
| M04-03 | Header tests for `Host`, `Content-Length`, `Transfer-Encoding`, and request end-to-end headers were implicit. |
| M06-01 | The pack’s 10-second long-stream test needs a paused-time or injectable-clock design to stay deterministic. |

---

## 5. Non-goals

These are explicitly excluded from v0.0.1 and must not receive implementation issues:

- authentication, API keys, JWT, authorization policy;
- TLS listener or upstream TLS;
- rate limiting, quotas, usage accounting;
- load balancing, multiple targets, retries, circuit breakers, health checks;
- caching, request/response transformation;
- WebSockets, CONNECT, TRACE, HTTP/2, HTTP/3, gRPC;
- hot reload, file watching, admin API;
- metrics endpoint, Prometheus, OpenTelemetry, dashboard, database;
- plugin system, service discovery, Kubernetes, distributed control plane;
- npm launcher, platform packages, Docker publishing, installers, auto-update;
- production security or performance claims.

If a request introduces one of these, stop and open a new ADR rather than adding it to a v0.0.1 issue.

---

## 6. References

- [`DESIGN.md`](../../versions/connduit-v0.0.1-engineering-pack/DESIGN.md)
- [`docs/PRODUCT_SCOPE.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/PRODUCT_SCOPE.md)
- [`docs/HTTP_BEHAVIOR.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md)
- [`docs/TEST_PLAN.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/TEST_PLAN.md)
- [`TASKS.md`](../../versions/connduit-v0.0.1-engineering-pack/TASKS.md)
