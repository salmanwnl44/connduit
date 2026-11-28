# Product Scope — CONNDUIT v0.0.1

## 1. Product

CONNDUIT v0.0.1 is a single-process HTTP reverse proxy. It provides one local HTTP entry point and routes requests to configured backend services.

The first release proves the core gateway path. It does not attempt to be a complete API management platform.

## 2. Primary user story

As a developer running multiple HTTP services, I want to configure path prefixes and backend URLs in one TOML file, then send requests through one local listener.

## 3. Included capabilities

| ID | Capability | v0.0.1 behavior |
|---|---|---|
| P01 | CLI | Start with `--config <PATH>` |
| P02 | Configuration | Parse and validate TOML before binding |
| P03 | Listener | One HTTP/1.1 listener |
| P04 | Routing | Longest matching path-prefix route |
| P05 | Methods | Explicit method allowlist |
| P06 | Upstreams | One HTTP URL per upstream |
| P07 | Forwarding | Preserve method, path, query, status, and permitted headers |
| P08 | Streaming | Stream request and response bodies |
| P09 | Errors | Stable route and upstream error responses |
| P10 | Logs | Structured startup and request outcome logs |
| P11 | Tests | Unit and local integration tests |

## 4. Explicit exclusions

Do not implement in v0.0.1:

- HTTPS listener or upstream TLS.
- Authentication, API keys, JWT, or authorization policies.
- Rate limiting, quotas, or usage accounting.
- Load balancing, multiple targets, retries, circuit breakers, or health checks.
- Caching or request/response transformation.
- WebSockets, CONNECT, TRACE, HTTP/2, HTTP/3, or gRPC.
- Hot reload, file watching, admin API, metrics endpoint, Prometheus, or OpenTelemetry.
- Database, dashboard, plugin system, service discovery, Kubernetes, or distributed control plane.
- npm launcher, platform packages, Docker publishing, installers, or auto-update.

## 5. Fixed v0.0.1 constraints

- One Cargo package, one executable, one process.
- One listener.
- HTTP/1.1 over plaintext TCP.
- HTTP upstream URLs only.
- One target URL per upstream.
- Upstream URLs must be origin-only: scheme, authority, and optional trailing `/`; no base path, query, fragment, or credentials.
- Route matching is path-prefix matching with segment boundaries.
- Longest matching prefix wins.
- Routes explicitly list allowed methods.
- Configuration is loaded once and remains immutable.
- Listener address is required in the config; the supplied example binds to `127.0.0.1:8080`.
- Upstream response-header deadline is fixed at 10 seconds in v0.0.1.
- Request and response bodies are streamed; full-body buffering is prohibited in the proxy path.

## 6. Success criteria

The release is successful when:

1. A clean checkout builds and passes the quality commands.
2. Valid configuration starts the listener.
3. At least two routes reach two different local backends.
4. Route misses return 404.
5. Method mismatches return 405 with `Allow`.
6. Upstream connection failures return 502.
7. Upstream response-header deadline returns 504.
8. Large and chunked bodies are forwarded without collecting the complete body.
9. Tests verify that response chunks can reach the client before the upstream finishes producing the response.

## 7. Release statement

Describe v0.0.1 as an **experimental developer preview for local and controlled environments**. Do not call it production-ready or safe to expose directly to the public internet.
