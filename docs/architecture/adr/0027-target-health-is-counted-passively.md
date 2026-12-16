# ADR-0027: Target health is counted passively, and a lone target fails fast rather than leaving rotation

**Status:** accepted
**Date:** 2026-12-16
**Issue:** #443, decisions D15-D18 in `docs/implementation/v0.4.0/WORK_BREAKDOWN.md`. Also records **D21** and **D22**.
**Relates to:** [ADR-0022](0022-cross-target-failover-on-connect.md) (which defers the hung-target case to this release), [ADR-0021](0021-milestone-structure-to-1.0.md) (milestone structure), [ADR-0026](0026-the-round-robin-cursor-is-one-atomic-per-upstream.md) (the rotation cursor), #324, #405, #447

## Context

`DESIGN.md:87-92` names health checks among the features that are "not
specified. Do not infer it." The design mentions the consequences of health
state — a `Retry-After` on a no-eligible-target response (`DESIGN.md:781-782`),
a stable-ID change resetting that target's state (`DESIGN.md:700-701`) — and
never defines the state itself. So this ADR is the specification.

Two things already in the repository constrain it more than the design does.

**ADR-0022 handed this release a specific job.** It decided that a connect
failure fails over to another target once, and that a *hung* target does not:

> "**A hung target is not failed over.** One that accepts connections and then
> never answers consumes a full `upstream_ttfb` and returns `504`. This is the
> main gap, and it closes in 0.4.0 when health checking can take such a target
> out of rotation. It is not closed here, because doing so would mean retrying
> a request the upstream may already have acted on."

and, in its alternatives:

> "Health checking solves the same problem **without replaying anything**. This
> is the one case the decision leaves open until 0.4.0."

That sentence contains the whole asymmetry this ADR rests on. Fail-over may not
retry after a response-header timeout, because the upstream may have acted.
A breaker may *count* one, because counting replays nothing — it only changes
which target later requests choose.

**#324 measured the cost.** Against a stopped backend, six requests during a
2.5 s outage each returned `502` after about **2060 ms**, because every request
made its own connect attempt and waited for it to fail. Recovery was fast: the
first `200` arrived **19 ms** after the backend was back. Those two numbers —
a 2 s cost to learn a target is down, and a 19 ms recovery — set the bounds for
every timing below.

### Facts from prior art

Checked against primary sources, not recalled.

**nginx** (open source, passive only; active `health_check` is NGINX Plus).
`max_fails` defaults to 1 — "By default, the number of unsuccessful attempts is
set to 1" — and `fail_timeout` to 10 s. `fail_timeout` does double duty: it
sets "the time during which the specified number of unsuccessful attempts to
communicate with the server should happen to consider the server unavailable"
and "the period of time the server will be considered unavailable". After that
period one request is allowed through, so nginx has a probe without having a
probe state.

What counts as a failure is *not* defined by the upstream module; it defers to
`proxy_next_upstream`, whose default is **`error timeout`**. `error` is "an
error occurred while establishing a connection with the server, passing a
request to it, or reading the response header". 5xx codes are opt-in: "The
cases of `http_500`, `http_502`, `http_503`, `http_504`, and `http_429` are
considered unsuccessful attempts **only if they are specified in the
directive**." `http_403` and `http_404` "are never considered unsuccessful
attempts".

That default boundary is, almost word for word, `DESIGN.md:277-279`: "Retries
introduced in a later release wrap only target selection, connection,
request-header send, and response-header acquisition." Two designs arrived at
the same line independently.

And, under `slow_start`: "If there is only a single server in a group,
`max_fails`, `fail_timeout` and `slow_start` parameters are ignored, and such a
server will never be considered unavailable."

**HAProxy.** Passive observation is off by default — "By default this
functionality is disabled and enabling it also requires to enable health
checks" — and splits by layer: "In layer4 mode, only successful/unsuccessful
tcp connections are significant. In layer7 ... responses received from server
are verified", where 100-499, 501 and 505 are valid. `error-limit` with
`on-error mark-down` is the trigger, and `slowstart` ramps traffic back.

