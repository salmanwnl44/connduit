# Spike S1: HTTP client pooling, stale reuse, and cancellation

- **Issue:** #84 (M00-02)
- **Date:** 2026-11-30
- **Status:** Complete
- **Evidence:** [`tests/spike_s1_client.rs`](../../../tests/spike_s1_client.rs) — 4 passing tests

## Questions

1. Does one client reuse connections for sequential requests?
2. What happens when the server closes an idle connection between requests?
3. Does cancelling a request leave the client usable?
4. Can a refused connection be distinguished from a timeout?

## Method

A local TCP backend counts accepted connections and can close after each response.
The production client (`forwarding::build_client`) drives every case. No public
internet, no sleeps except the explicit 100 ms cancellation window.

## Findings

| Claim | Measured |
|---|---|
| Three sequential requests reuse **one** connection | `sequential_requests_reuse_one_connection`: connection count = **1** |
| A server that closes after each response forces a new connection, and the caller sees no error | `a_server_closed_connection_is_replaced_transparently`: count = **2** for 2 requests, both `200` |
| Cancelling a request leaves the client usable | `cancelling_a_request_leaves_the_client_usable`: the timed-out request fails, the next request returns `200` |
| A refused connection is reportable as a connect failure | `a_refused_connection_is_distinguishable_from_a_timeout`: `error.is_connect() == true` |

## What this means for v0.1.0

**1. The client's pooling does not bound in-flight requests.**
The pool reuses connections; it does not limit concurrency. Global and
per-upstream in-flight limits must be our own semaphores (`limits`), not client
configuration. S5 covers their semantics.

**2. Stale-connection recovery is a race, not a mode.**
The client already replaces a connection the server closed *while idle*. The case
the contract cares about is narrower: the server closes between the moment a
pooled connection is checked out and the moment the request is written. That
surfaces as a transport error, so the single retry must be implemented by us, must
be counted, and must never apply after the body was consumed.

**3. Cancellation does not require client surgery.**
A dropped request future leaves the client healthy. Permits can therefore be
released by `Drop` without resetting or rebuilding the client.

**4. Failure classification is possible without parsing strings.**
`is_connect()` distinguishes a refused connection from other transport errors.
Mapping is: connect failure → `502`; our TTFB deadline expiry → `504`. The deadline
must be ours, because the client's total timeout would also cover body streaming.

## Consequences for implementation

- `upstream` owns one `Client` and exposes `execute` plus a classified error enum
  (`Connect`, `Transport`, `Timeout`), not a raw `reqwest::Error`.
- `limits` owns all concurrency control; `upstream` does not configure pool
  limits to enforce capacity.
- The retry lives in `upstream` with an explicit precondition check, and increments
  a counter in `telemetry`.

## Not answered here

- Exact pool-size defaults per host, under load. Deferred: capacity is bounded by
  our semaphores, so the pool size is an efficiency question, not a correctness one.
- Behaviour under HTTP/1.0 upstreams. Out of scope: upstreams are HTTP/1.1.
