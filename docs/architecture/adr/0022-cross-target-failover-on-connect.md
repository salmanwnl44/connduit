# ADR-0022: Cross-target fail-over happens on connect failures only

**Status:** accepted
**Date:** 2026-12-10
**Clarified:** 2026-12-11 — a connect *timeout* is a connect failure for the
purposes of this decision. The original text said "connect failures" while
describing the existing retry as excluding "every timeout", which left the
commonest outage of all undecided. See **Clarification** below. No part of the
decision is reversed; one class is named that should have been named at the
start.
**Issue:** #360 (Decision 3), #380 (M03-04), D06 in `docs/implementation/v0.3.0/WORK_BREAKDOWN.md`
**Relates to:** ADR-0012 (single stale-connection retry), ADR-0017 (idempotent methods only)

## Context

0.3.0 lets one upstream carry several targets (#376, #378) and selects between
them in rotation (#380). That raises a question the single-target gateway never
had to answer: when a request fails on target A, may it be tried on target B?

Three things constrain the answer.

**The existing retry is deliberately narrow.** `is_retryable_stale`
(`src/lib.rs`) retries exactly one case — a connection taken from the pool that
the upstream had already closed. It excludes every failure to connect and every
timeout, including the response-header timeout. ADR-0012 fixed the retry at one
attempt, and ADR-0017 restricted it to idempotent methods with no body, because
a replay of anything else may perform an action twice.

That exclusion list is about retrying on the **same** target, which is all the
single-target gateway could do. It is not an argument about which failures may
be tried **elsewhere**, and the two must not be read as one rule. The error
model splits a failure to connect into two classes (`src/forwarding.rs`,
`FailureClass`), and the distinction matters below: `Connect` — refused,
unresolved, or reset before anything was sent — and `ConnectTimeout`, where the
connect ran out of `upstream_connect` without an answer of any kind.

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

**A request whose connection to target A was never established may be tried
once on target B, under the restrictions ADR-0012 and ADR-0017 already impose:
one additional attempt, and only when the request has no body and uses an
idempotent method.**

"Never established" covers both classes: `Connect` **and** `ConnectTimeout`.

Nothing else fails over. In particular a response-header timeout
(`upstream_ttfb`) does **not** move the request to another target, and neither
does a TLS handshake failure.

The reason is the same one that keeps `POST` out of the retry set: a target
that accepted the connection has received the request head, and may have acted
on it. A failure to connect is different in kind — the bytes never arrived, so
no side effect can have occurred, which is why it is safe to try elsewhere and
why the design groups it with target selection. That argument does not
distinguish a refusal from a silence: in both, nothing was sent.

## Clarification, 2026-12-11: connect timeouts are included

The decision above originally said "connect failures", while the context
paragraph described the existing retry as excluding "connect failures and every
timeout". A connect timeout is both, so the text did not decide it, and the
implementation had to choose. This section decides it.

**A connect timeout fails over.** The reason is which outage is actually
common. A target that *refuses* connections is a reachable host with the
process stopped — real, but the narrower case. A target that says nothing at
all is the broader one: a dead or powered-off host, a firewall or security group
dropping `SYN`s, an instance removed from the network but still in the
configuration. Failing over only on a refusal would make the feature cover far
fewer real outages than the name "fail-over" promises, and would leave the
operator with the behaviour they were trying to avoid in the case they are most
likely to meet.

**The latency cost is weighed and accepted.** Worst case, an idempotent bodyless
request now spends two full `upstream_connect` budgets before it is answered,
where before it spent one. That is bounded — the budget cannot be exceeded,
because the retry budget is still a single attempt — and `timeouts.upstream_connect`
is a configured value, so an operator who is more sensitive to tail latency than
to availability lowers it. This is not the same as the rejected "raise the budget
to the number of targets" alternative below: the cost here is a fixed factor of
two, not a function of how many targets an operator wrote down.

**TLS handshake failures stay excluded**, and this was previously unstated. A
TLS failure means the TCP connection was established and the peer took part in
the handshake, so it is not a target that was never reached; `FailureClass` in
`src/forwarding.rs` already fixes TLS as answered `502` and never retried, and
this decision does not change that. A certificate that does not verify is a
configuration or trust problem, and spending the one attempt elsewhere to fail
the same way buys nothing that is worth the latency.

**Each attempt is dialled with its own target's trust, and this is load-bearing
here rather than incidental.** Targets of one upstream are *not* required to
agree on `ca_file`: a target's bundle applies when that target is dialled and
to nothing else, and two targets of one upstream may name different bundles or
one bundle and none (#395, #426). The validation rule that once required
agreement is gone, so this decision cannot lean on it. What replaces it is
#412: the upstream HTTP clients are keyed per target, and `AppState::upstream_for`
takes the target as well as the upstream id. Because fail-over changes the
target in the middle of one request, the executor is resolved *inside* the retry
loop, for whichever target the current attempt dials — never once before it.
`tls::client_config_with` **adds** a bundle's roots to the platform trust store
rather than replacing it, so an executor resolved for target A and reused after
a fail-over would verify target B against roots B's operator never configured.
That is the trust-widening hole #395 closed, and a resolution hoisted out of the
loop is how this decision would reopen it. `a_failover_dials_the_second_target_with_its_own_roots`
in `tests/tls_upstream_tests.rs` pins it: two targets with mutually unverifiable
bundles, the first refusing the connection, and the second answering `200` only
because it was dialled with its own roots.

## Consequences

- A target that is down — refusing connections *or* silently dropping them —
  costs idempotent bodyless requests one extra connect attempt instead of an
  error. Everything else — any request with a body, and every non-idempotent
  method — sees the failure.
- **A hung target is not failed over.** One that accepts connections and then
  never answers consumes a full `upstream_ttfb` and returns `504`. This is the
  main gap, and it closes in 0.4.0 when health checking can take such a target
  out of rotation. It is not closed here, because doing so would mean retrying
  a request the upstream may already have acted on. Note the asymmetry with the
  clarification above: a connect timeout fails over and a response-header
  timeout does not, and the dividing line is not the word "timeout" but whether
  the upstream received the request.
- **The answer when both attempts fail is whichever class the second attempt
  produced**, because that is the failure the request actually ended on:
  `502` with outcome `upstream_connect` for a refusal, `504` with outcome
  `upstream_connect_timeout` for a timeout. Both are more specific than
  `no_target`.
- **A silently unreachable target now costs two connect budgets.** Worst case a
  request waits `2 × timeouts.upstream_connect` before it is answered. Accepted
  deliberately in the clarification above; bounded by the single-attempt budget,
  and tunable by lowering `upstream_connect`.
- Rotation still sends a share of traffic to a dead target, so **0.3.0 must not
  describe multiple targets as redundancy.** It is load spreading with a narrow
  fail-over. #380 (M03-05) carries the documentation requirement.
- The retry budget stays at one attempt per request. Two targets do not mean
  two retries: a request that fails to connect twice is answered, not tried a
  third time. This holds across the two classes as well — a refusal followed by
  a timeout, or either followed by a stale-connection retry, still spends one
  attempt in total, because the budget is one flag and not one per cause.
- `retries_total` and the `forwarded_after_retry` outcome now cover a fail-over
  as well as a stale-connection retry, so neither any longer implies that an
  upstream is closing pooled connections. `docs/operations/RUNBOOK.md` says so
  where an operator reads the counter.
- **The access event's `upstream_target` names one target: the one the reported
  outcome belongs to** (#399, #411). The field is recorded before each attempt
  and overwritten, so a request that failed over names the target that served
  it and a request that exhausted its attempts names the target of the last
  one — which is also the attempt whose failure class became the answer, per
  the bullet above. It is not a list, and the target that was failed over
  *from* is not reported; `retries_total` and `forwarded_after_retry` are what
  say a second attempt happened. Recording it once before the first attempt
  would make a successful fail-over name a target that never saw the request.
- No divergence from the design is recorded, because there is none. This
  implements a subset of DESIGN:277-279, which groups retries around "target
  selection, connection" without distinguishing how a connection failed.

## Alternatives considered

**Fail over on connect timeouts only when the connect is refused — that is, not
at all.** This was the narrow reading the original text permitted, and it was
implemented first. Rejected on review: it limits fail-over to a reachable host
with a stopped process and abandons the request for a host that is simply not
answering, which is the commoner outage. See the clarification above for the
full reasoning and the latency cost that was accepted with it.

**Fail over on response-header timeouts as well.** Covers the hung-target case:
a target that completes the handshake and then never replies. Rejected: a
timeout at that point means the request head reached the upstream, so the
upstream may have acted, and a retry could perform the action twice. That is
the exact hazard ADR-0017 was written to avoid, and it would be reintroduced
for every idempotent request — including `PUT` and `DELETE`, which are
idempotent but not side-effect-free. Health checking solves the same problem
without replaying anything. This is the one case the decision leaves open until
0.4.0, and the reason it is bearable is that it needs a target to accept
connections while being unable to answer, which is narrower than a target that
is unreachable.

**No cross-target fail-over in 0.3.0.** Targets would provide load spreading
only. Rejected as needlessly conservative: the design permits the connect case,
the safety argument for it is sound, and withholding it would leave 0.3.0 with
multiple targets and no benefit when one of them cannot be reached.

**Treat both targets failing as "no eligible target" and answer `503`.**
Rejected: the outcome the request already carries says what happened and is
more specific — `upstream_connect` when the second target refused, and
`upstream_connect_timeout` when it did not answer. `no_target` is reserved for
a genuinely empty eligible set, which cannot occur before health checking
exists (#380).

**Raise the retry budget to the number of targets.** Rejected: ADR-0012 fixed
the budget at one deliberately, and a budget that grows with configuration
makes the worst-case latency of a request a function of how many targets an
operator wrote down.
