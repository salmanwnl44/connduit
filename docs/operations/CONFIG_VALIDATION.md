# Configuration validation

**Status:** implemented in `src/config/`
**Contract:** [`CONFIGURATION.md`](../../versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md) §"Validation must reject"
**Tests:** `src/config/validation.rs`, `src/config/units.rs`, `tests/config_tests.rs`, `tests/fixtures/`

## When it runs

`connduit validate --config <path>` and every start both call
`connduit::config::load_and_validate`. Nothing is accepted incrementally: the file
is read, deserialized, and checked against every rule before a socket is bound.

## Diagnostics

Every problem in one pass, one per line:

```text
connduit: configuration is invalid in `connduit.toml`:
  timeouts.client_header: must begin with a number, got "soon" (line 15)
  routes[0].methods: invalid HTTP method "GE T"
```

- **File** — always, from the path passed to `--config`.
- **Path** — always, as a dotted field path with array indices
  (`routes[0].match.path`).
- **Line** — when it can be stated without guessing.

Parse failures (malformed TOML, unknown field, wrong type) carry the parser's
line and column directly.

Semantic failures happen after deserialization, where the document's positions
are gone. A line is attached only when the field's final key is assigned exactly
once in the file. `address` appears under both `[[listeners]]` and `[admin]`, so
it reports no line rather than a wrong one; `client_header` appears once, so it
reports its line.

## Rules

| Rule | Rejected when | Field path |
|---|---|---|
| Version | `version != 2`; `1` gets the migration pointer | `version` |
| Listener count | none, or more than one | `listeners` |
| Listener name | empty or duplicated | `listeners[i].name` |
| Listener address | not `host:port`, or port `0` | `listeners[i].address` |
| Listener certificate | file missing, not a regular file, over 1 MiB, or holding no PEM certificate | `listeners[i].tls.certificate` |
| Listener private key | file missing, not a regular file, over 1 MiB, holding no PEM private key, or not belonging to the certificate | `listeners[i].tls.private_key` |
| Admin address | not `host:port`, or port `0` | `admin.address` |
| Admin exposure | non-loopback without `admin.allow_remote = true` | `admin.address` |
| Address conflict | same port and equal or wildcard address | `admin.address` |
| Limits | any cap is `0` | `limits.*` |
| Limit ceilings | `max_in_flight` above `1000000`, `max_header_bytes` above 16 MiB, `max_header_count` above `10000` | `limits.*`, `upstreams[i].max_in_flight` |
| Header cap | below `8192`, the smallest request head the HTTP layer supports | `limits.max_header_bytes` |
| Body size | not `<n>B`/`KiB`/`MiB`/`GiB`, or zero | `limits.max_request_body` |
| Response rate floor | above `1073741824` bytes per second; a negative value is refused by the schema. `0` is accepted and means off | `limits.min_response_rate` |
| Descriptor budget | connections above the budget (below) | `limits.max_connections` |
| Timeouts | not `<n>ms`/`s`/`m`/`h`, zero, or above `24h` | `timeouts.*`, `upstreams[i].queue_wait` (zero allowed) |
| Queue wait | set without `max_in_flight` on the same upstream: there is no per-upstream permit to wait for | `upstreams[i].queue_wait` |
| Upstream count | none | `upstreams` |
| Upstream id | empty or duplicated | `upstreams[i].id` |
| Target count | none | `upstreams[i].targets` |
| Target URL | scheme not `http` or `https`, missing host, port `0`, credentials, path, query, or fragment; or naming the same origin as an earlier target of the same upstream (`http://host:80` and `http://host` are one origin) | `upstreams[i].targets[j].url` |
| Target CA bundle | set on a target whose URL is not `https`; file missing, not a regular file, over 1 MiB, holding no PEM certificate, or holding one that cannot be a trust anchor | `upstreams[i].targets[j].ca_file` |
| Route count | none | `routes` |
| Route id | empty or duplicated | `routes[i].id` |
| Route path | no leading `/`; query or fragment; trailing `/` (except root); empty segment; backslash; control character; `%2F`, `%5C`, or `%00`; a non-ASCII character (percent-encode it); `.` or `..` segment; duplicate `(path_type, path)` | `routes[i].match.path` |
| Methods | empty, not an HTTP token, containing a lower-case letter (methods are case-sensitive), or `CONNECT`/`TRACE` (always answered `405`) | `routes[i].methods` |
| Upstream reference | id not declared | `routes[i].upstream` |
| Rewrite | `strip_prefix` on the root path | `routes[i].rewrite.strip_prefix` |
| Trusted proxy | not an IP or CIDR, host bits set, or prefix too long | `listeners[i].trusted_proxies[j]` |