**Envoy** (outlier detection, off until configured). `consecutive_5xx` defaults
to 5; `consecutive_gateway_failure` also 5, but
`enforcing_consecutive_gateway_failure` defaults to 0, so gateway-failure
ejection is off unless enabled. `base_ejection_time` is 30 s, multiplied by the
number of times a host has been ejected, capped by `max_ejection_time` at
300 s. The sweep interval is 10 s. `max_ejection_percent` defaults to 10 % "but
will eject at least one host regardless of the value" — a guard against
ejecting a whole cluster.

The survey's useful finding is the consensus on *signals*: every one of the
three counts transport failures by default and requires an explicit opt-in
before an HTTP status code counts. None of them treats a `500` as evidence that
a backend is down.

## Decision

### 1. What counts as a failure (D15)

A target's failure counter increments for exactly three of `UpstreamError`'s
variants:

| Variant | Counts | Why |
|---|---|---|
| `Connect` | **yes** | The host answered "no": refused, unresolved, or reset before send |
| `ConnectTimeout` | **yes** | The host said nothing at all — the commoner shape of a target being down |
| `Timeout` (response-header / `upstream_ttfb`) | **yes** | The case ADR-0022 explicitly deferred here. Counting it replays nothing |
| `Tls` | no | A handshake the target took part in. `FailureClass` already fixes TLS as never retried, and a handshake failure is usually a trust or configuration error — not a target that is down. Counting it would hide a misconfiguration behind a routing decision and would never recover |
| Upstream `5xx` | no | All three surveyed proxies require an opt-in. A `500` from an application is not evidence its host is unreachable |
| Any failure after response headers arrive | no | The target answered. Whatever went wrong afterwards is not a reason to stop choosing it |

A success resets the counter to zero.

Note the deliberate asymmetry with ADR-0022: fail-over covers `Connect` and
`ConnectTimeout` only (`is_connect_failure`), while counting covers those plus
`Timeout`. The lists differ because the actions differ, and the dividing line
is whether the request is replayed.

### 2. The state is two numbers and a clock, not three states (D16)

Per target: a consecutive-failure count and a monotonic deadline, `open_until`,
where zero means closed. There is no stored half-open state.

A target is **eligible** when its deadline has passed. "Letting one request
through as a probe", which #324 asks for, is a compare-and-swap on the
deadline: the request that successfully replaces an expired deadline with a
fresh one becomes the probe, and concurrent requests see a deadline that has
not expired and skip the target. One probe per window, without a third state
and without a lock.

This is nginx's shape — the unavailable period expiring *is* the probe
admission — with the race closed, which nginx leaves open per worker process.

### 3. One failure opens it; the window is two seconds (D17)

**Threshold: one consecutive failure.** nginx's default, and the right one
here for a reason specific to connduit: ADR-0022 already fails the *current*
request over to another target, so with the threshold at one, exactly one
request pays the cost of learning a target is down. Envoy's 5 would make four
more requests pay 2 s each, which is precisely #324's complaint.

**Window: two seconds**, not nginx's ten. The deviation is deliberate and the
reason is measured. With no active probes, the window is the only thing that
decides how stale a verdict may be, and #324 measured recovery at 19 ms. A
10 s window would serve fast failures for up to 10 s after a backend that
recovered in 19 ms. Two seconds bounds that staleness while still collapsing a
sustained outage from one connect attempt *per request* to one *per two
seconds*. The error is in the safe direction: a shorter window attempts the
real connection more often, which is 0.2.x behaviour.

Both are constants, not configuration (see 4).

### 4. On by default, with no knob in 0.4.0 (D18)

Enabled always; no configuration key.

