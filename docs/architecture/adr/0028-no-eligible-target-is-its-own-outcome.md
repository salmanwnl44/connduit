# ADR-0028: No eligible target is its own outcome, and its `Retry-After` is the failure window

**Status:** Accepted

**Date:** 2026-12-16

**Issue:** #444 (decisions D19 and D20)

## Context

[ADR-0027](0027-target-health-is-counted-passively.md) decided how a target is
counted unhealthy: one consecutive connect-class failure opens a two-second
window, during which the target is not chosen. It left two consequences for this
record, because both are about the *response* rather than the counting.

When every target in a multi-target upstream is inside its window, there is
nowhere to send the request. v0.1.0's design already reserved a status code for
that case but could not say what the response should carry, because nothing in
v0.1.0 knew when a target might recover.

### What the design already fixes

Three passages govern, and they are easy to read as contradicting each other.

| Source | Text |
|---|---|
| `DESIGN.md:781-782` | "Capacity exhausted, no eligible target, or gateway draining -- 503, optionally `Retry-After`" |
| `DESIGN.md:797` | "A 503 response includes `Retry-After` when a meaningful retry delay is known." |
| `DESIGN.md:253-256` | Pipeline step 10, "Acquire the selected upstream's permit" -- **`503 with Retry-After`**; step 11, "Select an eligible target" -- **`503`** |

The pipeline table shows the no-eligible-target `503` carrying no header, which
reads as a prohibition. It is not one. `:797` states the rule and makes it
conditional on a delay being *known*; `:781` marks the header optional because
whether it is known varies by cause. In v0.1.0 nothing was known about target
recovery -- there was no health state and no multi-target routing -- so step 11
had no value to send and the table records that absence.

ADR-0027 creates the missing knowledge. Under `:797` the header therefore
becomes **required** for this response, not merely permitted, and the pipeline
table describes v0.1.0 rather than constraining v0.4.0. Recording this is the
point: a reader who finds `:256` alone would conclude the opposite.

A fourth passage settles the status code itself. `DESIGN.md:595-596`, inside the
§8.5 health sketch, reads: "If no target is eligible, the default behavior is
fail-closed with 503. An explicit operator-controlled `panic_mode` may permit
fail-open behavior." That sketch is **not live specification** -- it is titled
"Health model in v0.2", the v0.2.0 pack then excluded health checks
(`VERSION_SCOPE.md:19`, `:32`) and `DESIGN.md:89-91` declares health checks
unspecified beyond that pack, which is the freedom [ADR-0027](0027-target-health-is-counted-passively.md)
used to choose a different shape. But on this one point the sketch and this
decision agree independently, which is worth recording rather than discovering
later: **fail-closed is the default, and fail-open is an opt-in that does not
exist yet.**

### What the protocol fixes

RFC 9110 §10.2.3, verbatim:

> Servers send the "Retry-After" header field to indicate how long the user
> agent ought to wait before making a follow-up request. When sent with a 503
> (Service Unavailable) response, Retry-After indicates how long the service is
> expected to be unavailable to the client.

and its grammar:

```
Retry-After = HTTP-date / delay-seconds

delay-seconds  = 1*DIGIT
```

> A delay-seconds value is a non-negative decimal integer, representing time in
> seconds.

Three things follow. The field is **`delay-seconds`**, not the `delta-seconds`
of RFC 7231. Fractions are not expressible -- `1*DIGIT` admits digits only, so a
sub-second remainder must be rendered as a whole number or not at all. And for a
`503` the value is an estimate of *how long the service is expected to be
unavailable*; the stricter "minimum time the user agent is asked to wait"
framing in the same section applies only to `3xx`.

RFC 9110 §15.6.4 adds only that a server "MAY send a Retry-After header field
(Section 10.2.3) to suggest an appropriate amount of time for the client to wait
before retrying the request."

### What the code fixes

`GatewayError` (`src/errors/mod.rs:20`) is a fieldless enum deriving
`Debug, Clone, Copy, PartialEq, Eq`, and its three accessors -- `status`,
`code`, `message` -- all take `self` by value and return `&'static str` or
`StatusCode`. The one existing `Retry-After` is set inside `build`
(`src/errors/mod.rs:140-144`) as `HeaderValue::from_static("1")`, a literal,
with the comment "One second is a small, bounded backoff that does not invite a
storm." So the repository's precedent for this header is a constant, and the
type has no channel for a per-request number.

`Outcome` (`src/telemetry/counters.rs:17-64`) has **18** variants, and
`Outcome::ALL` (`:68`) pins the length. Two of them carry doc comments
explaining that they were *appended rather than grouped* where they would read
better, because `Outcome::index` is the discriminant and `ALL` fixes the order
`/stats` reports ([ADR-0023](0023-minimum-response-throughput.md)).

Also relevant: `src/config/validation.rs:630-635` rejects an upstream with no
targets -- "at least one target is required" -- so a target list is never empty.
The targets exist; they are ineligible.

## Decision

