# ADR-0022: Cross-target fail-over happens on connect failures only

**Status:** accepted
**Date:** 2026-12-10
**Issue:** #360 (Decision 3), #380 (M03-04), D06 in `docs/implementation/v0.3.0/WORK_BREAKDOWN.md`
**Relates to:** ADR-0012 (single stale-connection retry), ADR-0017 (idempotent methods only)

## Context

0.3.0 lets one upstream carry several targets (#376, #378) and selects between
them in rotation (#380). That raises a question the single-target gateway never
had to answer: when a request fails on target A, may it be tried on target B?

Three things constrain the answer.

**The existing retry is deliberately narrow.** `is_retryable_stale`
(`src/lib.rs:1073`) retries exactly one case — a connection taken from the pool
that the upstream had already closed. It excludes connect failures and every
timeout. ADR-0012 fixed the retry at one attempt, and ADR-0017 restricted it to
idempotent methods with no body, because a replay of anything else may perform
an action twice.

**The design already permits more than the code does.** DESIGN:277-279:

> Retries introduced in a later release wrap only target selection,
> connection, request-header send, and response-header acquisition. They
> do not replay arbitrary streamed request bodies.

So retrying around *target selection and connection* is within the design as
written, and the current predicate is more conservative than the design allows.
What the design forbids is replaying a streamed body.

**0.3.0 has no health checking.** Target health arrives in 0.4.0. Until then
rotation is blind: a target that is down receives its share of traffic.

## Decision

**A request whose connection to target A fails may be tried once on target B,
under the restrictions ADR-0012 and ADR-0017 already impose: one additional
attempt, and only when the request has no body and uses an idempotent method.**

Nothing else fails over. In particular a response-header timeout
(`upstream_ttfb`) does **not** move the request to another target.

The reason is the same one that keeps `POST` out of the retry set: a target
that accepted the connection has received the request head, and may have acted
on it. A connect failure is different in kind — the bytes never arrived, so no
side effect can have occurred, which is why it is safe to try elsewhere and why
the design groups it with target selection.

## Consequences

- A target that is down costs idempotent bodyless requests one extra connect
  attempt instead of an error. Everything else — any request with a body, and
  every non-idempotent method — sees the failure.
- **A hung target is not failed over.** One that accepts connections and then
  never answers consumes a full `upstream_ttfb` and returns `504`. This is the
  main gap, and it closes in 0.4.0 when health checking can take such a target
  out of rotation. It is not closed here, because doing so would mean retrying
  a request the upstream may already have acted on.
- Rotation still sends a share of traffic to a dead target, so **0.3.0 must not
  describe multiple targets as redundancy.** It is load spreading with a narrow
  fail-over. #380 (M03-05) carries the documentation requirement.
- The retry budget stays at one attempt per request. Two targets do not mean
  two retries: a request that fails to connect twice is answered, not tried a
  third time.
- No divergence from the design is recorded, because there is none. This
  implements a subset of DESIGN:277-279.

## Alternatives considered

**Fail over on response-header timeouts as well.** Covers the hung-target case,
which is the most common real failure. Rejected: a timeout means the request
head reached the upstream, so the upstream may have acted, and a retry could
perform the action twice. That is the exact hazard ADR-0017 was written to
avoid, and it would be reintroduced for every idempotent request — including
`PUT` and `DELETE`, which are idempotent but not side-effect-free. Health
checking solves the same problem without replaying anything.

**No cross-target fail-over in 0.3.0.** Targets would provide load spreading
only. Rejected as needlessly conservative: the design permits the connect case,
the safety argument for it is sound, and withholding it would leave 0.3.0 with
multiple targets and no benefit when one is refusing connections.

**Treat both targets failing as "no eligible target" and answer `503`.**
Rejected: `502` with outcome `upstream_connect` already says what happened and
is more specific. `no_target` is reserved for a genuinely empty eligible set,
which cannot occur before health checking exists (#380).

**Raise the retry budget to the number of targets.** Rejected: ADR-0012 fixed
the budget at one deliberately, and a budget that grows with configuration
makes the worst-case latency of a request a function of how many targets an
operator wrote down.
