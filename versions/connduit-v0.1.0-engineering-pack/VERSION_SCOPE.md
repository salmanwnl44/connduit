# CONNDUIT v0.1.0 Scope

**Milestone mapping:** the source design's `v0.1 — Working HTTP gateway` maps to the SemVer target `v0.1.0`.

## Product promise

Route configured HTTP requests to configured backends while preserving documented streaming and HTTP behavior.

## Included

1. HTTP/1.1 plaintext client and upstream traffic.
2. One configured public listener.
3. Deterministic route matching, explicit methods, path normalization, and optional prefix stripping.
4. Static upstream definitions with exactly one target per upstream.
5. Hostname resolution at connect time using the system resolver.
6. Request and response body streaming with end-to-end backpressure.
7. Split client-header, upstream-connect, upstream-TTFB, read-idle, and write-idle timeouts.
8. Global and per-upstream in-flight limits, bounded connection/header/body resources, and cancellation.
9. Narrow stale-connection recovery: at most one retry only under the exact conditions in `DESIGN.md`.
10. Stable error taxonomy and generated request IDs.
11. Structured non-blocking JSON logs and bounded initial counters.
12. Separate localhost admin listener with liveness, readiness, and read-only runtime statistics.
13. TOML configuration, strict validation, and `connduit validate`.
14. Graceful shutdown and bounded draining.
15. Mock-upstream test harness and required property/fuzz tests.
16. Docker image and GitHub release binaries.
17. npm developer-channel distribution after the binary release path and packaging spike are proven.

## Explicitly excluded from v0.1.0

- HTTPS listener or upstream TLS configuration.
- HTTP/2 and HTTP/3.
- WebSocket, gRPC, CONNECT, and TRACE support.
- Multiple targets per upstream, load balancing, active health checks.
- General retries, retry budgets, circuit breaking, outlier ejection.
- Dynamic service discovery and DNS TTL/re-resolution policy.
- Safe hot reload and configuration rollback.
- API keys, authentication, authorization, identity rate limiting, and audit events.
- CORS policy support unless explicitly promoted and implemented by a separate approved scope change; the design describes its policy hook and preflight exception, but v0.1 release scope does not list CORS as a committed feature.
- Prometheus endpoint, OpenTelemetry, authenticated admin API, and diagnostics.
- ACME/certificate automation.
- Third-party plugin or extension API.
- Windows support in the v0.1 platform promise. CI still builds and tests Windows as a portability signal, but no Windows release artefact is published (ADR-0006).

## Release discipline

A feature is not supported merely because a type, config field, stub, or design paragraph exists. It must be implemented, tested, documented, and operationally understood. Unknown or later-version configuration fields must be rejected.
