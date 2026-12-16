# Operations runbook

**Status:** v0.1.0
**Audience:** on-call operator
**Rule:** every behaviour described here exists and is tested; the test is named
so it can be re-run.

This replaces the v0.0.1 baseline. Claims that no longer hold for v0.1.0 —
OTLP traces, `/live` and `/ready`, certificate rotation, dashboards — are gone.
The endpoint names are `/livez`, `/readyz`, and `/stats`.

---

## 1. Service overview

| Item | v0.1.0 value |
|---|---|
| Service | Connduit HTTP reverse proxy |
| Criticality | Tier 1 — on the request path |
| Runtime | Rust, async, multi-threaded, one process |
| State | Stateless; configuration is loaded at startup |
| Liveness | `GET /livez` on the admin listener |
| Readiness | `GET /readyz` on the admin listener |
| Statistics | `GET /stats` on the admin listener |
| Logs | One JSON object per line on stderr |
| Traces | **Not implemented** in v0.1.0 |

The admin listener is loopback-only by default. See
`docs/security/ADMIN_EXPOSURE.md` before changing that.

---

## 2. First five minutes

When paged, answer these before changing anything:

1. **What changed?** Deploy, configuration change, upstream change, traffic
   spike.
2. **What is the blast radius?** One route, one upstream, or every request.
3. **Which signal fired?** Errors, latency, capacity, or a dependency.
4. **Is the gateway or the upstream responsible?** Compare `duration_ms` with
   the `outcome`; `upstream_timeout` points at the backend, `forwarded` points
   past the gateway.
5. **What is the safest mitigation?** Drain, raise a limit, roll back the
   configuration, or wait.

Record the timeline as you go.

---

## 3. Validate and start

```bash
connduit validate --config /etc/connduit/connduit.toml
connduit --config /etc/connduit/connduit.toml
```

| Exit | Meaning |
|---:|---|
| 0 | valid / clean stop |
| 1 | startup or runtime failure that is not configuration |
| 2 | usage error |
| 3 | missing, malformed, or semantically invalid configuration |

Validation never binds. Diagnostics name the file, the field path, and a line
when it is unambiguous:

```text
connduit: configuration is invalid in `/etc/connduit/connduit.toml`:
  listeners[0].address: invalid socket address "localhost"; expected host:port (line 5)
```

Startup order: validate → build client → bind public → bind admin → log
`listening`. Either bind failing exits 1 with `cannot bind to <address>`.

The full rule set is [`CONFIG_VALIDATION.md`](CONFIG_VALIDATION.md).

---

## 4. Logs and correlation

A request produces one `request completed` event. It is written when the
exchange **ends**: for a gateway error that is when the response is built; for
a forwarded request it is when the response body has been relayed, has failed,
or has been abandoned.

| Field | Meaning |
|---|---|
| `request_id` | also returned as `X-Request-Id` |
| `route_id` | matched route, or `-` |
| `upstream_id` | upstream selected for the request, also when the forward failed; `-` when none was selected |
| `upstream_target` | the target that upstream's rotation chose, as an origin URL, also when the forward failed; `-` when no target was chosen. It is the only place the target is reported: no counter is labelled by target, because the number of targets is configuration and `/stats` has a fixed shape. With several targets behind one upstream, this field is what tells you whether errors come from one target or all of them — group the failing lines by it. A request that failed over names one target and not two: the one that served it, or the one whose failure was answered |
| `method`, `status` | what happened; for an aborted stream, the status already sent. `499` with `client_abort` means the connection ended before the gateway had a response: the client left, or an idle deadline closed the connection. It is a log value only; nothing was sent |
| `duration_ms` | the whole exchange, including the response body |
| `upstream_ttfb_ms` | dispatch to upstream response headers; absent unless forwarded |
| `bytes_in`, `bytes_out` | request-body bytes sent upstream, response-body bytes relayed |
| `outcome` | `forwarded`, `forwarded_after_retry`, `client_abort`, `upstream_abort`, `route_not_found`, `method_not_allowed`, `bad_request`, `internal_error`, `upstream_error`, `upstream_connect`, `upstream_tls`, `upstream_connect_timeout`, `upstream_timeout`, `capacity_exceeded`, `payload_too_large`, `not_implemented`, `client_timeout`, `client_too_slow` |

