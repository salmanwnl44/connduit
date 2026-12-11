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
| Descriptor budget | connections above the budget (below) | `limits.max_connections` |
| Timeouts | not `<n>ms`/`s`/`m`/`h`, zero, or above `24h` | `timeouts.*`, `upstreams[i].queue_wait` (zero allowed) |
| Queue wait | set without `max_in_flight` on the same upstream: there is no per-upstream permit to wait for | `upstreams[i].queue_wait` |
| Upstream count | none | `upstreams` |
| Upstream id | empty or duplicated | `upstreams[i].id` |
| Target count | none | `upstreams[i].targets` |
| Target URL | scheme not `http` or `https`, missing host, port `0`, credentials, path, query, or fragment; or naming the same origin as an earlier target of the same upstream (`http://host:80` and `http://host` are one origin) | `upstreams[i].targets[j].url` |
| Target CA bundle | set on a target whose URL is not `https`; file missing, not a regular file, over 1 MiB, holding no PEM certificate, or holding one that cannot be a trust anchor | `upstreams[i].targets[j].ca_file` |
| Target CA agreement | two targets of one upstream naming different `ca_file` values, including one naming a file and another naming none. Temporary: one client serves all of an upstream's targets, so one target's extra roots would be trusted when dialling the rest (#395) | `upstreams[i].targets[j].ca_file` |
| Route count | none | `routes` |
| Route id | empty or duplicated | `routes[i].id` |
| Route path | no leading `/`; query or fragment; trailing `/` (except root); empty segment; backslash; control character; `%2F`, `%5C`, or `%00`; a non-ASCII character (percent-encode it); `.` or `..` segment; duplicate `(path_type, path)` | `routes[i].match.path` |
| Methods | empty, not an HTTP token, containing a lower-case letter (methods are case-sensitive), or `CONNECT`/`TRACE` (always answered `405`) | `routes[i].methods` |
| Upstream reference | id not declared | `routes[i].upstream` |
| Rewrite | `strip_prefix` on the root path | `routes[i].rewrite.strip_prefix` |
| Trusted proxy | not an IP or CIDR, host bits set, or prefix too long | `listeners[i].trusted_proxies[j]` |

An exact route and a prefix route may share a path: precedence is deterministic
(exact first), so they are different matches rather than duplicates.

## Targets, rotation, and health

An upstream may declare more than one `[[upstreams.targets]]` entry. Requests
to that upstream are then sent to its targets in rotation, one per request, in
the order the file lists them. Each upstream rotates independently, and nothing
about a request — path, method, headers, or client address — influences which
target it gets.

### Every target of one upstream needs the same `ca_file`

Validation refuses an upstream whose targets name different `ca_file` values,
and that includes the asymmetric case: target 1 naming a bundle and target 2
naming none is refused too.

One HTTP client serves all of an upstream's targets, and it is built from the
first target's trust settings; a `ca_file` **adds** its roots to the operating
system's trust store rather than replacing it. So a bundle written for one
target would also be trusted when dialling every other target of that upstream,
and in the asymmetric case target 2 would be verified against roots nobody
configured for it. While only the first target was ever dialled this could not
happen; rotation dials them all, so the configuration is refused rather than
trust widened silently.

A single target, several targets naming the same `ca_file`, and targets naming
none at all all validate as before. **This is a temporary restriction, not a
design rule:** #395 gives each target its own client and lifts it. Until then,
put a private-CA target and a public-CA target under separate upstreams — which
also keeps each one's trust where an operator can see it.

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