### 1. The header is sent, and its value is the failure window (D19)

The no-eligible-target `503` carries `Retry-After`, and the value is
**ADR-0027's failure window: `2`**.

The correctness constraint is that the value must not be shorter than the time
until some target can be tried again; a client told to retry sooner retries into
the same `503`. Every target's deadline is at most one window ahead of now, so
**the window is an unconditional upper bound on the remaining time** of every
open window, and satisfies the constraint without reading a clock.

The value is **computed from the same constant that defines the window**, not
written as a literal `2`. ADR-0027 D18 puts no knob on the window in 0.4.0, so
the rendered value cannot drift today; deriving it means that when the knob
arrives the header follows without anyone remembering to look here.

`Retry-After: 0` is never sent. The grammar permits it -- `delay-seconds` is
non-negative -- but it asks for an immediate retry, which is the storm the
existing capacity backoff was written to avoid.

### 2. Not the remaining time on the nearest window, in 0.4.0 (D19)

The tighter value -- the time left on whichever target recovers first, rounded
up -- is **rejected for this release, with a written trigger to revisit**.

It is not rejected for being wrong. It is the more precise statement of the same
RFC estimate, and under a longer window it would be the right answer. It is
rejected because of what it costs against what it buys *here*:

- **What it buys.** `delay-seconds` is an integer and the window is two
  seconds, so the remaining time rounded up can only ever be `1` or `2`. The
  entire gain is one second of client wait, on a response that by ADR-0027's
  design persists for at most two seconds.
- **What it costs.** A per-request number cannot travel through a fieldless
  `Copy` enum whose accessors return `&'static str`. Either `GatewayError`
  gains its first data-carrying variant, or the header is set outside `build`
  and the one place that owns this header stops being one place. It also puts a
  clock read on the error path.

**The trigger:** when the window becomes configurable or is raised above a few
seconds, the rounding gain stops being one second and this decision should be
retaken. That is the 0.5.0 knob ADR-0027 D18 defers.

### 3. No eligible target is its own `Outcome` (D20)

A new variant **`Outcome::NoEligibleTarget`**, with the serialized name
`no_eligible_target`, and a matching **`GatewayError::NoEligibleTarget`** whose
`status` is `503` and whose `code` is `no_eligible_target`.

It is not `CapacityExceeded`. #405 says so on the grounds that nothing is full,
which is true, and the operational form of that argument is stronger: the two
conditions demand **opposite operator responses**. Saturation says the limits
are too tight or the deployment is too small; every target inside its failure
window says the backends are broken and the limits are irrelevant. An operator
reading `/stats` has to be able to tell those apart, and one counter cannot.

It is not `UpstreamConnect` either. No connection was attempted.

**This is consistent with ADR-0027 §5, which refused a new variant** for the
lone-target case. That refusal rests on "an outcome names the condition, not the
syscall": a single target refusing connections *is* the connect-refused
condition, observed moments earlier, so it keeps `upstream_connect`. "Every
target in a multi-target upstream is inside its window" is a different
condition from that one and from saturation -- no connection was attempted, and
no individual target's failure accounts for it. The principle is applied here,
not contradicted.

### 4. Appended, as the nineteenth variant (D20)

`NoEligibleTarget` goes at the **end** of `Outcome`, after `ClientTooSlow`,
following the precedent its two predecessors document in their own doc comments.
`Outcome::index` is the discriminant and `ALL` fixes the order `/stats`
reports, so inserting it beside `CapacityExceeded` -- where it would read
better -- renumbers every counter after it.

**#405's count is stale and must be corrected when it is implemented.** The
issue says a new variant would be the 17th; `Outcome::ALL` is `[Outcome; 18]`
as of 2026-12-16. `ClientTimeout` and `ClientTooSlow` arrived in v0.3.0 via
#322 and #407, after #405 was written. `NoEligibleTarget` is the **19th**, and
`ALL` becomes `[Outcome; 19]`.

## Consequences

### Positive

- An operator can distinguish "we are saturated" from "the backends are down"
  on `/stats` without correlating two counters.
- The `Retry-After` value cannot be shorter than the wait it describes, for any
  arrangement of open windows, without the response path reading a clock.
- The apparent conflict between `DESIGN.md:256` and `DESIGN.md:797` is resolved
  in writing, so the next reader of the pipeline table does not conclude the
  header is forbidden on this response.

### Negative

- The value over-states the wait by up to one second when a window is nearly
  expired. That is the deliberate trade in clause 2.
- A nineteenth variant is a nineteenth number in every `/stats` payload,
  including for the deployments that will never see it -- single-target
  upstreams cannot reach this response at all (ADR-0027 §5).
- **A new variant has to be added in more places than are obvious, and that
  list has already drifted.** It touches `Outcome::ALL`, `index`, the name
  mapping, the reverse mapping, and the documents that enumerate outcome names.
  `docs/operations/RUNBOOK.md:97` lists **17** names and omits `client_timeout`,
  which #322 added in v0.3.0 -- evidence that the cost is real and is paid
  carelessly. This ADR's change corrects that line.

