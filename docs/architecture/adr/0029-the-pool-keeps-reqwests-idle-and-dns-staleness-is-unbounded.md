# ADR-0029: The upstream pool keeps reqwest's 90-second idle, and DNS staleness is bounded by nothing

**Status:** Accepted

**Date:** 2026-12-16

**Issue:** #445 (decisions D23 and D24)

## Context

`DESIGN.md:571` specifies a four-second upstream pool idle timeout. It was never
implemented. #369 has carried that gap since v0.2.0, and it cannot be closed
without also answering what happens to a pooled connection when the DNS record
under it changes -- a short idle is one possible answer to both, which is why
#445 holds the two decisions together.

### The design states a reason, and gives two mitigations for it

§8.3 is titled "Connection reuse and stale connections" and opens with the
problem (`:568-569`):

> Some backends close idle keep-alive connections silently. Reusing such a
> connection can produce avoidable 502 responses.

It then gives **two** mitigations for that one problem:

| | `DESIGN.md` | Shipped? |
|---|---|---|
| A short pool idle, 4 s, configurable | `:571-572` | **No** |
| Retry once on a fresh connection, if no response byte arrived and the body was not consumed | `:573-576` | **Yes** -- `is_retryable_stale`, `src/lib.rs:1279` |

This reframes D23. It is not "implement a missing default"; it is **does the
mitigation that shipped make the one that did not redundant?** The timer
*prevents* stale reuse probabilistically; the retry *recovers* from it
deterministically. #369 and the work breakdown both describe this as a
specification-versus-code gap, which understates the question.

### What the code actually does

`build_client_with_roots` (`src/forwarding.rs:268`, builder at `:272`) sets
`redirect`, `no_proxy`, `connect_timeout` and `use_preconfigured_tls`, and
**touches no pool setting**. `build_client` and `build_client_with_connect_timeout`
delegate to it (`:258-260`), so all three share this.

So the live values are reqwest's defaults. Read from the pinned source --
`Cargo.lock` holds `reqwest 0.12.28`, and
`reqwest-0.12.28/src/async_impl/client.rs:298-306`:

| Setting | Default | Line |
|---|---|---|
| `pool_idle_timeout` | `Some(90s)` | `:301` |
| `pool_max_idle_per_host` | **`usize::MAX`** | `:302` |
| `tcp_keepalive` | `Some(15s)`, interval `15s`, retries `3` | `:303-305` |

Two things neither #369 nor the plan records. The pool is **unbounded in count**,
not merely long-lived in time. And TCP keepalive is *on*, which matters for D24
in a way that is easy to get backwards.

Equally important for D24: reqwest 0.12.28's HTTP/1.1 pool exposes exactly
**two** controls -- `pool_idle_timeout` (`:1489`) and `pool_max_idle_per_host`
(`:1500`). There is **no maximum connection lifetime**. (`http3_max_idle_timeout`
at `:2327` is HTTP/3 only; connduit is HTTP/1.1.)

### What the cost was when the design was written, and what it is now

v0.1.0 had no upstream TLS. Since v0.2.0 shipped it, **each re-dial can cost a
TLS handshake**, which the four-second figure was never priced against. Moving
from 90 s to 4 s re-dials roughly twenty times more often, for every deployment.

### What the ecosystem did, recently and in the opposite direction

NGINX changed its default in **1.29.7, March 2026**: "With version 1.29.7,
released in March 2026, we changed the default behavior of HTTP proxying to use
HTTP/1.1 with keep-alive." Before it, "NGINX used HTTP/1.0 by default for
connecting to HTTP upstream servers", a protocol that "does not have the
capability of HTTP persistent connections" -- so the most-deployed reverse proxy
did not pool upstream connections *at all* by default until nine months ago.

Its stated reason is precisely the cost at issue here: "Keep-alive reduces the
number of handshakes, reduces latency, and reduces time to first byte for most
regular web applications", and operators forgetting to enable it meant "multiple
parts of web applications ended up working slower than expected". The
announcement names **no** downside of upstream keep-alive.

For reference, NGINX's own upstream `keepalive_timeout` default is 60 s and
`keepalive_time` (maximum lifetime) is 1 h. Envoy re-resolves DNS on a
`dns_refresh_rate` that "defaults to 5000ms" and bounds connection age with
`max_connection_duration`; it has a DNS subsystem to hang both off.

## Decision

### 1. The default stays at 90 seconds; `DESIGN.md:571`'s four seconds is superseded (D23)

connduit does not set `pool_idle_timeout`. reqwest's 90 s stands.

The reasoning, in the order it decided the matter:

1. **The problem §8.3 names is already mitigated.** The retry is implemented and
   is deterministic where the timer is probabilistic. A shorter idle would
   reduce how often that retry fires; it would not reduce the errors the retry
   already absorbs.
