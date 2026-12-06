# Request framing: what is rejected, and by whom

**Status:** measured on 2026-12-01 against the pinned HTTP stack
**Evidence:** [`tests/framing_tests.rs`](../../tests/framing_tests.rs) — raw-socket tests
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
| HTTP/1.1 without `Host`, an empty `Host`, or a `Host` that is not `host[:port]` | **The handler** | `400 bad_request` | Yes, after the check added in #290 |
| `Content-Length` with `Transfer-Encoding` | The HTTP layer | `Transfer-Encoding` wins, `Content-Length` is removed, the connection is closed after the response | Yes, as amended by ADR-0014 |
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

The same is true of a missing or malformed `Host` (#290). RFC 9112 section 3.2
requires `400` for an HTTP/1.1 request without `Host` and for an invalid value;
the HTTP layer forwards both to the handler. The value is copied into
`X-Forwarded-Host` (and sent as `Host` with `preserve_host`), so the handler
accepts only a name, an IPv4 address, or a bracketed IPv6 address, with an
optional port. That is narrower than the URI grammar on purpose: no real host
name contains `,`, `;`, or percent-encoding. An HTTP/1.0 request may omit
`Host`.

A message carrying both framing headers never reaches the handler with both:
the HTTP layer resolves it first. ADR-0014 records why that is the contract, and
`tests/framing_tests.rs` asserts it in both header orders, so a library upgrade
that changes it fails CI.

## A body on `GET` or `HEAD`

A request body is forwarded whatever the method. A `GET` with
`Content-Length: 5` reaches the upstream as a `GET` with the same length and
the same five bytes (ADR-0015). The gateway does not judge whether a method
"should" have a body; it only refuses to change the message silently.
`tests/request_body_tests.rs::a_get_request_body_is_forwarded_not_dropped`
pins this.

## Parser-level rejections have no JSON body

A request rejected before the handler runs receives the library's own error or a
closed connection. It does **not** receive `{"error":{"code":...}}`. This is
documented in `HTTP_CONTRACT.md` and is a deliberate limitation, not a bug: the
gateway cannot format a response for a message it never parsed.

## Header limits

`limits.max_header_count` and `limits.max_header_bytes` are applied to every
connection (`serve_connections` in `src/lib.rs`):

| Limit | Applied as | Exceeded |
|---|---|---|
| `max_header_count` | Hyper `max_headers` | `431`, connection closed |
| `max_header_bytes` | Hyper `max_buf_size`, the connection's read buffer | `431`, connection closed |

`max_header_bytes` bounds the whole request head: request line plus headers.
The HTTP layer does not accept a buffer below 8192 bytes, so validation rejects
a smaller value. The same buffer carries body reads, so a small cap also means
smaller body chunks; it does not limit the body size.

`tests/framing_tests.rs` asserts both configured limits over raw sockets.