### Neutral

- The response stays a `503` with a JSON body in the documented shape; only the
  code, the header and the counter are new.
- Nothing here changes the capacity `503`. Its `Retry-After: 1` is untouched,
  and the two now differ in both code and value, which is intended.

## Alternatives considered

### A constant `2` written as a literal, matching the capacity precedent

Rejected for the reason in clause 1: it is correct today and silently wrong the
moment the window is configurable, and the fix would have to be remembered
rather than inherited. The literal `"1"` on the capacity path is not a model to
copy; it is a thing to avoid repeating.

### The remaining time on the nearest open window

Rejected for 0.4.0 with a trigger -- clause 2. Not wrong, just not worth its
cost at a two-second window and one-second granularity.

### An `HTTP-date` instead of `delay-seconds`

Rejected. The grammar allows it, but it forces the client to trust the
gateway's clock and to parse a date to recover a two-second interval, and it
leaks the gateway's absolute time. `delay-seconds` carries the same information
with neither cost.

### Omitting the header, as the pipeline table appears to show

Rejected. `DESIGN.md:797` makes the header conditional on a known delay, and
ADR-0027 makes the delay known. Omitting it would be following a table that
describes a release in which the condition could not arise.

### Reusing `CapacityExceeded`

Rejected -- clause 3. It would save a counter and cost the operator the one
distinction that tells them which problem they have.

### A variant shared with the lone-target fast path

Rejected. ADR-0027 §5 deliberately keeps the lone-target case on
`upstream_connect`, and the two cases produce different status codes -- `502`
there, `503` here. Sharing a counter across two status codes would make the
counter unreadable.

### Failing open instead -- forwarding to an ineligible target anyway

Out of scope, and deliberately not the default. `DESIGN.md:596-597` contemplates
exactly this as "an explicit operator-controlled `panic_mode`", and the word
*explicit* is the whole of it: fail-open sends traffic to a target already known
to be refusing it, which is right only when a stale answer beats no answer, and
only an operator knows that. Nothing in 0.4.0 provides the knob, and ADR-0027
D18 adds no configuration, so the default is all there is. `panic_mode` has no
issue and no milestone; this ADR names it so the gap is on the record.

### Sending `Retry-After` on every `503`, including draining

Out of scope. Graceful draining is not in 0.4.0, and the delay a draining
gateway should name is the remaining drain deadline, which is a different
derivation from a different source. It is left to the release that implements
draining.

## Validation

1. A multi-target upstream with every target refusing connections answers `503`
   with code `no_eligible_target`.
2. That response carries `Retry-After: 2`.
3. The value is rendered from the window constant: changing the constant in a
   test build changes the header.
4. The counter `no_eligible_target` increments on that response and no other
   counter does.
5. `capacity_exceeded` stays at zero across that test, proving the two are
   distinguishable.
6. A capacity refusal still answers `Retry-After: 1`, unchanged.
7. `Outcome::ALL` has 19 entries and `NoEligibleTarget` is last, so the
   `/stats` order of the previous 18 is byte-identical.
8. The name round-trips: the reverse mapping from `no_eligible_target` returns
   the variant.
9. A single-target upstream in the same state answers `502 upstream_connect`,
   not this response (ADR-0027 §5).
10. A client that honours the header and retries after two seconds reaches a
    recovered target on the first retry, with no second `503`.
11. `docs/operations/RUNBOOK.md` enumerates all 19 names, `client_timeout`
    included.

## References

- [ADR-0027](0027-target-health-is-counted-passively.md) -- the window this
  value derives from, D17 for its length, D18 for the absent knob, §5 for the
  lone-target case that does not use this response
- [ADR-0023](0023-minimum-response-throughput.md) -- `/stats` reports
  `Outcome::ALL` in order, which is why a variant is appended
- [ADR-0021](0021-milestone-structure-to-1.0.md) -- names this `Outcome` and
  this `Retry-After` as v0.4.0 work
- RFC 9110 §10.2.3 (`Retry-After`) and §15.6.4 (`503 Service Unavailable`),
  read from `https://www.rfc-editor.org/rfc/rfc9110.txt`
- `DESIGN.md` (v0.1.0 pack) `:253-256` (the request pipeline), `:781-782` (the
  status table), `:797` (the conditional rule), `:588-597` (the §8.5 health
  sketch: fail-closed with `503`, and `panic_mode` as the fail-open opt-in) --
  with `VERSION_SCOPE.md:19` and `:32` in the v0.2.0 pack, and
  `DESIGN.md:89-91` at the repository root, for why §8.5 is a sketch rather
  than live specification
- `src/errors/mod.rs:20` (the enum's shape), `:140-144` (the existing header);
  `src/telemetry/counters.rs:17-64` and `:68` (the variants and `ALL`);
  `src/config/validation.rs:630-635` (a target list is never empty)
- #444 (this decision), #405 (the implementation), #324 (the measurement)