`client_too_slow` means the gateway cut the connection because the client took
bytes more slowly than `limits.min_response_rate` while a response was being
written to it. It appears only when that floor is configured; it is off by
default. The logged `status` is the one already sent, because the response head
had gone before the floor could trigger, and nothing further was sent.

Paths, queries, headers, and bodies are never logged. Credentials, cookies, and
query values cannot leak through a line
(`tests/security/log_contract.rs`).

The writer is bounded. When the queue is full, lines are **dropped and
counted**; the count is `log_drops_total` on `/stats`.

---

## 5. Health and drain

| Endpoint | Accepting | Draining |
|---|---|---|
| `/livez` | `200 ok` | `200 ok` |
| `/readyz` | `200 ready` | `503 draining` |
| `/stats` | `200` | `200` |

The drain starts on:

| Platform | Event |
|---|---|
| Linux, macOS | `SIGTERM`, `SIGINT` (Ctrl+C) |
| Windows | Ctrl+C, Ctrl+Break, closing the console window, system shutdown |

Windows has no `SIGTERM`. A supervisor stops the gateway by sending
`CTRL_BREAK` to its process group. `taskkill /F` ends it without a drain, as
`kill -9` does on Unix. When the console window is closed or the system shuts
down, Windows ends the process after a few seconds whether or not the drain has
finished, so the ten-second bound below is an upper limit there, not a
guarantee. Running as a Windows service is not supported.

Then:

1. readiness flips to false **before** the public listener is notified;
2. the public listener stops accepting;
3. in-flight requests get up to **10 s** (`DRAIN_TIMEOUT`);
4. the admin listener stays up during the window so `/readyz` is observable;
5. exit 0.

Over the bound the process exits non-zero with
`graceful shutdown exceeded its 10s drain bound`. Treat that as an incident
(`tests/server_tests.rs::draining_is_bounded`).

A load balancer should stop sending traffic when `/readyz` returns 503.

### Idle deadlines

`read_idle` and `write_idle` run only while the gateway is actually waiting for
bytes (`src/idle.rs`):

| Situation | Bound | Log outcome |
|---|---|---|
| A write to the client makes no progress | `write_idle`, then the connection is aborted | `client_abort` |
| The client takes bytes, but below the configured floor | `limits.min_response_rate` over a fixed 10 s window, measured on the same socket byte count as the row above, the first window of each response exempt; then the connection is cut | `client_too_slow` |
| The client stalls while sending a request body the gateway is reading | `read_idle` | `client_timeout`, answered `400` |
| A request with a body waits for a capacity slot or an upstream connection | `queue_wait`, `upstream_connect`; `read_idle` does not run until the body is read | `capacity_exceeded`, `upstream_connect`, `upstream_connect_timeout` |
| The upstream stops sending a response body | `read_idle` between chunks, then the client connection is aborted | `upstream_abort` |
| A keep-alive connection waits for its next request | closed after `read_idle` | none |
| The gateway waits for upstream response headers | `upstream_ttfb` | `upstream_timeout` |

An upstream that stops reading a request body is covered by the last row until
it answers, and by the response rows afterwards.

"Makes no progress" in the first row means **the socket accepted no bytes**,
counted below the TLS layer (ADR-0024). It does not mean the client read them:
a client that stops reading absorbs one kernel send buffer, plus one 64 KiB TLS
buffer on a `tls` listener, and is cut one `write_idle` period after the socket
stops accepting. Size `write_idle` for the slowest client you intend to serve,
not for the fastest detection of a stalled one.

