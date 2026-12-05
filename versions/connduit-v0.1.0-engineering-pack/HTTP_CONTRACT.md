# v0.1.0 HTTP and Runtime Contract

## Protocol boundary

- HTTP/1.1 only for client and upstream connections.
- Plaintext listener and HTTP upstream URLs in v0.1.0.
- `CONNECT` and `TRACE` return 405.
- Upgrade requests return 501; WebSocket is not partially supported.
- Redirects from upstreams pass through; the gateway does not follow them.

## Routing

- Normalize the path once, then use that same normalized path for matching and forwarding.
- Match path before method.
- No matching path: 404.
- Matching path with disallowed method: 405 plus `Allow`.
- Prefix matching observes segment boundaries and matches the bare prefix.
- Exact matching distinguishes `/a` from `/a/`.
- Prefix matching does not distinguish a trailing slash.
- No automatic redirects.
- Reject encoded slash `%2F`, encoded backslash `%5C`, NUL, and invalid percent encoding.
- Resolve `.` and `..`; do not merge repeated slashes by default.
- `strip_prefix` defaults to false.

## Request framing and headers

- A request containing both `Content-Length` and `Transfer-Encoding` is processed by `Transfer-Encoding` alone: `Content-Length` is removed, the upstream never receives both, and the client connection is closed after the response (ADR-0014, RFC 9112 section 6.3).
- Reject conflicting `Content-Length` values and duplicate `Host` headers. Repeated `Content-Length` headers with the same value count as one (ADR-0014).
- Reject NUL bytes, obsolete line folding, and unsupported transfer codings.
- Do not blindly forward inbound framing headers after the message changes.
- Remove hop-by-hop headers and every header nominated by `Connection`.
- Rewrite upstream `Host` to target authority by default; preserve only when explicitly configured.
- Generate forwarding metadata. Trust inbound forwarding metadata only from configured trusted proxies.
- Always generate a request ID; honor inbound IDs only from configured trusted proxies.
- Never log credentials, cookies, authorization values, or sensitive query values.

## Streaming and deadlines

Bodies stream in both directions; the gateway must not collect/buffer a complete body before forwarding. Backpressure propagates to upstream reads.

Initial timeout values:

| Timeout | Default |
|---|---:|
| `client_header` | 10 s |
| `upstream_connect` | 5 s |
| `upstream_ttfb` | 60 s |
| `read_idle` | 60 s |
| `write_idle` | 30 s |
| `total` | unset |

`write_idle` must be enforced at the I/O layer, not merely around body-frame polling. Avoid a client-wide total timeout that truncates long-lived streams.

Default request body limit: 10 MiB. Known oversized bodies are rejected with 413 before forwarding. Streaming bodies that exceed the cap are aborted; the gateway must not inject a JSON error after response headers have already been sent.

## Capacity

Bound accepted connections, global in-flight requests, per-upstream in-flight requests, upstream queue wait, header sizes/counts, request bodies, and telemetry queue capacity. The default upstream queue wait is zero; capacity rejection returns 503 and `Retry-After`.

## Narrow stale-connection recovery

At most one retry is permitted only when a reused connection fails before any response byte arrives and the request body has not been consumed (or the method has no body). This is not a general retry policy. Verify and account for behavior already built into the selected HTTP client.

## Mid-stream failure

Once response headers are sent, the gateway cannot replace the response with a JSON error. Abort the client connection so the client sees a truncated stream rather than a false successful EOF.
