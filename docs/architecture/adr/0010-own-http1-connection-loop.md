# ADR-0010: Own the HTTP/1 connection loop to enforce the client-header deadline

**Status:** accepted
**Date:** 2026-12-01
**Issue:** #111 (M05-01)
**Supersedes:** nothing; extends ADR-0008's dependency set

## Context

`HTTP_CONTRACT.md` requires `timeouts.client_header` to bound the time allowed to
receive a **complete request head**, independently of the upstream deadlines.

`axum::serve` does not expose Hyper's `http1::Builder`, so it cannot set
`header_read_timeout`. Two ways to get the behaviour were considered:

1. **Wrap the accepted stream** and error if no `\r\n\r\n` arrives in time.
2. **Own the connection loop** with `hyper-util` and set
   `header_read_timeout` on Hyper's builder.

Option 1 cannot distinguish a request head from a request body. After the first
head it must either stay armed (and kill long bodies) or disarm permanently (and
leave every later keep-alive request unbounded). Parsing HTTP framing in an I/O
wrapper is reimplementing the parser, which is exactly the risk this project
exists to avoid.

## Decision

Own the HTTP/1 connection loop:

- `LimitedListener` keeps enforcing the connection limit before `accept`.
- Each connection is served by `hyper_util::server::conn::http1::Builder` with
  `header_read_timeout(client_header)`.
- The axum `Router` remains the service, so routing, handlers, and error
  mapping are unchanged.
- `ConnectInfo<PeerAddr>` is inserted per request, so trusted-proxy decisions
  keep working.
- Graceful shutdown is reimplemented: stop accepting, notify every live
  connection through a `watch` channel, call `graceful_shutdown`, then bound the
  join with the existing drain timeout. `StartupError::DrainTimeout` is still
  returned when the bound expires.

## Consequences

- The deadline applies to **every** request head on every connection, not only
  the first, because Hyper owns the request boundary.
- `axum::serve` is no longer used. Its behaviour we relied on (connection limit,
  graceful shutdown, drain bound) is covered by the tests from #96 and #98, which
  continue to run unchanged.
- Upgrades are answered `501` before the connection layer, so the loop does not
  need `serve_connection_with_upgrades`.
- Three crates become direct dependencies: `hyper`, `hyper-util`, and `tower`.
  All three are already in `Cargo.lock` through `axum` and `reqwest`; no new
  transitive crate is added and the MSRV is unchanged.
- No total timeout is introduced: `header_read_timeout` bounds only the head, and
  body streaming is untouched.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| I/O-level head deadline | Cannot find request boundaries without parsing HTTP |
| Keep `axum::serve`, drop `client_header` | Fails the contract; slowloris stays unbounded |
| Fork `axum::serve` | Carries a permanent maintenance burden for one builder call |