2. **The cost is certain and universal; the benefit is conditional and
   invisible.** Every deployment pays re-dials -- now with a TLS handshake --
   while the benefit accrues only where the backend's own idle close sits above
   four seconds *and* traffic has a gap in the right range. connduit cannot see
   a backend's idle setting, so it cannot know whether it is buying anything.
3. **The ecosystem moved the other way nine months ago,** and named handshake
   count and time-to-first-byte as the reason. Implementing a four-second idle
   would make connduit more eager to discard connections than the proxy that
   just decided discarding them was the mistake.

**The honest counter-argument, recorded rather than buried:** the retry does not
cover everything. `DESIGN.md:573-575` limits it to requests whose body has not
been consumed, so a `POST` whose body was already streamed upstream, landing on
a silently-closed connection, returns `502` with no retry. A shorter idle
genuinely shrinks that class -- whenever the backend's idle exceeds connduit's,
the connection is dropped before it can be reused dead. That class is real. It
is not large enough to justify twenty times the handshakes for every deployment,
because it additionally requires a traffic gap longer than the backend's idle,
and under steady load connections are reused long before either timer is near.
Clause 2 is the lever for the operators who have it.

### 2. The timeout becomes configurable; `DESIGN.md:572` is **not** superseded (D23)

Only the *value* at `:571` is superseded. `:572` -- "The timeout is
configurable" -- stands and is to be implemented by #369.

This is the part of §8.3 that actually serves the problem §8.3 names, because
**only the operator knows their backend's idle close**. A default cannot know
it; a knob lets the operator who does set it. An operator seeing the
unretryable-`502` class of clause 1 has a lever, and nobody else pays for it.

Scope: a per-upstream optional setting. Its absence means reqwest's default, so
no existing configuration changes meaning and no schema version bump is implied.

### 3. `pool_max_idle_per_host` gets a bound (D23)

`usize::MAX` is nobody's decision -- it is the default nobody looked at. An
unbounded idle pool per host is a file-descriptor and memory surface that grows
with peak concurrency and never shrinks except by the idle timer, which at 90 s
is slow. #418's descriptor budget is the open question this feeds.

The value is left to #369 to propose against that budget rather than fixed here,
because picking it needs the descriptor arithmetic this ADR does not do. What is
decided is that **it is set rather than left at `usize::MAX`**.

### 4. A changed DNS record does not retire connections in 0.4.0, and the pool idle is **not** the answer (D24)

Explicit retirement is **deferred**, and the reason is a capability gap, not a
preference.

What must be said plainly, because #445 asks whether the pool idle can be relied
on implicitly: **it cannot, and not merely because 90 s is long.** The idle timer
only fires on a connection that is *idle*. A connection in continuous use never
becomes idle, so it is never retired, so **the staleness window for a busy
upstream is unbounded** -- not 90 seconds, unbounded. Relying on the pool idle
would be relying on a mechanism that is weakest exactly when traffic is heaviest.

TCP keepalive does not help either, and it is tempting to think it does. It is
on by default (15 s, three retries), but it detects a **dead peer**. After a DNS
change the old address is usually still alive and still answering -- that is the
whole problem. Keepalive will never fire.

The mechanism other proxies use to bound this is a maximum connection lifetime:
NGINX's `keepalive_time`, Envoy's `max_connection_duration`. **reqwest 0.12.28
does not expose one** -- its HTTP/1.1 pool has exactly `pool_idle_timeout` and
`pool_max_idle_per_host`. So bounding connection age requires either a new
reqwest capability or replacing the pool, which is a far larger change than
#369, and that is why this is deferred rather than solved cheaply.

Per #445's own instruction -- "if explicit retirement wins, file it as its own
issue so that the pool-idle ruling is not held hostage to it" -- the retirement
work is **#453**, which prices four options from upstreaming a lifetime control
to reqwest through to a DNS subsystem of connduit's own. This release records
the gap; it does not close it.

### 5. §8.4's other items are named in or out (D24)

`DESIGN.md:581-586` lists DNS work and says behaviour is defined for none of it.
That is **overstated** -- one item is already answered elsewhere in the same
document.

| §8.4 item | Status |
|---|---|
| Behaviour for **resolution failures** | **Already defined.** `DESIGN.md:778-779` maps a DNS failure to `502`, alongside a refused connection and a protocol error. §8.4 is wrong to list it as undefined |
| **Changed records** under pooled connections | **Open, deferred** -- clause 4 |
| **DNS TTL policy** | **Out.** connduit resolves at connect time through the system resolver (`:561-562`) and keeps no cache of its own, so it has no TTL to honour. A TTL policy presupposes a resolver connduit does not have |
| **Multiple A/AAAA records** | **Out.** The system resolver chooses; connduit's multi-target routing is a configuration-level concern and does not read DNS answers |
| **IPv6 fallback** | **Out.** Delegated to the system resolver and the connector, as today |

The three "out" rows are out *for 0.4.0*, and all three become live the moment
connduit grows a resolver of its own -- which is the same prerequisite as clause
4. They are one piece of work, not four.

## Consequences

### Positive

