# Request framing: what is rejected, and by whom

**Status:** measured on 2026-12-01 against the pinned HTTP stack
**Evidence:** [`tests/framing_tests.rs`](../../tests/framing_tests.rs) — 7 tests over raw sockets
**Related:** `HTTP_CONTRACT.md` (request framing), issue #97

## Why this exists

`HTTP_CONTRACT.md` requires the gateway to reject duplicate `Host`, conflicting
`Content-Length`, `Content-Length` with `Transfer-Encoding`, obsolete line folding,
and oversized headers. Most of that is the HTTP library's job. Assuming it happens
is not the same as knowing it does, and a proxy that forwards an ambiguous message
is a request-smuggling vector.

## Measured behaviour

| Case | Who rejects | Observed | Contract met |
|---|---|---|---|
| Duplicate `Host` | **The handler** | `400 bad_request` | Yes, after the check added in #97 |
| `Content-Length` with `Transfer-Encoding` | The HTTP layer | Request is parsed, `Content-Length` is dropped, `Transfer-Encoding` wins | Yes — the upstream never sees both |
| Conflicting `Content-Length` values | The HTTP layer | `400` at parse time | Yes |
| Obsolete line folding | The HTTP layer | `400` at parse time | Yes |
| Header block over the read buffer | The HTTP layer | `431`/`400`, connection closed | Yes |
| Malformed method token | The HTTP layer | `400` at parse time | Yes |

## The finding that required code

**The HTTP layer accepts duplicate `Host`.** Before #97, such a request reached the
handler and was proxied, with the upstream receiving whichever value the client
library chose. Two different `Host` values mean two different notions of the target,
which is exactly the ambiguity a smuggling attack needs.

The handler now rejects it:

```rust
if headers.get_all(HOST).iter().count() > 1 {
    return GatewayError::BadRequest;
}
```

It also rejects a message carrying both framing headers, defensively — even though
the HTTP layer currently resolves that case by dropping `Content-Length`. If a
future version changes that behaviour, the handler still refuses the request.

## Parser-level rejections have no JSON body

A request rejected before the handler runs receives the library's own error or a
closed connection. It does **not** receive `{"error":{"code":...}}`. This is
documented in `HTTP_CONTRACT.md` and is a deliberate limitation, not a bug: the
gateway cannot format a response for a message it never parsed.

## Not yet configurable

`max_header_bytes` and `max_header_count` are the HTTP layer's defaults today. Making
them configurable requires building the server on the lower-level HTTP primitives
instead of `axum::serve`, which is a larger change than this issue allows. Wiring
them is tracked by M03-02's validation rules and M02-03's follow-up when the
configuration model lands.

Until then, the defaults are whatever the pinned HTTP stack provides, and the
oversized-header test asserts that *some* bound exists rather than a specific value.
