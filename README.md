# Connduit

A small, configurable HTTP reverse proxy, written in Rust.

> **Status: developer preview, v0.2.1.** Pre-1.0, so a minor version may change
> behaviour; every breaking change is listed in the
> [changelog](CHANGELOG.md). Not security-audited. See
> [Not in this version](#not-in-this-version).
>
> **Latest release:** [v0.2.1](https://github.com/salmanwnl44/connduit/releases/tag/v0.2.1)
> — archives, `SHA256SUMS`, and build provenance, for every channel below.
>
> **Upgrade to v0.2.1.** v0.1.0 and v0.2.0 have published security
> advisories; see the [changelog](CHANGELOG.md). Coming from v0.1.0, read the
> [migration guide](docs/operations/migration-v0.1.0-to-v0.2.0.md).

## Install

| Channel | Command | Notes |
|---|---|---|
| [crates.io](https://crates.io/crates/connduit) | `cargo install connduit` | builds from source; needs a linker |
| [npm](https://www.npmjs.com/package/@connduit/connduit) | `npm install --global @connduit/connduit` | downloads a prebuilt binary; the command is still `connduit` |
| [GitHub releases](https://github.com/salmanwnl44/connduit/releases) | download an archive | Linux x64 (glibc, musl), Linux ARM64, macOS ARM64; Windows x64 from v0.2.0 |
| Container | `docker build --tag connduit .` | builds from the [`Dockerfile`](deploy/README.md); no image is published |

`cargo install` needs `build-essential` on Linux, the MSVC build tools on
Windows, and the Xcode command line tools on macOS. Platform support and the
exact artefacts are in the
[support matrix](docs/operations/SUPPORT_MATRIX.md).

## What it does

- One public HTTP/1.1 listener, plaintext or TLS with your own certificate,
  plus a separate read-only admin listener.
- `http` and `https` upstreams; an `https` upstream's certificate is always
  verified.
- TOML configuration, schema version 2, validated at startup with field-level
  diagnostics.
- Paths normalized exactly once, then routed: an exact match wins, otherwise the
  longest prefix matching at a segment boundary.
- An explicit method allowlist per route, with `405` and an `Allow` header.
- Forwards to one origin-only upstream per route, streaming both directions, with
  optional `strip_prefix` rewriting.
- Separate deadlines for client headers, upstream connect, upstream response
  headers, read idle, and write idle.
- Bounded in-flight capacity, globally and per upstream, answered with `503` and
  `Retry-After`.
- A request-body cap enforced before forwarding and again while streaming.
- One stale-connection retry for idempotent requests without a body.
- `/livez`, `/readyz`, and `/stats` on the admin listener, backed by bounded
  counters.
- One structured JSON log event per request, correlated with `X-Request-Id`.
- Graceful shutdown with a bounded drain: Ctrl+C and `SIGTERM` on Unix; Ctrl+C,
  Ctrl+Break, and console close on Windows.

## Quick start

```bash
cp config/connduit.example.toml connduit.toml
# edit the listener address and the upstream URLs

connduit --config connduit.toml
```

The example expects upstreams on `127.0.0.1:3001` and `127.0.0.1:3002`, listens
on `127.0.0.1:8080`, and serves the admin listener on `127.0.0.1:9901`:

```bash
curl -i http://127.0.0.1:8080/api/users
curl -s http://127.0.0.1:9901/readyz
curl -s http://127.0.0.1:9901/stats
```

`connduit validate --config connduit.toml` checks a file without binding a
listener.

There is no default configuration path, no environment interpolation, and no
hot reload. The process reads exactly the file passed to `--config`. Proxy
environment variables such as `HTTP_PROXY` are ignored: an upstream request
goes to the configured target.

Operators: see the [operations runbook](docs/operations/RUNBOOK.md) for startup, readiness, drain, and counters.

A complete worked example, with TLS, four backend services, and a script that
checks about 120 behaviours end to end, is in
[`examples/storefront/`](examples/storefront/). An AI gateway in front of
several model providers, with a page that shows which features are in use and
what each one did, is in [`examples/ai-gateway/`](examples/ai-gateway/). A load and
fault lab that measures throughput, pushes past every limit, and restarts a
backend under load is in
[`examples/delivery-platform/`](examples/delivery-platform/). A page where every
feature can be run and checked in the browser is in
[`examples/explorer/`](examples/explorer/).

## Configuration

The full contract is
[`CONFIGURATION.md`](versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md).
In short:

- `version` must be `2`. A `version = 1` file is the v0.0.1 schema and is
  rejected with a pointer to
  [`docs/operations/migration-v0.0.1-to-v0.1.0.md`](docs/operations/migration-v0.0.1-to-v0.1.0.md).
- `[[listeners]]` requires `name` and `address`; there is no implicit default.
- `[admin]` binds loopback by default; a non-loopback address is refused unless
  `allow_remote = true` is set deliberately.
- Upstream URLs are origin-only `http://` or `https://`: no path, query,
  credentials, or fragment. An `https` upstream is always verified; `ca_file`
  adds a private CA for that upstream only.
- Route paths start with `/`, are matched case-sensitively without
  percent-decoding, and only the root path may end in `/`.
- Unknown fields are rejected.

Invalid configuration prevents the listener from starting and reports every
problem at once. Each line names the field path, and a line number when the key
appears once in the file:

```text
connduit: configuration is invalid in `connduit.toml`:
  version: unsupported version 3; expected 2 (line 1)
  listeners[0].address: invalid socket address "localhost"; expected host:port (line 5)
  routes[0].methods: invalid HTTP method "GE T" (line 22)
```

The full rule set is in
[`docs/operations/CONFIG_VALIDATION.md`](docs/operations/CONFIG_VALIDATION.md).

## Errors

| Status | Code | Meaning |
|---:|---|---|
| 400 | `bad_request` | The request target was not origin-form |
| 404 | `route_not_found` | No configured route matches the path |
| 405 | `method_not_allowed` | The path matched, the method did not |
| 413 | `payload_too_large` | The request body exceeds the configured limit |
| 500 | `internal_error` | Unexpected failure inside the gateway |
| 501 | `not_implemented` | The request asks for a protocol upgrade |
| 502 | `upstream_error` | The upstream failed before sending headers |
| 503 | `capacity_exceeded` | The gateway is at capacity; `Retry-After` says when to retry |
| 504 | `upstream_timeout` | The upstream connection or its response headers missed the deadline |

A `502` covers a refused connection, a failed TLS handshake with an `https`
upstream (log outcome `upstream_tls`), and a transport failure after connect;
the log `outcome` distinguishes `upstream_connect` from `upstream_error` (and
`upstream_connect_timeout` from `upstream_timeout` for a `504`) while
the client-visible code stays stable. Hostnames in upstream URLs are resolved by
the system resolver at connect time, not at startup.

Bodies are `{"error":{"code":"...","message":"...","request_id":"..."}}`; the
`request_id` equals the `X-Request-Id` response header. A malformed HTTP message
rejected by the HTTP library before it reaches the gateway is not guaranteed a
JSON body.

Every response carries `X-Request-Id`, the matching log event repeats it, and
the upstream request carries the same value.
An inbound ID is honoured only when the peer is listed in the listener's
`trusted_proxies` and the value is a short identifier; otherwise the gateway
generates one. The list is empty by default, so inbound IDs are always replaced.

`Host` is rewritten to the configured upstream authority unless the upstream
sets `preserve_host = true`. `X-Forwarded-For`, `X-Forwarded-Proto`, and
`X-Forwarded-Host` are generated for every request; inbound `Forwarded` and
`X-Forwarded-*` values are replaced unless the peer is a trusted proxy.

Paths are normalized once, before routing, and the same value is forwarded: dot
segments are resolved in both spellings (`..` and `%2E%2E`), repeated slashes
are preserved, and `%2F`, `%5C`, NUL, or invalid percent encoding is refused
with `400`. See
[`docs/operations/PATH_NORMALIZATION.md`](docs/operations/PATH_NORMALIZATION.md).

## Not in this version

Mutual TLS, certificate reload without a restart, authentication and authorization, rate
limiting, load balancing across upstream targets, general retries (only the
single stale-connection replay exists), circuit breakers, upstream health
checks, caching, request or response transformation, WebSockets, `CONNECT`,
HTTP/2, HTTP/3, gRPC, configuration hot reload, a write API on the admin
listener, Prometheus or OTLP export, request tracing export, and any database.

The admin listener is read-only: `/livez`, `/readyz`, and `/stats`. Counters are
exposed there, not in a metrics format a scraper can consume.

These are roadmap items, not omissions to be worked around.

## Project documents

| Document | Purpose |
|---|---|
| [`versions/connduit-v0.1.0-engineering-pack/`](versions/connduit-v0.1.0-engineering-pack/) | The frozen v0.1.0 specification and task board |
| [`DESIGN.md`](DESIGN.md) | Normative specification; points at the released pack |
| [`docs/operations/SUPPORT_MATRIX.md`](docs/operations/SUPPORT_MATRIX.md) | Supported platforms, npm packages, and feature matrix |
| [`AGENTS.md`](AGENTS.md) | Binding engineering contract for contributors and agents |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Component model and invariants |
| [`docs/implementation/`](docs/implementation/) | Module map, work breakdown, traceability, GitHub conventions |
| [`docs/engineering/`](docs/engineering/) | Coding standards, testing strategy, quality gates |
| [`SECURITY.md`](SECURITY.md) | Threat model and disclosure process |
| [`config/connduit.example.toml`](config/connduit.example.toml) | Example configuration, validated by a test |
| [`examples/storefront/`](examples/storefront/) | A runnable deployment: the gateway in front of four services, checked end to end in CI |
| [`examples/ai-gateway/`](examples/ai-gateway/) | An AI gateway: one TLS endpoint in front of four model providers, with an analytics page built from the access log and `/stats` |
| [`CHANGELOG.md`](CHANGELOG.md) | Change history |
| [`Cargo.toml`](Cargo.toml) | Dependencies, lints, and release profile |
| [`.github/workflows/ci.yml`](.github/workflows/ci.yml) | The quality gate that runs on every pull request |

## Building and testing

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo deny check
```

The full gate is documented in [`docs/engineering/QUALITY_GATES.md`](docs/engineering/QUALITY_GATES.md)
and runs in CI on Linux, Windows, and macOS, plus an MSRV job on Rust 1.85.

## License

MIT. See [`LICENSE`](LICENSE).