- No deployment changes behaviour on upgrade. The default is already what ships.
- The gap between `DESIGN.md:571` and the code is closed by a decision rather
  than left as a standing discrepancy, which was #369's one unacceptable outcome.
- Operators whose backends close idle connections aggressively get a lever,
  which the default alone could never give them.
- The idle pool stops being unbounded in count.

### Negative

- **The unretryable-`502` class stays open by default.** A bodied request onto a
  silently-closed connection still fails. Clause 1 argues the trade; it does not
  pretend the class is empty.
- **DNS staleness remains unbounded for busy upstreams,** and this release
  knowingly ships that. The honest statement is that connduit sends to an
  address that may have been withdrawn, indefinitely, as long as the connection
  stays in use.
- A new configuration key is a permanent surface, and configuration is the
  hardest thing to remove.

### Neutral

- `tcp_keepalive` is left at reqwest's defaults; nothing in either decision
  depends on changing it.
- The decision is a function of reqwest's pool. Replacing reqwest, or reqwest
  gaining a lifetime control, reopens clause 4 immediately -- and should.

## Alternatives considered

### Implement four seconds as specified, with a changelog behaviour note

The option #369 offers first, and rejected on clause 1's three grounds. Worth
naming the strongest version of it: it is the only option that reduces the
unretryable-`502` class *by default*, for operators who will never read a
configuration reference. That is a real argument. It loses to the certainty of
the cost against the conditionality of the benefit, and to NGINX having just
moved the other way for the same reason.

### A shorter idle as the DNS answer -- the possibility #445 raises

Rejected on the mechanism, which is the point of clause 4. A pool idle of any
length does nothing for a connection that never goes idle, so no choice of value
bounds staleness under load. A short idle makes the DNS window *look* bounded
while leaving the worst case untouched.

### Bound connection age instead, as NGINX and Envoy do

The right answer, and **unavailable**: reqwest 0.12.28 exposes no maximum
connection lifetime. Recorded as the preferred shape for whenever the capability
exists, rather than dismissed.

### Resolve on every request instead of at connect time

Rejected. It would defeat pooling entirely -- the connection would be re-dialled
to apply the result -- which is clause 1's cost taken to its limit, and it puts
a resolver call on the hot path.

### Disable pooling altogether (`pool_max_idle_per_host(0)`)

Rejected, and noted because it is what NGINX did until March 2026. It makes DNS
staleness impossible and the unretryable-`502` class empty, at the price of a
connection and a handshake per request. NGINX's own reversal is the argument
against it.

## Validation

1. `build_client_with_roots` sets `pool_idle_timeout` explicitly to the decided
   default rather than relying on reqwest's, so the value is visible in the code
   and survives a dependency bump that changes reqwest's default.
2. A test asserts the configured idle is what the client was built with.
3. `pool_max_idle_per_host` is set to the decided bound, not `usize::MAX`.
4. The per-upstream override is accepted by validation, rejected when zero or
   absurd, and absent means the default.
5. An upstream whose backend closes connections after a known short idle is
   exercised with the override set, and the unretryable-`502` class does not
   appear.
6. `CHANGELOG.md` records clause 2 and clause 3 as additions, and records that
   `DESIGN.md:571`'s four seconds is superseded -- **not** as a fix, because no
   behaviour changes for anyone on upgrade.
7. #453 exists and is referenced from the work breakdown's D24 row, so the gap
   is findable from the plan rather than only from this ADR.

## References

- #445 (this decision), #369 (the implementation), #418 (the descriptor budget
  clause 3 feeds), **#453 (the DNS retirement clause 4 defers, with the four
  options priced)**
- [ADR-0022](0022-cross-target-failover-on-connect.md) -- the stale-connection
  retry that clause 1 leans on
- [ADR-0027](0027-target-health-is-counted-passively.md) D18 -- the
  no-knob-in-0.4.0 precedent clause 2 deliberately departs from, and why
- `DESIGN.md` (v0.1.0 pack) `:561-562` (connect-time resolution), `:566-579`
  (§8.3, the problem and both mitigations), `:581-586` (§8.4, the DNS items),
  `:778-779` (DNS failure maps to `502`)
- `src/forwarding.rs:258-281` (the builders); `src/lib.rs:1279`
  (`is_retryable_stale`)
- `reqwest-0.12.28/src/async_impl/client.rs:298-306` (the defaults), `:1489`
  and `:1500` (the only two pool controls), `:2327` (HTTP/3 only)
- NGINX, "Keep-alive to upstreams is now default in NGINX 1.29.7",
  `https://blog.nginx.org/blog/keep-alive-to-upstreams-is-now-default-in-nginx-1-29-7`
  (Nick Shadrin, 24 March 2026); `ngx_http_upstream_module` for
  `keepalive_timeout` (60 s) and `keepalive_time` (1 h)
- Envoy DNS cluster configuration for `dns_refresh_rate` (5000 ms default) and
  `respect_dns_ttl`
