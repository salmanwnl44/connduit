# Path normalization

**Status:** implemented in `src/routing/normalize.rs`
**Contract:** [`HTTP_CONTRACT.md`](../../versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md) §Routing
**Tests:** `src/routing/normalize.rs` (table + property), `tests/normalization_tests.rs` (end to end)

## One value, used twice

A request path is normalized **once**, and the resulting `NormalizedPath` is
passed to both the route table and the upstream target builder:

```rust
let path = NormalizedPath::parse(request.uri().path())?;
let outcome = routes.resolve(&path, method);
forward(state, request, &path, query, upstream_id).await
```

The newtype is the guarantee: neither function accepts a raw string, so the
route decision and the forwarded target cannot disagree. `tests/normalization_tests.rs`
proves it from outside by sending `GET /api/./users` against a `/api/users`
route: the unnormalized path would be a 404, and the upstream records
`GET /api/users`.

## Rules

| Input | Output | Why |
|---|---|---|
| `/a/./b` | `/a/b` | `.` refers to the current segment |
| `/a/b/..` | `/a/` | `..` removes the previous segment, keeping the slash |
| `/../a` | `/a` | traversal cannot climb above the root |
| `/a//b` | `/a//b` | repeated slashes are **not** merged |
| `/api/us%65rs` | `/api/us%65rs` | percent-encoding is not decoded |
| `/a/%2E%2E/b`, `/a/.%2e/b` | `/b` | an encoded dot is a dot |
| `/a/v1%2E2` | `/a/v1.2` | the same rule inside a segment |

Resolution follows RFC 3986 §5.2.4. The one sequence decoded first is `%2E`:
a dot is an unreserved character, so `%2E%2E` and `..` are the same segment,
and URL libraries resolve it as one. Decoding it before dot segments are
removed keeps the route decision and the forwarded path identical.

As a second guarantee, forwarding compares the path the HTTP client will send
with the normalized path and answers `400` if they differ. That refuses raw
characters a URI may not carry unencoded (`{`, `}`, `^`, `` ` ``, `"`, `<`,
`>`); the same characters percent-encoded are forwarded as written.

## Refused forms

| Form | Status | Reason |
|---|---|---|
| not starting with `/` | 400 | not origin-form |
| `%2F`, `%2f` | 400 | would become a segment boundary |
| `%5C`, `%5c` | 400 | some servers treat `\` as a separator |
| `%00` | 400 | NUL smuggled past the parser |
| raw NUL or `\` | 400 | not permitted in a path |
| `%` without two hex digits | 400 | invalid percent encoding |
| raw `{`, `}`, `^`, `` ` ``, `"`, `<`, `>` | 400 | the client library would re-encode them |

The query string is never normalized or decoded. `?x=%2F` is forwarded as
written.

## Ordering

Normalization runs after the framing checks and before the route lookup, so a
refused path never reaches the upstream. The test asserts the mock upstream
received zero requests while every refused form returned `400 bad_request`.

## Rewriting

When a route sets `strip_prefix = true`, the matched prefix is removed from the
normalized path **after** the route decision:

| Route | Request | Forwarded |
|---|---|---|
| prefix `/api` | `/api/users/7` | `/users/7` |
| prefix `/api` | `/api` | `/` |
| prefix `/api` | `/api/` | `/` |
| prefix `/api` | `/api//users` | `//users` |
| exact `/api/users` | `/api/users` | `/` |
| any, `strip_prefix = false` | unchanged | unchanged |

The query string is carried separately and is never part of the strip or the
normalization. Stripping the root prefix would remove the separator rather than
a segment, so it is a no-op; configuration validation rejects it as a
meaningless combination anyway.

`tests/rewrite_tests.rs` covers each row against a real upstream.
