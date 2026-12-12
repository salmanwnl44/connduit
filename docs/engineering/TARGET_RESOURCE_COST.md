# What a target costs: descriptors, pools, and memory

**Status:** Descriptive
**Owner:** Maintainer
**Last reviewed:** 2026-12-11
**Code:** [`src/config/budget.rs`](../../src/config/budget.rs), [`src/forwarding.rs`](../../src/forwarding.rs)
**Operator-facing summary:** [`docs/operations/CONFIG_VALIDATION.md`](../operations/CONFIG_VALIDATION.md) §"Sizing with several targets"
**Measured for:** #395 / #412 (per-target client keying); recorded for #397 (M02-05)

An upstream may name several targets, each with its own `ca_file`, and clients
are keyed per target so that one target's extra trust roots are never used to
dial another (#412). This document records what that costs, because the number
an operator needs — how much to raise `limits.max_connections` and the process
descriptor limit — was wrong in the planning documents before it was measured.

---

## 1. The claim this replaces

#395's body said that keying clients per target means

> N targets means N connection pools and N times the file descriptors.

The first half is true. **The second half is false**, and it was retracted on
#397 before any of it reached the configuration reference.

D09 in
[`docs/implementation/v0.3.0/WORK_BREAKDOWN.md`](../implementation/v0.3.0/WORK_BREAKDOWN.md)
carried the same premise in a weaker form: it justified letting targets with
matching trust settings share a client with "so pools and descriptors do not
multiply". Descriptors do not multiply under either keying, so what that clause
saves is memory. It now says so.

It matters because it is the shape of claim an operator sizes limits around. An
operator who multiplies by the configured target count raises `ulimit -n` by a
factor of sixteen that nothing will ever use, and — worse, had the multiplier
been put in validation — a configuration that runs comfortably would be refused
at startup with a number that cannot be reproduced by watching the process.

---

## 2. What was measured

Windows 11, release build, measured inside the test process with
`(Get-Process -Id $pid).HandleCount` and `WorkingSet64`. Every figure
reproduced across repeated runs. The probes were throwaway test files, deleted
before #412 and before this change was committed, for the reason in §6.

**An idle per-target client holds no descriptor.** Handle count against the
same process with one client already built:

| clients built | handle delta |
|---|---|
| 1 | 0 |
| 16 | 0 |
| 64 | 0 |
| 256 | 0 |

**Under load, per-target keying adds no connections.** 16 targets under one
upstream, 48 sequential requests through the gateway — three laps of the
rotation — the same traffic in both rows:

| client keying | clients built | backend connections | handle delta |
|---|---|---|---|
| one shared client (no `ca_file`) | 0 | 16 | 45 |
| one client per target (`ca_file` on each) | 16 | 16 | 36 |

Sixteen connections either way: one per target, reused across laps. The handle
deltas include the gateway's listener and the probe's own client, so the
36-against-45 difference is noise. What matters is that neither column grows
with the number of clients.

**What does cost something is memory**, about 33 KiB of working set per extra
client:

| clients | working-set delta | per client |
|---|---|---|
| 16 | 696 KiB | 43.5 KiB |
| 64 | 2164 KiB | 33.8 KiB |
| 256 | 8540 KiB | 33.4 KiB |

So **256 targets, each naming its own `ca_file`, cost about 8 MiB and no
descriptors.**

### Re-verified for #397

The handle figures and the memory figures were re-measured independently for
this change, by the same method, on a release build of `main` at `cebf5ae`,
building clients through `forwarding::build_client` and keeping them alive:

| clients | handle delta | working-set delta | per client |
|---|---|---|---|
| 16 | 0 | 708 KiB | 44.3 KiB |
| 64 | 0 | 2428 KiB | 37.9 KiB |
| 256 | 0 | 9096 KiB | 35.5 KiB |

Zero handles at every count, and per-client memory within a few KiB of the
original run. The connection count under load was not re-measured; it is
covered by the integration tests #412 added.

---

## 3. Why: a pool holds connections to the target it dials

`forwarding::build_client_with_roots` builds a `reqwest::Client`, and a client
owns a connection pool. The pool is **lazy**: it holds connections to the
origin it has been asked for, and it is asked only when a request is routed to
that target. Nothing is dialled when the client is built, so building clients
is not what spends descriptors — dialling targets is.

This gives the distinction the sizing figures depend on:

- a **configured** target is a line in `connduit.toml`. It costs one
  `rustls::ClientConfig` (about 33 KiB, §2) when it names a `ca_file`, and
  nothing at all when it does not, because a target without one shares the
  default client (#412);
- a **dialled** target is one that has received a request. It costs one
  descriptor per connection its pool is holding.

Keying per upstream or per target changes which pool a connection sits in, not
how many connections exist. Sixteen targets receiving traffic need sixteen
connections under either keying; one shared client dialling sixteen origins
holds exactly the same sixteen sockets.

---

## 4. The descriptor arithmetic

At any instant the process holds

```
  reserved          stdio, the listeners, transient files
+ client side       one descriptor per accepted connection, at most limits.max_connections
+ upstream side     one descriptor per open upstream connection
```

The upstream side is the only term targets touch, and they touch it through
traffic, not through configuration:

- at least one connection per target **receiving traffic** — the measured
  sixteen for sixteen targets;
- at most one connection per request in flight to that target, so the whole
  upstream side is bounded by `limits.max_in_flight`, which is a global
  semaphore (`src/capacity.rs`) and is not divided per target;
- plus connections that have gone idle but are still pooled. The client is
  built at reqwest's pool defaults — `pool_idle_timeout` 90 s,
  `pool_max_idle_per_host` `usize::MAX` — so a connection keeps its descriptor
  for up to 90 seconds after the request that opened it finished. This is the
  one case where target count is visible in a descriptor count: if the
  concurrency moves from one target to another inside that window, the first
  target's idle connections are still open while the second target's are being
  made. It is bounded by what the traffic did, not by the file.

**The configured target count appears nowhere in this arithmetic.** That is the
number M02-05 was asked to record, and it is zero.

The `ca_file` of each target is read and closed during validation, one file at
a time, so target count does not raise the transient-file term either.

---

## 5. What this means for `src/config/budget.rs`

`budget::check` compares `limits.max_connections` against
`max(detected soft RLIMIT_NOFILE, 4096) - 32`. **No target term was added, and
none should be**, for two reasons:

1. nothing in the arithmetic of §4 is a function of the configured target
   count, so a target term could only be guesswork;
2. a multiplier or a division by target count would refuse configurations that
   run fine. A startup refusal an operator cannot reproduce by watching the
   process is worse than no check, because it implies a guarantee the gateway
   does not make.

So the acceptance item in #397 — "a test covers a configuration whose target
count pushes it over the budget" — does not apply: there is no such
configuration. What is pinned instead is the opposite property, that target
count does **not** change the verdict:

| Test in `src/config/validation.rs` | Pins |
|---|---|
| `the_connection_budget_ignores_how_many_targets_an_upstream_has` | 1, 4, 16 and 64 targets under one upstream are accepted at `max_connections` equal to the whole budget |
| `the_connection_budget_ignores_how_many_upstreams_the_file_declares` | the same for 2, 8 and 32 upstreams with one target each |
| `the_connection_budget_still_refuses_a_file_above_it_with_many_targets` | the check still fires: the property above is not "everything is accepted" |

Any attempt to make the budget target-aware — dividing the budget by the target
count, or multiplying the requested connections by it — fails the first two.
That is what makes them worth having: the claim in §1 is the mistake they stop
from being made twice.

### The gap that does exist, and is not about targets

The check counts only the client side of §4. A forwarded request holds two
descriptors, and nothing beyond the 32 reserved is kept for the second one, so
a configuration is accepted whose peak demand is close to twice the budget.
That term is the same at one target as at sixteen, so correcting it is not
M02-05's to do silently: it is recorded in **#418**, together with the fact that
correcting it would refuse configurations that validate today. Until it is
decided, the sizing figure an operator needs is in
[`docs/operations/CONFIG_VALIDATION.md`](../operations/CONFIG_VALIDATION.md).

---

## 6. Reproducing the measurement

There is no committed probe, and deliberately so: a test that asserts on a
process-wide handle count fails for reasons that have nothing to do with the
code under test — another test in the same binary opening a socket, an
antivirus hook, a different Windows build. #412's integration tests assert the
properties that must hold (`tests/tls_upstream_tests.rs`: which client is used
for which target, and that a target without a `ca_file` builds none). The
numbers here are a measurement, not an invariant.

To take it again:

1. in a throwaway file under `tests/`, read `HandleCount` and `WorkingSet64`
   for `std::process::id()` by shelling out to
   `Get-Process -Id <pid>` (no dependency, no `unsafe`);
2. snapshot, build N clients through `forwarding::build_client` — or
   `build_client_with_roots` for the `ca_file` case — keep them alive in a
   `Vec`, snapshot again;
3. run the one test alone, release, `--test-threads=1 --nocapture`, so no other
   test's sockets land in the count;
4. delete the file. Record the numbers here instead, with the date and the
   platform.

For the connection count, the mock upstream in `tests/support` counts accepted
connections; drive a rotation through the gateway and read that counter rather
than a handle count.
