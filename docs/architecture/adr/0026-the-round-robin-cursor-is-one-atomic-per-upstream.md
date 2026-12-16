# ADR-0026: The round-robin cursor is one atomic per upstream

**Status:** accepted
**Date:** 2026-12-16
**Issue:** #398 (M03-03), D08 in `docs/implementation/v0.3.0/WORK_BREAKDOWN.md`, recorded under #403
**Relates to:** ADR-0021 (0.7.0 replaces this selector), ADR-0022 (cross-target fail-over)

## Context

0.3.0 lets one upstream carry several targets and selects between them in
rotation (#380, #398). Where the rotation's position lives is a decision the
single-target gateway never had to make, and the design is silent on it (D08).

Two places it could live:

- **One counter per upstream**, shared by every request that upstream serves.
  Strict rotation, at the cost of one shared cache line on the request path.
- **One counter per connection.** Nothing is shared, but which target a request
  gets then depends on how the client happened to pool its connections.

## Decision

**One `AtomicUsize` per upstream** — `selection::Cursor`, incremented with
`fetch_add(1, Ordering::Relaxed)`.

Three reasons, in the order they settled it.

**1. Strict rotation is what round robin promises.** A gateway configured with
two targets and sending 10,000 requests should send about 5,000 to each,
whatever the client population looks like. A per-connection cursor cannot
promise that.

**2. The contention objection does not survive measurement.** The request path
already performs relaxed atomic increments per request, before selection exists:

    src/telemetry/counters.rs:148   requests.fetch_add(1, Relaxed)
    src/telemetry/counters.rs:156   outcomes[outcome.index()].fetch_add(1, Relaxed)
    src/lib.rs:886                  NEXT_REQUEST_ID.fetch_add(1, Relaxed)

Three per request, plus `SocketProgress` (`src/idle.rs:362`) once per socket
write, which for a streaming response is many. A fourth per-request increment
does not change the shape of anything. (The D08 note said "two"; the count is
three, and the argument is stronger for it.)

**3. A per-connection cursor is not reproducible.** Its distribution is a
function of client keep-alive behaviour rather than of the gateway's
configuration — it cannot be asserted from the gateway's own tests, and two
deployments with identical configuration would distribute differently.

`Relaxed` is correct because the counter orders nothing but itself. No other
memory is published through it, so no acquire/release pairing is needed.

## Consequences

- Two concurrent requests to one upstream take consecutive positions; two
  upstreams rotate independently.
- **The wrap is accepted, not guarded.** `fetch_add` wraps rather than
  panicking, so the sequence survives `usize::MAX`, except that the position
  after it is `0` — which repeats an index whenever the target count does not
  divide 2^64. One repeated target per 2^64 requests. `index_for` documents
  this; nothing defends against it.
- Selection has no notion of health. A target that is down keeps its share of
  the rotation until 0.4.0, so with `N` targets and one down roughly `1/N` of
  requests fail. That is why 0.3.0 is called static redundancy rather than
  fail-over, and it is the limitation ADR-0022's connect-failure fail-over
  partially offsets.
- 0.7.0 replaces this selector with power-of-two-choices least-in-flight and
  weights (ADR-0021). This ADR is the thing that work changes.

## Alternatives considered

**One cursor per connection.** Rejected for reasons 1 and 3. It is cheaper, and
the cost it saves was shown not to matter.

**Randomised selection.** Rejected: it makes no fairness promise at all over
short request counts, and needs a generator per request where this needs one
increment. It is also harder to test — an assertion about rotation becomes an
assertion about a distribution.

## Why this ADR is dated after its decision

`README.md` section 7 lists "ADR after the fact" as an anti-pattern, on the
grounds that it "rationalizes a decision instead of evaluating it". This
document is dated after the code it describes, so the objection has to be
answered rather than ignored.

The evaluation was contemporaneous; only the file is late. D08 in
`docs/implementation/v0.3.0/WORK_BREAKDOWN.md` recorded the question, the
rejected alternative, and the measurement that refuted the alternative's main
argument, before #398 was implemented. What this page does is move that
evaluation to where the ADR index can find it. Nothing in the Decision or
Alternatives sections was reasoned backwards from the implementation, and the
one figure that could have been copied uncritically was checked instead: the
planning note said the request path performed two relaxed atomic increments per
request, and it performs three.

That distinction is the whole of the defence. An ADR written after the fact to
justify a choice nobody weighed is the anti-pattern. An ADR written after the
fact because a weighed choice was filed in the wrong place is bookkeeping, and
leaving it unfiled would not make the record more honest -- it would only make
it harder to find. The release gate that caught this (#403, section 6, gate 1)
is working as intended.
