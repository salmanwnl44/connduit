# Migrating from v0.1.0 to v0.2.0

v0.2.0 keeps the configuration schema at `version = 2`. Most v0.1.0 files load
unchanged. This guide lists everything that can make a v0.1.0 deployment behave
differently, so you can tell from it alone whether you need to act.

Check first:

```bash
connduit validate --config /etc/connduit/connduit.toml
```

Exit 0 means the file still loads. Exit 3 lists every problem with its field.

## 1. Configurations that no longer validate

| What | v0.1.0 | v0.2.0 | Do this |
|---|---|---|---|
| `limits.max_header_bytes` below `8192` | accepted, and ignored | rejected | raise it to at least `8192`; the HTTP layer cannot use a smaller head buffer |
| `limits.max_in_flight` or `upstreams[].max_in_flight` above `1000000` | accepted; could panic at startup | rejected | lower it |
| `limits.max_header_bytes` above 16 MiB, `limits.max_header_count` above `10000` | accepted | rejected | lower it |
| Any timeout, or `queue_wait`, above `24h` | accepted | rejected | lower it |
| `CONNECT` or `TRACE` in `routes[].methods` | accepted | rejected | remove it; the gateway always answers these with `405` |
| A method in `routes[].methods` with a lower-case letter, such as `"post"` | accepted; the route answered every real `POST` with `405` | rejected | write it in upper case |
| A non-ASCII character in `routes[].match.path`, such as `/café` | accepted; the route could never match | rejected | percent-encode it: `/caf%C3%A9` |
| `upstreams[].queue_wait` without `max_in_flight` on the same upstream | accepted, and ignored | rejected | remove it, or add `max_in_flight` |
| Port `0` in `listeners[].address`, `admin.address`, or an upstream URL | accepted | rejected | choose a fixed port |

## 2. Limits that now take effect

`limits.max_header_count` and `limits.max_header_bytes` were validated in
v0.1.0 but never applied. They are enforced now: a request over either is
answered `431`.

If you copied the example (`100` headers, `16384` bytes), clients that send
larger request heads than that will start receiving `431`. Raise the limits
before upgrading if that applies to you.

## 3. Behaviour that changed

### Requests and responses

| Area | v0.1.0 | v0.2.0 |
|---|---|---|
| `Content-Length` | removed in both directions; every body was chunked | forwarded when unambiguous: fixed-length uploads and responses keep their length, including `HEAD` responses |
| A body on `GET` | silently dropped | forwarded with its length |
| `CONNECT` | `400` | `405` |
| `TRACE` on a path with no route | `404` | `405` |
| Upstream connect timeout | `502 upstream_error` | `504 upstream_timeout` |
| Error body | `{"error":{"code","message"}}` | adds `"request_id"`, equal to the `X-Request-Id` header |
| Paths with `%2E` | forwarded with `%2E` | the dot is decoded and dot segments resolved before routing: `/a/%2E%2E/b` is `/b` |
| Raw `{`, `}`, `^`, `` ` ``, `"`, `<`, `>` in a path | forwarded, re-encoded | `400`; send them percent-encoded |
| Retry on a stale connection | any request without a body | only `GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE` without a body; a bodyless `POST` now gets `502` instead of a replay |
| A client that abandons an upload | the upstream received a complete, shortened request | the upstream request is aborted |

An origin server that only accepted chunked request bodies is unaffected. One
that rejected them now works for fixed-length uploads.

### Deadlines

`read_idle` and `write_idle` now run only while a read or write is actually
stalled. In v0.1.0 they ran from the last successful I/O, which cut healthy
requests. In practice:

- an upstream slower than `write_idle` is no longer cut; `upstream_ttfb` is the
  bound for that wait;
- a response longer than `read_idle` is delivered as long as bytes keep moving;
- a keep-alive connection idle for longer than `read_idle` is closed;
- an upstream that stops sending a response body for `read_idle` is cut, and
  the request is recorded as `upstream_abort`.

If you raised these two timeouts in v0.1.0 to work around cut requests, you can
lower them again.

### Logs and counters

The `request completed` event is written when the exchange **ends**, not when
upstream headers arrive.

| Field or outcome | Change |
|---|---|
| `duration_ms` | the whole exchange, including the response body |
| `upstream_ttfb_ms` | new: dispatch to upstream response headers |
| `upstream_id`, `bytes_in`, `bytes_out` | new |
| `client_abort`, `upstream_abort` | new outcomes; these exchanges were `forwarded` before |
| `upstream_connect_timeout` | new outcome; was `upstream_connect` |
| `upstream_tls` | new outcome, for `https` upstreams |

`/stats` lists 16 outcomes instead of 12. Read entries by their `outcome`
name, not by position. A dashboard that counted `forwarded` as "requests
answered" should add the two abort outcomes if it wants the old meaning.

Log lines still queued at shutdown are written before the process exits.

## 4. New, and optional

Nothing here changes a deployment that does not opt in.

- **Listener TLS.** Add `[listeners.tls]` with `certificate` and `private_key`
  (PEM). Certificates are read at startup; rotate with a restart.
- **Upstream TLS.** A target URL may be `https://`. The certificate is always
  verified against the operating system's trust store. `ca_file` adds a private
  CA for that upstream only.
- **Windows x64.** A release archive and an npm package. Stop the gateway with
  Ctrl+C, Ctrl+Break, or `CTRL_BREAK` sent to its process group.

A v0.1.0 binary rejects a file that uses the new fields, as an unknown field.
Roll back the configuration together with the binary.

## 5. Library users

For programs that embed the crate:

- `forwarding::build_client` and `build_client_with_connect_timeout` return
  `forwarding::ClientError`; `StartupError::Client` carries it.
- `ValidatedConfig` has a new field `tls`, `ValidatedUpstream` has `ca`, and
  `ForwardContext` has `scheme`. Code that builds them by hand must set these.
- A default `reqwest::Client` panics when built in the same process, because
  the crate's TLS feature set has no process-wide crypto provider (ADR-0019).
  Build clients with `forwarding::build_client`.
- `GatewayError::response(request_id)` builds an error with the ID in its body.

## 6. Rolling back

Stop v0.2.0, restore the v0.1.0 binary and the previous configuration file,
start it. Nothing is persisted between versions. The security fixes in
section 3 are lost on rollback: see the published advisories.
