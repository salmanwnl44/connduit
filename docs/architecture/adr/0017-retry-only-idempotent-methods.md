# ADR-0017: The stale-connection retry applies only to idempotent methods

**Status:** accepted
**Date:** 2026-12-05
**Amends:** ADR-0012 (the retry predicate)

## Context

ADR-0012 defined the single transparent retry by what can be observed through
the HTTP client: the request has no body, the failure is a transport error
before response headers, and no attempt has been made yet. It did not consider
the method.

The predicate cannot tell a connection that was already dead from one that
died after the upstream received the request. In the second case the upstream
may have acted on it. For a request without a body that is harmless only when
repeating the request is harmless.

`SECURITY.md` section 4.5 already says so: "Retry only idempotent requests ...
Never retry non-idempotent requests implicitly."

## Decision

The retry requires, in addition to ADR-0012's conditions, that the method is
idempotent in the sense of RFC 9110 section 9.2.2: `GET`, `HEAD`, `OPTIONS`,
`PUT`, or `DELETE`. A `POST` or `PATCH` is never retried, with or without a
body.

## Consequences

- A bodyless `POST` that fails before response headers is answered `502`. The
  client decides whether to repeat it, which is the only party that knows
  whether repeating is safe.
- `PUT` and `DELETE` without a body are still retried. An upstream whose `PUT`
  or `DELETE` is not idempotent violates HTTP semantics and should not rely on
  the gateway to protect it.
- The HTTP client's own replay of a request it could not write to a pooled
  connection is unaffected: in that case the request never left the gateway.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Retry only safe methods (`GET`, `HEAD`, `OPTIONS`) | Stricter than the standard and than `SECURITY.md`; loses the recovery for idempotent writes |
| Keep retrying every bodyless request | A state-changing request can be executed twice while the client sees one success |
| Make the method list configurable | A per-route security decision with no demonstrated need; later work if asked for |
