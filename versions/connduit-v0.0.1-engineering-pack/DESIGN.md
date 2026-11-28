# Technical Design — CONNDUIT v0.0.1

> This is the deliberately small v0.0.1 implementation subset of the broader CONNDUIT engineering baseline. It does not delete or replace later-version roadmap requirements.

## 1. Design objective

Build the smallest complete HTTP reverse proxy that proves the product's core value: accept a request, route it to a configured backend, and stream the backend response back to the caller.

Priorities, in order:

1. Correct route selection.
2. Correct HTTP forwarding.
3. Streaming in both directions.
4. Predictable failure behavior.
5. Useful diagnostics and tests.
6. Small implementation surface.

Do not optimize for hypothetical future releases.

## 2. System overview

```mermaid
flowchart TD
    Client["HTTP Client"] --> Listener["Axum HTTP Listener"]
    Listener --> Handler["Proxy Handler"]
    Handler --> Router["Route Matcher"]
    Router -->|No path match| NotFound["404"]
    Router -->|Method denied| Denied["405 + Allow"]
    Router -->|Matched route| Lookup["Upstream Lookup"]
    Lookup --> ClientHTTP["Shared Reqwest Client"]
    ClientHTTP --> Backend["Configured HTTP Backend"]
    Backend --> ClientHTTP
    ClientHTTP --> Handler
    Handler --> Client
```

## 3. Configuration model

The configuration contains three concepts:

- `server`: the one listener address;
- `upstreams`: named HTTP backend origins;
- `routes`: path prefixes, method allowlists, and upstream references.

Routes refer to upstream IDs, not raw URLs. This keeps route selection separate from backend address configuration.

## 4. Routing contract

- Match on the raw encoded URL path only; query strings do not affect route selection.
- Matching is case-sensitive and does not percent-decode the path.
- The root prefix `/` matches every absolute path.
- Configured non-root prefixes must not end in `/`.
- A configured prefix matches itself and descendants at a segment boundary.
- `/api/users` matches `/api/users` and `/api/users/42`.
- `/api/users` does not match `/api/users-old`.
- If several routes match, the longest prefix wins.
- Duplicate route prefixes are rejected at startup.
- Route matching happens before method checking.
- No path match returns 404.
- Path match with a disallowed method returns 405 and an `Allow` header.
- Methods are explicit. HEAD and OPTIONS are not implicitly added; a route must list them if it intends to accept them.
- No path rewriting in this release. The original path and query are forwarded.

## 5. Upstream URL contract

To avoid ambiguous joining rules, v0.0.1 accepts origin-only upstream URLs such as:

- `http://127.0.0.1:3001`
- `http://users.internal:8080/`

Reject upstream URLs containing:
- a non-HTTP scheme;
- credentials;
- a non-root path;
- a query;
- a fragment;
- a missing host.

The upstream request target is the incoming origin-form path and query combined with the configured upstream authority. A client-supplied absolute URL must never choose the upstream.

## 6. Header behavior

Header filtering is centralized.

- Remove standard hop-by-hop headers.
- Remove every header named by tokens in the `Connection` header.
- Also remove the commonly used non-standard `Proxy-Connection` header.
- Do not copy the inbound `Host` header; the HTTP client sets the upstream Host.
- Remove `Content-Length` and `Transfer-Encoding` when adapting streamed bodies; let the HTTP libraries choose outbound framing.
- Preserve permitted end-to-end headers.
- Append a `Via` entry identifying this HTTP/1.1 intermediary on forwarded requests and responses.
- Do not invent or trust `Forwarded` / `X-Forwarded-*` client identity semantics in this version.
- Never log Authorization, Cookie, Set-Cookie, or arbitrary header values.

The implementation must account for the actual behavior of the pinned Axum/Hyper/Reqwest versions. Tests define the observable contract.

## 7. Streaming contract

The proxy must not collect the entire request or response body in memory.

- Convert the incoming Axum body into a stream-backed Reqwest request body.
- Convert the Reqwest response byte stream into an Axum response body.
- Apply backpressure through the streaming body adapters.
- Do not call `to_bytes`, `collect`, or equivalent on complete bodies in the normal proxy path.

If an upstream body stream fails after downstream response headers have been sent, terminate the downstream stream. Do not attempt to replace an already-started response with a JSON error.

## 8. Timeout contract

There is one fixed v0.0.1 timeout: **10 seconds from upstream request dispatch until upstream response headers are received**.

It includes:
- establishing the upstream connection;
- sending the request, including its streamed body;
- waiting for response headers.

It does not include:
- consuming the upstream response body;
- streaming the response to the client.

Implementation rule:
- Use `tokio::time::timeout` around the future that executes the Reqwest request and resolves to response headers.
- Do not configure Reqwest's total request timeout for this behavior. Reqwest's total timeout can include response-body consumption and would truncate long-lived streams.
- Enable Tokio's `time` feature.
- A timeout before response headers maps to 504.
- Other upstream transport errors before response headers map to 502.

This is not an idle timeout or a maximum stream duration.

## 9. Error contract

| Condition | Status | Code |
|---|---:|---|
| Invalid request target detected by application | 400 | `bad_request` |
| No matching route | 404 | `route_not_found` |
| Route matched, method denied | 405 | `method_not_allowed` |
| Unexpected internal failure | 500 | `internal_error` |
| Upstream transport/protocol failure | 502 | `upstream_error` |
| Upstream response-header deadline exceeded | 504 | `upstream_timeout` |

Application-generated errors use a small JSON body. A malformed HTTP message rejected by Hyper before it reaches the Axum handler may receive a framework-generated protocol error or a closed connection; v0.0.1 does not promise a JSON body for parser-level failures.

Never expose raw internal errors, stack traces, filesystem paths, or secrets to clients.

## 10. Startup lifecycle

1. Parse CLI arguments.
2. Read the TOML file.
3. Deserialize into typed configuration.
4. Validate all fields and references.
5. Build the immutable route table and upstream lookup.
6. Construct one shared Reqwest client.
7. Bind the listener.
8. Serve requests.

Invalid configuration or listener bind failure exits non-zero. No partial startup and no silent fallback.

## 11. Concurrency and shared state

- Tokio runs asynchronous tasks.
- Axum accepts and dispatches requests.
- Validated configuration and route data are immutable and shared.
- One Reqwest client is created at startup and shared across requests.
- Do not create a new HTTP client for each request.
- Do not introduce global mutable state or an application-level unbounded queue.

## 12. Logging

Use `tracing` with structured fields.

At startup, log the listener address and config path.

At request completion, log:
- route ID, if matched;
- method;
- response status;
- elapsed time;
- sanitized outcome category.

Do not log full query strings, authorization values, cookies, or arbitrary header values.

## 13. Explicit limitations

This release has no authentication, TLS, trusted-proxy handling, request body size policy, rate limiting, egress allowlist, load balancing, retries, health checks, admin API, metrics endpoint, or hot reload. Bind to loopback by default in the example and do not expose the process to untrusted networks.