The throughput floor in the second row is the one bound here that is not an
inactivity timer: `write_idle` cannot catch a client that takes a byte every
few seconds, because every byte resets it. It counts the same bytes the row
above does -- what the socket accepted, below the TLS layer (ADR-0025) -- so
the two bounds cannot disagree about whether anything moved, and both read
"bytes on the wire" rather than body bytes. The floor is off unless
`limits.min_response_rate` is set; see
`docs/operations/CONFIG_VALIDATION.md` for how to set it and what the fixed
window means. A rise in `client_too_slow` on `/stats` after a change to that
setting means the floor is now catching real clients: compare it with
`client_abort` before and after, and lower the rate rather than widening the
window, which is not configurable.

A `write_idle` under twenty seconds -- two windows, the earliest the floor can
cut -- means a client that stops dead is cut by the deadline and logged
`client_abort`, so `client_too_slow` stays at zero while the floor is on and
working on slower-than-floor clients. The shipped default is `30s`, above the
threshold. If yours is tighter, read `client_abort` as covering both. The
socket's start-up overrun lands in the exempt first window, so it does not
move that twenty seconds either way.

### TLS

A listener with a `[listeners.tls]` table terminates TLS; see
`docs/operations/CONFIG_VALIDATION.md` for the files.

| Situation | What happens | Where it shows |
|---|---|---|
| Certificate or key file wrong at start | exit 3 with the field path | stderr |
| Client fails the handshake, or sends plaintext | the connection is closed | nowhere: there is no request, so no event and no counter |
| Client stalls mid-handshake | closed after `timeouts.client_header` | nowhere |
| Certificate rotation | replace the files, then restart | `/readyz` during the drain |
| Certificate about to expire | nothing: the gateway does not check | monitor it externally |

Handshake failures on the listener are not logged or counted in v0.2.0. A
sudden drop in `requests_total` with no errors is the symptom of a listener
certificate problem; test with `openssl s_client -connect host:port`.

For `https` upstreams, a certificate or handshake problem is the
`upstream_tls` outcome; see section 7.7.

Testing a listener that uses a private CA from Windows: the bundled `curl`
uses Schannel, which checks certificate revocation. A private CA usually
publishes no revocation list, and the request then fails without printing
anything. Use `curl --ssl-no-revoke --cacert ca.pem ...`.

---

## 6. Counters and alerting

`/stats` returns readiness, uptime, and the bounded counters:

```json
{
  "ready": true,
  "uptime_seconds": 3600,
  "requests_total": 1000,
  "retries_total": 2,
  "capacity_rejections_total": 0,
  "log_drops_total": 0,
  "outcomes": [{"outcome": "forwarded", "count": 997}]
}
```

| Counter | Meaning | Alert |
|---|---|---|
| `requests_total` | requests entering the handler | rate anomaly only |
| `outcomes[]` | fixed per-outcome counts, recorded when each exchange ends | sustained `internal_error`; a rise in `upstream_abort` means responses are being cut mid-stream |
| `retries_total` | second attempts: a stale-connection retry on the same target, or a cross-target fail-over when a connection could not be established | a spike means a backend closes pooled connections, or — on an upstream with several targets — that one of them is refusing connections or not answering them at all |
| `capacity_rejections_total` | 503 refusals | sustained: limits too low or a flood |
| `log_drops_total` | dropped log lines | **any** increase: audit data is being lost |

---

## 7. Playbooks

### 7.1 High 5xx (`internal_error`)

1. Check the `outcome` distribution: is it one route or all?
2. `internal_error` means the gateway itself — capture the startup log and the
   affected `request_id`.
3. Roll back the configuration if it changed recently (restart with the previous
   file; there is no hot reload).

### 7.2 Latency regression

1. Compare `duration_ms` before and after the change.
2. Split by `outcome`: `upstream_timeout` blames the backend. For `forwarded`,
   compare `upstream_ttfb_ms` with `duration_ms`: a high first value is a slow
   backend, a large gap is a long or slow body.
3. Check `retries_total`; retries add a second attempt. A fail-over away from a
   target that is not answering connections costs a full `timeouts.upstream_connect`
   before the second attempt starts, so on an upstream with several targets a
   latency step of about that size, with `retries_total` climbing, means one
   target has gone silent rather than that the backends have slowed down.
