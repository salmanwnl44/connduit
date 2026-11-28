# HTTP Behavior Contract — CONNDUIT v0.0.1

## 1. Supported protocol

- HTTP/1.1 over plaintext TCP.
- No HTTP/2, HTTP/3, WebSockets, CONNECT, TRACE, or gRPC.
- Methods are accepted only when explicitly listed on the matched route.

## 2. Request target

- Accept origin-form request targets such as `/api/users?id=7`.
- Reject absolute-form request targets at the application boundary if they reach the handler.
- Never use a client-supplied absolute URL to select an upstream.
- Match routes using the path only.
- Preserve the original path and query when forwarding.
- Parser-level malformed messages rejected by Hyper before the handler are outside the gateway JSON error guarantee.

## 3. Routing and methods

A prefix matches itself and descendants at a segment boundary.

| Configured prefix | Request path | Match |
|---|---|---|
| `/api/users` | `/api/users` | yes |
| `/api/users` | `/api/users/7` | yes |
| `/api/users` | `/api/users-old` | no |
| `/api` | `/api/users` | yes |
| `/api` | `/apix` | no |

The longest matching prefix wins. Equal prefixes are rejected at startup. Matching is case-sensitive and uses the raw encoded path without percent-decoding. The root prefix `/` matches all paths. Non-root configured prefixes cannot end in `/`.

A matching path with a disallowed method returns 405 and an `Allow` header containing the configured methods. HEAD and OPTIONS are not implicitly enabled; this keeps route method policy explicit.

## 4. Forwarding

- Preserve method, path, query, and request body.
- Preserve upstream response status and permitted response headers.
- Stream request and response bodies.
- Do not follow redirects.
- Do not retry.
- Do not rewrite paths.
- Upstream URLs are origin-only, so target construction is unambiguous.

## 5. Header policy

Remove:
- `Connection`;
- every header nominated by tokens in `Connection`;
- `Keep-Alive`;
- `Proxy-Authenticate`;
- `Proxy-Authorization`;
- `Proxy-Connection`;
- `TE`;
- `Trailer`;
- `Transfer-Encoding`;
- `Content-Length` (the body adapters do not preserve a declared length);
- `Upgrade`.

Also:
- Do not forward inbound `Host`; the HTTP client sets the upstream authority.
- Remove `Content-Length` and `Transfer-Encoding` when adapting streamed bodies; let the HTTP libraries choose outbound framing.
- Preserve permitted end-to-end headers.
- Append a `Via: 1.1 connduit` entry on forwarded requests and responses.
- Do not interpret incoming `Forwarded` or `X-Forwarded-*` headers as trusted identity.
- Never log Authorization, Cookie, Set-Cookie, or arbitrary header values.

Header filtering must parse the `Connection` value as a list of header-name tokens, not compare the entire value as one string.

## 6. Streaming

The proxy must not aggregate complete request or response bodies.

- Stream the incoming Axum body into the Reqwest request.
- Stream the Reqwest response body into the Axum response.
- Do not use `to_bytes`, `collect`, or equivalent complete-body aggregation in the proxy path.
- A streaming integration test must demonstrate that the client receives an early chunk before the mock backend finishes producing the full response.
- If the upstream body fails after response headers have been sent, terminate the downstream stream. Do not inject a JSON error into the started response.

## 7. Timeout

There is one fixed 10-second upstream response-header deadline.

It starts when the upstream request is dispatched and ends when response headers are available. It includes request transmission and waiting for response headers. It excludes response-body consumption and downstream streaming.

Use `tokio::time::timeout` around the future that executes the Reqwest request and returns the response headers. Do not set Reqwest's total request timeout for this policy because that can include response-body consumption and terminate long-lived streams.

## 8. Gateway errors

| Condition | Status | Code |
|---|---:|---|
| Invalid request target detected by handler | 400 | `bad_request` |
| No matching route | 404 | `route_not_found` |
| Method denied | 405 | `method_not_allowed` |
| Unexpected internal failure | 500 | `internal_error` |
| Upstream transport/protocol failure | 502 | `upstream_error` |
| Upstream response-header deadline exceeded | 504 | `upstream_timeout` |

Gateway-generated errors use `application/json` and this shape:

```json
{
  "error": {
    "code": "upstream_timeout",
    "message": "The upstream did not respond before the deadline"
  }
}
```

Parser-level malformed HTTP may be rejected by Hyper before the handler and is not guaranteed to receive this JSON body. Never expose internal error chains or stack traces.

## 9. Security limitation

This release does not implement authentication, TLS, trusted proxy parsing, egress allowlists, rate limits, request-size limits, or hardened public-edge protections. Bind to loopback for local use and do not expose it directly to untrusted networks.
