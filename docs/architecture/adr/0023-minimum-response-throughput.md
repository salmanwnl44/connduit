# ADR-0023: Slow-client protection measures response throughput over a tumbling window

**Status:** accepted
**Superseded in part by:** [ADR-0025](0025-the-throughput-floor-credits-socket-bytes.md) — decision clause 2 and its Validation item only, from #416. Everything else below stands.
**Date:** 2026-12-10
**Issue:** #407 (M04-03), D12 in `docs/implementation/v0.3.0/WORK_BREAKDOWN.md`
**Relates to:** #333 (the write deadline clears on a flush), #322 (`client_timeout`), ADR-0021 (milestone structure)

## Context

`DESIGN.md:988` names slow-client protection and specifies no parameter. M04's
exit criterion is narrower than the name suggests:

> A client that reads slower than the configured floor is cut with its own
> outcome; a client stalled while the gateway owes it nothing is not; off by
> default.

"Reads slower" places this on the **response** direction. The request direction
already has `read_idle`, and since #322 a `client_timeout` outcome that tells a
stalled uploader apart from one that hung up.

**What the existing timers cannot do.** `read_idle` and `write_idle` are
inactivity timers. A client that accepts one byte every few seconds resets them
forever while holding a connection, a buffer and an upstream slot. HAProxy's
manual states the problem directly for the request direction: an inactivity
timeout "cannot offer a good protection against this abuse because it is an
inactivity timeout, which means that if the attacker sends one character every
now and then, the timeout will not trigger."

**What #333 established.** Above TLS, a write returning `Ready` is not progress.
`tokio-rustls` buffers plaintext: `TlsStream::poll_flush` (`server.rs:527`)
reaches `write_io` (`common/mod.rs:125`), which returns `Pending` on
`WouldBlock`, and `server.rs:496` warns that a write "does not guarantee the
final data to be sent. To be cautious, you must manually call `flush`." Any
measurement taken where plaintext is accepted rather than where bytes are
flushed will report a stalled TLS client as fast.

### Facts from prior art

A survey of Apache httpd `mod_reqtimeout`, nginx, HAProxy, Envoy and Go
`net/http`, reading upstream source where the documentation was ambiguous:

- **Only Apache has a bytes-per-second floor at all,** and only on the read
  path. nginx, HAProxy, Envoy and Go have none in either direction.
- **No system has a throughput floor on the write path.** The nearest is
  Envoy's `stream_flush_timeout`, which bounds how long it waits for a peer to
  open enough flow-control window — a timeout, not a rate.
- **Apache's `MinRate` is not a rate meter.** It is deadline credit:
  `rate_factor = 1_000_000 / MinRate` microseconds added to the stage deadline
  per byte received, clamped to an optional absolute maximum fixed at stage
  start. There is no window and the credit never decays.
- **Apache's default body stage is uncapped**
  (`MRT_DEFAULT_body_MAX_TIMEOUT 0`), so at `MinRate=500` a client that
  transfers 1 MB earns on the order of 2,100 seconds of allowance it may then
  spend in silence. The header stage avoids this with a hard 40-second cap.
- **Most ship off.** Every HAProxy timeout is unset by default, Envoy's
  request-side timers and all four of Go's are zero, and Envoy states that it
  does not "consider the default settings for Envoy to be safe from an
  availability perspective."
- **Go documents why it has no floor:** `ReadTimeout` "does not let Handlers
  make per-request decisions on each request body's acceptable deadline or
  upload rate," and its answer is to push the policy into the handler via
  `ResponseController`.

### Assumption

That a 10-second window is long enough to ride out a congestion-window dip or a
TCP retransmit on a healthy connection. This is an assumption, not a
measurement, and Validation below says how it gets tested.

## Decision

We will add **`min_response_rate`**, in bytes per second, **defaulting to `0`,
meaning off**.

While a response body is being written to a client, we will require that at
least `min_response_rate x W` bytes have been flushed to the socket in each
window `W`, where **`W` is fixed at 10 seconds and the first window of a
response is exempt**. A client that fails the requirement has its connection cut
and the request logged with a new outcome, **`client_too_slow`**. No status
accompanies it: the response head has already been sent.

Specifically:

1. **A tumbling window, not deadline credit.** Each window starts fresh. No
   allowance carries forward.
2. **Bytes are counted where they are flushed to the socket,** not where
   plaintext is accepted by the TLS layer.
   **Superseded by [ADR-0025](0025-the-throughput-floor-credits-socket-bytes.md),
   from #415's measurement: over TLS no flush completes while a response is
   streaming, so this clause would have credited zero bytes for every window of
   a transfer that delivered 15 MB to a healthy client.** The floor is credited
   by the socket byte counter of ADR-0024 instead. The second half of the
   sentence — not where plaintext is accepted — is unchanged, and is the half
   #333 established.
3. **The requirement applies only while the gateway owes the client bytes.** Not
   on an idle keep-alive connection, and not while waiting for the upstream.