4. Check `capacity_rejections_total`; a flood of 503s looks like latency to
   callers.

### 7.3 Capacity refusals (`503 capacity_exceeded`)

1. `capacity_rejections_total` confirms the cause.
2. Decide: raise `limits.max_in_flight` (global) or the upstream
   `max_in_flight`, or set a non-zero `queue_wait` for that upstream.
3. Raising limits without checking the descriptor budget fails validation when
   `max_connections` exceeds it (`docs/operations/CONFIG_VALIDATION.md`).

### 7.4 File-descriptor exhaustion

The connection limit is validated against `max(detected RLIMIT_NOFILE, 4096) -
32`. Symptoms: accept errors, connection resets, rising 502s.

1. Confirm the process limit: the startup log reports `max_connections`.
2. Raise the unit's `LimitNOFILE` before raising `limits.max_connections`.
3. Restart; the validation will accept the new pair if the budget allows it.

The limit to size against is `max_connections + max_in_flight + 32`: the
validated budget covers the accepted connections only, and a forwarded request
also holds an upstream connection. Adding a target to an upstream does not
raise that figure — see "Sizing with several targets" in
`docs/operations/CONFIG_VALIDATION.md`.

### 7.5 Log drops

`log_drops_total` increasing means the bounded queue overflowed. Audit data is
missing.

1. Check whether the process is in a request storm.
2. Reduce log volume only by reducing traffic or raising `logs` capacity in a
   future release; v0.1.0 has a fixed queue.

### 7.6 Configuration load failure (exit 3)

Read the diagnostic. It names the file, the field path, and often the line.
Common causes: schema `version = 1` (see
`docs/operations/migration-v0.0.1-to-v0.1.0.md`), a non-loopback admin address
without `allow_remote = true`, or a duplicate id.

### 7.7 Upstream outage

`upstream_connect` / `upstream_connect_timeout` / `upstream_timeout` dominate.

`upstream_tls` is different: the upstream was reached, but its certificate was
not trusted, had expired, or was for another name, or the handshake broke. It
is never retried. Check the certificate the upstream presents, the host name in
the target URL, and whether a private CA needs a `ca_file`.

1. Confirm the target URL and resolution (`upstream_connect` includes DNS).
2. Check `timeouts.upstream_connect` and `timeouts.upstream_ttfb`.
   On Windows a refused connection takes about two seconds to fail, because
   the operating system retries before it reports the refusal. With either
   deadline at or below that, an upstream that is simply down is reported as
   `504` (`upstream_connect_timeout` or `upstream_timeout`) instead of
   `502 upstream_connect`. On Linux and macOS the refusal is immediate. Read
   the three outcomes together when diagnosing a dead upstream.
3. The gateway does not retry timeouts or connect failures; a retry only
   applies to one stale pooled connection.

---

## 8. Deploy and rollback

**Deploy**

1. `connduit validate --config <new>` on the host.
2. Start the new process on new ports, or drain the old one first.
3. Move traffic only after `/readyz` returns 200.

**Rollback**

1. Put the previous configuration file back.
2. `SIGTERM` the current process and wait for exit 0.
3. Start the previous binary/configuration; confirm `/readyz`.

There is no hot reload: every configuration change is a restart.

---

## 9. Escalation and post-incident

Escalate when:

- the drain bound is exceeded twice in a row;
- `log_drops_total` grows without a traffic explanation;
- a 5xx persists after rollback;
- validation rejects a file that was previously accepted.

After the incident, record the timeline, the counter values, and the exact
configuration diff. File a follow-up for every telemetry gap you hit.

---

## 10. Known gaps in v0.1.0

No TLS, authentication, rate limiting, retries beyond one stale-connection
attempt, caching, WebSockets, HTTP/2, hot reload, traces, or dashboards. See
[`SUPPORT_MATRIX.md`](SUPPORT_MATRIX.md) for the full list.