The usual objection — that enabling a behaviour by default changes every
existing deployment — **does not apply here**, and the reason is a calendar
fact rather than an argument: multiple targets per upstream has never shipped.
It is v0.3.0 content and v0.3.0 is not yet released. Combined with 5 below,
which exempts single-target upstreams from leaving rotation, **no deployment
that exists today changes its routing.**

No knob, because there is no evidence yet for what an operator would set it
to, and a knob added later breaks nobody while a knob removed later breaks
someone. Configurability becomes necessary when an operator reports either a
target being skipped that should not have been, or the two-second window
mismatching a real backend's recovery; the work breakdown's D18 row records
that trigger.

This also keeps M01 clear of D25 entirely: with no configuration key there is
nothing for validation to warn about.

### 5. A lone target fails fast; it does not leave rotation (D15/D18 corollary)

An upstream with exactly one target **never has that target removed from
rotation**, following nginx. There is nowhere else to send the request, and
removing it would turn an informative `502 upstream_connect` into a `503`
that says less.

But it does not pay the connect cost again either. While the window is open, a
single-target upstream answers `502` with outcome `upstream_connect`
**immediately**, without attempting a connection.

This matters because #324's measurement was taken on a single-target upstream —
multiple targets did not exist in 0.2.x — so copying nginx's exemption whole
would have left the measured problem unfixed. nginx's exemption exists because
nginx's only available action is removal from a pool; connduit has a second,
better action for this case.

The outcome stays `upstream_connect` rather than gaining a variant. The target
*is* refusing connections; that was observed within the last two seconds. An
outcome names the condition, not the syscall, and splitting one operational
condition across two counters would make "how many requests failed because the
backend was down" require adding two numbers.

### 6. Fail-over stays (D21)

ADR-0022's cross-target fail-over is **not** subsumed. The two do different
things: counting stops *future* requests choosing a failing target; fail-over
rescues the *current* request when the choice was already made. The probe is
exactly such a request, and without fail-over every probe against a still-dead
target would be a user-visible error rather than a retry.

Correcting the record: the predicate is **`is_connect_failure`**, not
`is_retryable_stale`. D06 in the v0.3.0 work breakdown said
`is_retryable_stale` "is extended to connect failures only", which described
the plan; what shipped is a separate function, and `is_retryable_stale` remains
the unrelated stale-pooled-connection predicate. The line citation in both work
breakdowns (`src/lib.rs:1073`) is also stale — that line is now
`host_is_acceptable`.

### 7. Health state does not survive a reload, and 0.5.0 owns that (D22)

Health state is per-process and per-generation. There is no reload in 0.4.0, so
nothing is decided here beyond what 0.5.0 inherits: if 0.5.0's state registry
does nothing about health, a reload clears it, every target starts eligible,
and the first request to a still-dead target pays one connect cost again.

That default is safe — it errs toward attempting the real connection — and it
is recorded here so 0.5.0 inherits a decision rather than discovering a
question. `DESIGN.md:704` already puts the target URL in the reload
fingerprint, so a target whose URL is unchanged is "the same target" and
*could* carry its state; whether it should is 0.5.0's call.

## Consequences

### Positive

- #324's measured case improves by roughly the connect timeout: one request per
  two seconds pays it instead of every request.
- The hung-target gap ADR-0022 left open closes, because `Timeout` counts.
- No new `Outcome` variant for M01, so the counter array is untouched.
- No configuration key, so no validation warning channel is needed for M01, and
  D25 stays scoped to #431.
- No deployment that exists today changes its routing.

### Negative

- **A target that recovers inside the window still gets fast failures.** Worst
  case, a backend that recovers 20 ms after its window opens serves fast `502`s
  for the remaining ~2 s, where 0.2.x would have served `200`s. This is the real
  cost of having no active probes, it is bounded by the window, and it is why
  the window is two seconds rather than ten.
- **One transient failure takes a target out for two seconds.** Threshold one is
  twitchy by construction. With two or more targets another serves, so the blast
  radius is a latency blip; with one target it is up to two seconds of fast
  `502`s.
