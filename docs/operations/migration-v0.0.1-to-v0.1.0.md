# Migrating a configuration from v0.0.1 to v0.1.0

v0.1.0 changes the configuration schema. This is a **breaking change**, recorded in
ADR-0005. A v0.0.1 file is rejected rather than partially parsed, so the failure is
visible instead of silently misapplied.

## What changed

| Area | v0.0.1 | v0.1.0 |
|---|---|---|
| Schema version | `version = 1` | `version = 2` |
| Listener | `[server] address` | `[[listeners]] name, address, trusted_proxies` |
| Upstream target | `url` on the upstream | `[[upstreams.targets]] url` |
| Limits | none | `[limits]` connection, in-flight, header, body caps |
| Timeouts | one fixed 10 s to headers | `[timeouts]` five separate deadlines |
| Admin | none | `[admin] address` (loopback by default) |
| Route matching | prefix only | `[routes.match] path_type = "prefix" | "exact"` |
| Rewrite | none | `[routes.rewrite] strip_prefix` |

## Before

```toml
version = 1

[server]
address = "127.0.0.1:8080"

[[upstreams]]
id = "users"
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
path = "/api/users"
methods = ["GET", "POST"]
upstream = "users"
```

## After

```toml
version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8080"
trusted_proxies = []

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "60s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "127.0.0.1:9901"

[[upstreams]]
id = "users"
max_in_flight = 200
queue_wait = "0s"

[[upstreams.targets]]
url = "http://127.0.0.1:3001"

[[routes]]
id = "users-api"
methods = ["GET", "POST"]
upstream = "users"

[routes.match]
path_type = "prefix"
path = "/api/users"

[routes.rewrite]
strip_prefix = false
```

## Procedure

1. Copy the v0.1.0 example from the pack: `versions/connduit-v0.1.0-engineering-pack/config/connduit.example.toml`.
2. Move the address from `[server]` to `[[listeners]]`.
3. Move each `url` under `[[upstreams.targets]]` for the matching upstream.
4. Add `[routes.match]` with the old `path` and `path_type = "prefix"`.
5. Set the timeouts and limits you actually want — do not copy the defaults blindly.
6. Set `[admin] address` to a loopback address.
7. Run `connduit validate --config connduit.toml` and fix every reported field.
8. Only then start the gateway.

## Behaviour changes to expect

- **Paths are normalized once** and matched on the normalized form. Encoded slashes (`%2F`), encoded backslashes (`%5C`), NUL, and invalid percent-encoding are rejected with `400`.
- **Deadlines are split.** The single 10-second header deadline becomes five deadlines. A long stream is now bounded by `read_idle` and `write_idle` rather than one total limit.
- **Capacity is bounded.** Requests beyond the queue wait receive `503` with `Retry-After` instead of queueing indefinitely.
- **New status codes** appear: `413` for oversized bodies, `501` for upgrade requests, `503` for capacity.
- **The admin listener exists.** It is separate and defaults to loopback.

## If you are on Windows

v0.1.0 does not publish a Windows binary (ADR-0006). Stay on v0.0.1 or run under WSL until Windows re-enters scope.