An exact route and a prefix route may share a path: precedence is deterministic
(exact first), so they are different matches rather than duplicates.

`limits.min_response_rate` is the one field in `[limits]` where `0` is
meaningful rather than wrong; see below.

## Targets, rotation, and health

An upstream may declare more than one `[[upstreams.targets]]` entry. Requests
to that upstream are then sent to its targets in rotation, one per request, in
the order the file lists them. Each upstream rotates independently, and nothing
about a request — path, method, headers, or client address — influences which
target it gets.

### A target's `ca_file` applies to that target alone

Each target gets its own HTTP client, built from its own trust settings. A
`ca_file` **adds** its roots to the operating system's trust store rather than
replacing it, and those extra roots are used only when dialling the target that
named them.

So two targets of one upstream may name different `ca_file` values, and the
asymmetric case validates too: one target naming a private bundle and another
naming none is fine. The one that names none is verified against the operating
system's roots alone.

This is what makes a per-target `ca_file` mean what it says. Clients were once
keyed per upstream and built from the first target's trust settings, which would
have trusted one target's extra roots when dialling its siblings — so while that
was true, an upstream whose targets disagreed was refused rather than having its
trust widened silently. Keying clients per target removes the cause, and with it
the restriction.

The cost is memory, not descriptors: see
[Sizing with several targets](#sizing-with-several-targets).

### A target that is down keeps its share

**Rotation is not health checking, and 0.3.0 has none.** Nothing in this
release observes whether a target is up, so a target that is down keeps
receiving its full share of the rotation until 0.4.0 adds per-target health
state ([ADR-0021](../architecture/adr/0021-milestone-structure-to-1.0.md)).

The arithmetic is the whole of it: with `N` targets under one upstream and one
of them down, roughly `1/N` of that upstream's requests fail. With two targets
and one down, half of them do. **Adding a second target raises the number of
requests that fail when one backend dies; it does not lower it.** A single
target that is down fails every request to its upstream, which an operator
notices at once; two targets with one down fail half of them intermittently,
which is harder to see and no better to serve.

So multiple targets in 0.3.0 are **load spreading, not failover and not high
availability**. Do not deploy them as a way to survive a backend going away.
("Static redundancy" is the milestone's name in
[ADR-0021](../architecture/adr/0021-milestone-structure-to-1.0.md), not a
description of this behaviour.)

### The one mitigation, and its limits

[ADR-0022](../architecture/adr/0022-cross-target-failover-on-connect.md) allows
a request whose **connection** to the chosen target fails to be tried once on
another target, under the limits ADR-0012 and ADR-0017 already impose: one
extra attempt per request, and only for a request with no body using an
idempotent method (`GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE`). A target that
refuses connections outright is therefore largely survivable for that class of
request, and for nothing else: any request with a body, and every
non-idempotent method, sees the failure. Two targets do not mean two retries.
(The fail-over itself is the remaining half of #398; until that lands, and for
every request these limits exclude, a failed connection is answered `502` with
log outcome `upstream_connect`.)

**Nothing else moves a request to another target.** A target that accepts a
connection and then fails or stalls is not failed over: the request head has
reached it and it may already have acted, so the exchange runs out
`timeouts.upstream_ttfb` and is answered `504` with log outcome
`upstream_timeout`. A hung target is the failure mode this release handles
worst, and it is the one health checking closes in 0.4.0.

### There is no "no healthy target" response

Nothing in 0.3.0 can make a target ineligible, so the eligible set is never
empty and the `503` for an empty one does not exist here; it moved to 0.4.0
with the health machine (#405). An upstream whose targets are all failing
produces the per-request answers above — `502` or `504` — not a `503`.

## Minimum response throughput

```toml
[limits]
# Bytes per second a client must take while a response body is written to it.
# 0, the default, turns the floor off.
min_response_rate = 0
```

`write_idle` bounds how long a client may take *nothing*. It cannot bound a
client that takes a byte every few seconds, which resets an inactivity timer
for ever while holding a connection, a buffer, and an upstream slot. This is
the other bound. ADR-0023 records the decision and the prior art behind it.

| Property | Value |
|---|---|
| Unit | bytes per second, as a plain integer |
| Default | `0`, meaning off. No deployment changes behaviour on upgrade |
| Window | fixed at **10 seconds**, documented and not configurable |
| First window | **exempt**: a response whose first bytes are few or slow is never cut for it |
| Measured on | bytes the socket accepted, counted below the TLS layer (ADR-0024, ADR-0025) |
| Scope | global; there is no per-route override |
| On failure | the connection is cut and the request is logged `client_too_slow`. No status is sent: the response head has gone already |

How it is measured:

- **A tumbling window.** Each 10-second window requires
  `min_response_rate * 10` bytes of its own. Nothing carries forward, so a
  client cannot earn silence with an earlier burst. The earliest a client can
  be cut is therefore two windows -- the exempt one and the one it fails --
  after the response started.
- **Only while the gateway owes the client bytes.** The window runs while the
  gateway is holding bytes this client will not take. It does not run between
  requests on a keep-alive connection, and time the gateway spends waiting for
  the upstream is not charged to the client.
- **Bytes count where the socket accepted them,** not where the TLS layer
  accepts plaintext and not where a flush completes. Above TLS a write that
  reports success means the plaintext was buffered; `tokio-rustls` documents
  exactly that (#333). A completed flush does prove the socket took what was
  written -- but over TLS **no flush completes at all while a response is
  streaming**, so crediting one would have counted zero bytes for every window
  of every TLS response (#415). The floor is credited from the socket byte
  counter kept below the TLS layer, which is the counter the write deadline
  reads (ADR-0024, ADR-0025).
- **The count is bytes on the wire, not body bytes.** TLS record headers and
  MACs are counted with the payload, measured at about 0.1% above the body, so
  a floor measured here is marginally generous. That is far inside any rate an
  operator would set.
- **Socket acceptance is not delivery.** The counter says the operating system
  took the bytes, not that the client read them, so a client that stops reading
  still has one kernel send buffer plus one 64 KiB TLS buffer accepted on its
  behalf -- 256,397 bytes on Windows loopback -- before the counter stops
  advancing. That one-off start-up overrun lands in the response's exempt first
  window, and nothing carries forward out of a window, so it cannot buy a later
  one.

Setting it:

- The floor is only as good as the estimate of your slowest legitimate client.
  Start at an order of magnitude below it; `0` is what makes the feature safe
  to ship, not a value picked from a table.
- Nothing lags at a window boundary: what the socket took is credited on the
  poll that took it. The generosity is at the other end -- the start-up
  overrun above, one socket buffer's worth of bytes a client is credited with
  before it has read any of them -- which is another reason to set the floor
  well below the slowest client you intend to keep rather than just under it.
- The floor governs the response **body** while the gateway is streaming it.
  It stops judging when that body ends, and because a byte counts when the
  socket accepts it, the tail of a response can be sitting in a socket buffer,
  counted and not yet read. `write_idle` covers that tail, as it covers any
  write that makes no progress. Do not read `min_response_rate` as the only
  bound on a slow reader; `write_idle` remains the backstop, and a deployment
  that sets the floor should still set a `write_idle` it is willing to wait.
- **A `write_idle` below twenty seconds takes the attribution, not the
  protection.** The earliest the floor can cut is two windows, so with
  `timeouts.write_idle` under `2 x 10 s` a client that stops dead is cut by
  the deadline first and logged `client_abort`, never `client_too_slow`. The
  floor still does its own job in that configuration — a client taking a few
  bytes every few seconds resets the deadline for ever while the window
  accrues, and that is the case the floor exists for — but `client_too_slow`
  stops being the signal for a client that goes silent. The shipped default,
  `write_idle = "30s"`, is above the threshold. If you tighten it below twenty
  seconds, read `client_abort` as covering both. The threshold is two windows
  of wall clock and nothing else: the socket's start-up overrun is absorbed by
  the exempt first window, so it does not move it.
- The 10-second window is an engineering assumption: long enough to ride out a
  congestion-window dip or a retransmit. If healthy clients are being cut, it
  is the first thing to re-examine, and ADR-0023 says to supersede the decision
  rather than quietly change the constant.

## TLS files

An upstream target may name a `ca_file`; it is read and checked the same way.

`[listeners.tls]` is optional. When present, `connduit validate` and every
start read both files and build the listener's TLS identity from them, so a
wrong path, a truncated file, or a key that belongs to another certificate is a
validation error with a field path, not a failure at the first handshake.

- Relative paths are resolved against the process's working directory.
- Diagnostics name the file and the problem. They never contain file contents.
- On Windows, write paths as TOML literal strings (`'C:\tls\key.pem'`) so
  backslashes are not read as escapes.

## File-descriptor budget

The connection limit is checked against the descriptors the process can expect:

```
budget = max(detected soft RLIMIT_NOFILE, 4096) - 32
```

- On Linux the soft limit is read from `/proc/self/limits`.
- On Windows there is no `RLIMIT_NOFILE`: sockets are kernel handles bounded by
  memory, not by a per-process table. The budget is a fixed ceiling of
  `1000000` connections, the same as the in-flight ceiling.
- Elsewhere, or when the limit is `unlimited`, only the floor applies.
- The 4096 floor exists so that validating from a shell with a low `ulimit -n`
  does not reject a configuration that the service unit can serve. Operators
  whose soft limit is lower than their connection limit must raise it; the
  startup log reports the limit that is actually in force.
- The 32 reserved descriptors cover stdio, the public listener, and transient
  files.

This is an engineering assumption, not a line from the contract, and is
recorded here so it can be challenged.

**What the budget does not cover.** It bounds the accepted connections only. A
request that is being forwarded also holds a descriptor for the upstream
connection, and nothing beyond the 32 reserved is kept for it, so size the
process descriptor limit from the figure below rather than from
`max_connections` alone. The open decision is #418.

### Sizing with several targets

An upstream may name several targets. Adding one costs **no descriptor**, and
the figure to size the process descriptor limit against does not change when
one is added:

```
descriptor limit >= limits.max_connections + limits.max_in_flight + 32
```

- `max_connections` is the client side: one descriptor per accepted connection.
- `max_in_flight` is the upstream side: a request being forwarded holds one
  upstream connection, and in-flight requests are capped globally, not per
  target.
- **Do not multiply by the number of targets.** A target's connection pool
  holds connections to the target it dials and to nothing else, so the
  descriptors in use track the targets **actually receiving traffic**, not the
  targets the file configures. Sixteen targets serving a stream of requests
  were measured holding sixteen upstream connections — the same sixteen a
  single shared client holds when it dials the same sixteen origins.
- An idle target holds nothing. A target that stops receiving traffic releases
  its connections when they time out of the pool, which is 90 seconds after the
  last request on each.
- Rotation across targets does make the upstream side wider for up to those 90
  seconds: connections to the target traffic has just left are still pooled
  while connections to the new one are being made. Operators who run close to
  their descriptor limit should add `max_in_flight` once more for that window.

**Pools.** A target that names a `ca_file` gets its own client, and therefore
its own connection pool, so that its extra trust roots are never used to dial
anything else; a target that names none shares the default client, and its
pool. More pools is not more sockets: a pool holds only the connections
its own target needs, so the same traffic over the same targets opens the same
connections either way.

What a target does cost is memory: about **33 KiB** for a target that names a
`ca_file`, because its client carries its own TLS configuration, and
**nothing** for a target that does not. A hundred targets with private CAs is
roughly 3 MiB.

The measurements behind these numbers, and why the descriptor budget check
takes no target count, are in
[`docs/engineering/TARGET_RESOURCE_COST.md`](../engineering/TARGET_RESOURCE_COST.md).

## Adding a rule

1. Add the check in `src/config/validation.rs` with a dotted field path.
2. Add a fixture under `tests/fixtures/` that fails only that rule.
3. Add the fixture and its expected field path to `INVALID` in
   `tests/config_tests.rs`.
4. Keep the message operator-facing: say what is wrong and, when useful, what
   is accepted.