- **A response-header timeout now has two consequences** — the request's own
  `504`, and a counter increment — so a slow-but-alive backend can be skipped.
  The design calls `upstream_ttfb` an operator-set budget, so a target
  exceeding it is by definition misbehaving, but "slow" and "down" are now
  treated alike for routing.
- A per-target counter and deadline add two atomics per target, built once from
  the validated configuration like ADR-0026's cursors.

### Neutral

- The probe CAS is on the slow path only; a closed breaker costs one relaxed
  load.
- Active probes remain future work, as ADR-0021 sequences them.

## Alternatives considered

### Count 5xx responses as failures

Rejected for 0.4.0. All three surveyed proxies require an opt-in, and the
reason is sound: a `500` is the application's answer, not the host's silence.
Counting them would take a target out of rotation for a bug that every target
shares, which is the configuration most likely to produce a total outage from a
partial one. Envoy's `max_ejection_percent` exists to blunt exactly that, and
needing such a guard is evidence the signal is wrong rather than evidence the
guard is right.

### A failure rate over a window, instead of consecutive failures

Rejected. A rate needs a denominator, a window, and a sweep — Envoy runs one
every 10 s — and buys accuracy that matters when distinguishing a degraded host
from a healthy one under load. Here the signal is transport failure, which is
not ambiguous. A success resetting the count gives most of the benefit for one
counter.

### Envoy's exponential ejection (`base_ejection_time` × ejection count)

Rejected for 0.4.0, and worth revisiting. It is the right answer for a target
that flaps, which fixed windows handle poorly. It also needs a per-target
ejection history and a cap, and it interacts with the `Retry-After` value
(D19, #444) by making the recovery interval non-constant. Deferred rather than
dismissed.

### Remove a lone target from rotation anyway, as nginx does

Rejected; see decision 5. It would make `503` the common answer for the
commonest deployment shape and would leave #324's measurement unaddressed.

### Give the fast failure its own outcome

Rejected; see decision 5. It splits one operational condition across two
counters.

### Make the window and threshold configurable now

Rejected; see decision 4. Deferred, with the trigger for revisiting recorded.

## Validation

1. An upstream with two targets, one refusing connections: requests reach only
   the healthy target, and the failing target is attempted at most once per
   two-second window.
2. The same configuration serves **zero** failed requests, against v0.3.0's
   roughly `1/N`.
3. Rotation over the healthy subset is still a rotation — asserted on the
   sequence of chosen targets, not only on a failure count, so that skipping
   cannot silently become "pick the lowest healthy index" (ADR-0026).
4. A single-target upstream whose backend is stopped answers `502` with outcome
   `upstream_connect` in materially less than one connect timeout, and is
   never answered `503`.
5. Exactly one request per window reaches a target whose window has expired,
   asserted under concurrency.
6. A target that returns `500` is **not** taken out of rotation.
7. A target failing its TLS handshake is **not** taken out of rotation.
8. A target that accepts connections and never answers is taken out of
   rotation after one `upstream_ttfb`.
9. Recovery after the backend returns costs at most one window.
10. No test uses `sleep` (`AGENTS.md:230`); the deadline is driven through the
    same injectable clock the idle gates use.

## References

- ADR-0022, the connect fail-over, which defers the hung-target case here
- ADR-0026, the rotation cursor, for the fairness property decision 2 must keep
- `DESIGN.md:87-92` (not specified), `:277-279` (the retry boundary),
  `:700-704` (reload and stable IDs), `:781-782` (`Retry-After`)
- #324 (the measurement), #405 and #444 (the `503` and its `Retry-After`),
  #447 (health-aware selection)
- nginx: `ngx_http_upstream_module` (`max_fails`, `fail_timeout`, the
  single-server exemption) and `ngx_http_proxy_module`
  (`proxy_next_upstream error timeout`)
- HAProxy: `observe` / `error-limit` / `on-error`, circuit-breaker tutorial
- Envoy: `config.cluster.v3.OutlierDetection`
