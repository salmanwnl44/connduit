# v0.1.0 Support Matrix

This matrix describes the intended v0.1.0 release boundary, not verified build results.

| Area | v0.1.0 target |
|---|---|
| Client protocol | HTTP/1.1 |
| Upstream protocol | HTTP/1.1 |
| Listener TLS | No |
| Upstream TLS | No |
| WebSocket / Upgrade | No; 501 |
| gRPC | No |
| HTTP/2 / HTTP/3 | No |
| CONNECT / TRACE | No; 405 |
| Routes | Deterministic exact/prefix matching |
| Upstreams | Static, one target each |
| DNS | System resolver at connect time |
| Request/response bodies | Streaming |
| Limits | Global and per-upstream in-flight plus bounded request/header/connection resources |
| Health checks | No |
| Load balancing | No |
| General retries | No |
| Stale-connection recovery | Narrow one-time case only |
| Admin | Separate localhost listener; liveness/readiness/read-only stats |
| Hot reload | No |
| Authentication | No |
| Metrics | Initial internal counters; no Prometheus endpoint |
| Distribution | GitHub binaries, container image, npm developer channel |
| Tier 1 binaries | Linux x64 GNU, Linux ARM64 GNU, Linux x64 musl, macOS ARM64 |
| Windows | Deferred to v0.3 or earlier only after demand and CI evidence |
| macOS x64 | Not in initial Tier 1 matrix |

A row becomes a supported claim only after implementation, tests, documentation, and operational verification are complete.