4. **One knob.** `W` is documented, not configured.
5. **Global only.** No per-route override.
6. **`client_too_slow` is appended** to `Outcome` rather than grouped beside
   related variants, because `Outcome::index` is the discriminant and
   `Outcome::ALL` fixes snapshot order.

## Consequences

### Positive

- Catches the slow drip that `write_idle` cannot, which is the whole point.
- No banking. A client cannot buy silence by taking a burst of data quickly,
  which on the response direction is precisely the attacker's move.
- Needs no absolute cap, and so does not have to choose between cutting an
  attacker and cutting a legitimate large download.
- State is one timestamp and one counter per in-flight response.
- Off by default, so no existing deployment changes behaviour on upgrade.

### Negative

- **A client that is legitimately slower than the floor is cut.** That is the
  feature, but it means the knob is only as good as the operator's estimate of
  their slowest real client. The default of `0` is what makes this safe to ship.
- A tumbling window has an edge: a client can fail a window it had nearly
  satisfied and pass one it barely entered. A sliding window would be smoother
  and costs more state. Not worth it for a floor meant to catch clients an order
  of magnitude below the threshold.
- `W` being fixed means an operator on an unusually lossy network cannot widen
  it. They can lower the rate instead, which is a worse lever. Accepted because
  a knob is easy to add and hard to remove.
- No prior art to borrow an implementation or a sensible default from.

### Neutral

- Uploads keep only `read_idle` and `client_timeout`. See Alternatives.
- `0` must add no per-write bookkeeping, which the implementation has to show.

## Alternatives considered

### Apache-style deadline credit (`MinRate`)

- Description: extend a deadline in proportion to bytes delivered,
  `1_000_000 / rate` microseconds per byte.
- Why rejected: the credit banks. Apache's own uncapped body stage shows the
  consequence — roughly 2,100 seconds of earned silence per megabyte at
  `MinRate=500`. The header-stage fix, a hard cap, does not transfer to a
  response, where any fixed ceiling also kills a legitimate large download and a
  size-scaled ceiling is the rate floor restated. Rejected on the strength of
  the mechanism's observed flaw, not on taste.

### A flat total deadline on the response (HAProxy's and Go's answer)

- Description: bound the whole response, as `timeout http-request` bounds a
  request head and Go's `WriteTimeout` bounds a response.
- Why rejected: it is rate-independent, which is its virtue for a request head
  of bounded size and its defect for a response of unbounded size. It cannot
  distinguish a 10 GB download from an attack, so any value that protects the
  gateway also breaks streaming. HAProxy's rationale explicitly concerns the
  request head; Go's `WriteTimeout` doc concedes it "does not let Handlers make
  decisions on a per-request basis."

### A sliding window

- Description: evaluate throughput over a continuously moving interval.
- Why rejected: strictly better behaviour at the window edge, for per-response
  state proportional to the number of samples. The floor exists to catch clients
  far below the threshold, where the edge behaviour does not matter.

### Also flooring upload throughput

- Description: apply the same requirement to request bodies.
- Why rejected: not rejected on merit — deferred as a decision of its own.
  HAProxy chose a flat deadline there for reasons that apply to us, and
  concluding that inside an ADR about the response direction would be deciding
  it without examining it.

### Per-route overrides

- Description: let a route set its own floor.
- Why rejected: multiplies the configuration surface for a feature that is off
  by default and has no demonstrated need for it. Reversible.

## Validation

- A client reading **at or above** the floor is never cut, including one that is
  slow but steady. This is the test that matters most: a floor that cuts healthy
  slow clients is worse than no floor.
- A **burst-then-stall** client is cut within one window plus the grace. This is
  the case deadline credit misses; without this test the central decision of
  this ADR is unverified.
- A client idle while the gateway owes it nothing is not cut.
- A test over TLS proves bytes are counted after the socket takes them, not when
  the TLS layer accepts plaintext. (Superseded in its measurement point by
  ADR-0025: the test stands, and what it pins is the socket counter rather than
  a completed flush.)
- `min_response_rate = 0` adds no per-write bookkeeping, shown by inspection or
  benchmark.
- The 10-second window is an assumption. If a real deployment reports healthy
  clients being cut, the window is the first thing to re-examine, and this ADR
  should be superseded rather than the constant quietly changed.

## References

- `DESIGN.md:988` — names the feature
- #333, #322 — the write-path and request-path findings this builds on
- Apache `mod_reqtimeout` — <https://httpd.apache.org/docs/2.4/mod/mod_reqtimeout.html>, and `modules/filters/mod_reqtimeout.c` for `extend_timeout` and the default constants
- nginx `client_body_timeout`, `send_timeout`, `limit_rate` — <https://nginx.org/en/docs/http/ngx_http_core_module.html>
- HAProxy `timeout http-request` and `timeout client` — <https://docs.haproxy.org/3.0/configuration.html>
- Envoy `stream_flush_timeout`, `request_headers_timeout`, and the threat model — <https://www.envoyproxy.io/docs/envoy/latest/intro/arch_overview/security/threat_model>
- Go `net/http.Server` timeout fields and `ResponseController` — <https://pkg.go.dev/net/http#Server>
