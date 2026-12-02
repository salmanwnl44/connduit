# ADR-0012: The observable predicate for the single stale-connection retry

**Status:** accepted
**Date:** 2026-12-02
**Issue:** #116 (M05-06)
**Evidence:** spike S1

## Context

`HTTP_CONTRACT.md` permits **at most one** retry, and only when a reused
connection fails before any response byte and the request body has not been
consumed. Spike S1 measured that the client already replaces connections the
server closed while idle; the remaining case is a race between pool checkout and
the request write.

Two parts of that condition are not observable through `reqwest`:

- whether the failed connection was **reused** from the pool, and
- whether any response byte arrived (an error is returned, not a partial
  response).

## Decision

Retry at most once inside `forward`, when **all** of these hold:

1. the request has no body (`Transfer-Encoding` absent and `Content-Length`
   absent or `0`), so nothing was consumed and the request can be rebuilt;
2. the failure is a transport error (`reqwest::Error::is_request`) — not a
   timeout, not a connect failure, and not the body-limit error;
3. no attempt has been made yet.

The retry rebuilds the request from the method, URI, and filtered headers and an
empty body. Every retry increments a process-wide counter on `Upstream`;
`connduit` logs `forwarded_after_retry` when it succeeds.

## Consequences

- A request with a streamed body is never retried, even if the body was not
  consumed, because the body cannot be replayed. Buffering it would contradict
  the streaming contract.
- A connect failure is excluded: it means the upstream was unreachable, not that
  a pooled connection went stale, and retrying doubles the connect cost.
- The retry is a bounded 2× attempt, never a policy. The counter makes the
  approximation auditable: if the predicate is too broad, the count will show
  retries on connections that were never reused.
- The test suite can force the failure class deterministically (a backend that
  accepts and immediately closes), even though the exact pool race cannot be
  forced from outside the client.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Retry any transport error | Retries outages and body uploads; violates "body not consumed" |
| Buffer bodies to allow retries | Breaks streaming and unbounds memory |
| Fork the client to expose pool reuse | Permanent maintenance for one bit of state |
