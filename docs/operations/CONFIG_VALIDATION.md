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
| Targets | not exactly one | `upstreams[i].targets` |
| Target URL | scheme not `http` or `https`, missing host, port `0`, credentials, path, query, or fragment | `upstreams[i].targets[0].url` |
| Target CA bundle | set on a target whose URL is not `https`; file missing, not a regular file, over 1 MiB, holding no PEM certificate, or holding one that cannot be a trust anchor | `upstreams[i].targets[0].ca_file` |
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
- **Bytes count where the socket takes them,** not where the TLS layer accepts
  plaintext. Above TLS a write that reports success means the plaintext was
  buffered; `tokio-rustls` documents exactly that. Only a flush that completes
  proves the socket took the bytes, so that is where they are counted (#333).

Setting it:

- The floor is only as good as the estimate of your slowest legitimate client.
  Start at an order of magnitude below it; `0` is what makes the feature safe
  to ship, not a value picked from a table.
- Bytes are credited when a flush completes, so at a window boundary up to one
  write buffer (`limits.max_header_bytes`, 16 KiB by default) can be in flight
  and uncounted. A client within that margin of the floor may be cut at a
  window edge, which is another reason to set the floor well below the slowest
  client you intend to keep.
- The floor governs the response **body** while the gateway is streaming it.
  It stops judging when that body ends, so the last buffer's worth of a
  response -- again up to `limits.max_header_bytes` -- can still be at the
  socket, unmetered. `write_idle` covers that tail, as it covers any write
  that makes no progress. Both of these are the same consequence: the floor's
  resolution is one write buffer. Do not read `min_response_rate` as the only
  bound on a slow reader; `write_idle` remains the backstop, and a deployment
  that sets the floor should still set a `write_idle` it is willing to wait.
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

## Adding a rule

1. Add the check in `src/config/validation.rs` with a dotted field path.
2. Add a fixture under `tests/fixtures/` that fails only that rule.
3. Add the fixture and its expected field path to `INVALID` in
   `tests/config_tests.rs`.
4. Keep the message operator-facing: say what is wrong and, when useful, what
   is accepted.
