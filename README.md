# Connduit

A small, configurable HTTP reverse proxy, written in Rust.

> **Status: developer preview, v0.0.1.** Experimental, not production-ready, and
> not security-audited. The v0.0.1 scope is deliberately narrow; see
> [Not in this version](#not-in-this-version).

## What it does

- One HTTP/1.1 listener on the address you configure.
- TOML configuration, validated at startup with field-level diagnostics.
- Longest-prefix routing on the raw encoded path, matched at a segment boundary.
- An explicit method allowlist per route, with `405` and an `Allow` header.
- Forwards to one origin-only upstream per route, streaming both directions.
- A fixed 10-second deadline from request dispatch to upstream response headers.
- Stable JSON errors and one structured log event per request.
- Graceful shutdown on Ctrl+C.

## Quick start

```bash
cargo install connduit

cp config/connduit.example.toml connduit.toml
# edit the listener address and the upstream URLs

connduit --config connduit.toml
```

`cargo install` compiles from source, so it needs a linker: `build-essential` on
Linux, the MSVC build tools on Windows, the Xcode command line tools on macOS.
Prebuilt Linux and macOS binaries, and the npm launcher, are on the
[releases page](https://github.com/salmanwnl44/connduit/releases).

To build from a checkout instead:

```bash
cargo build --release
./target/release/connduit --config connduit.toml
```

The example expects upstreams on `127.0.0.1:3001` and `127.0.0.1:3002`, and
listens on `127.0.0.1:8080`:

```bash
curl -i http://127.0.0.1:8080/api/users
```

There is no default configuration path, no environment interpolation, and no
hot reload. The process reads exactly the file passed to `--config`.

Operators: see the [operations runbook](docs/operations/RUNBOOK.md) for startup, readiness, drain, and counters.

## Configuration

The full contract is
[`CONFIGURATION.md`](versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md).
In short:

- `version` must be `2`. A `version = 1` file is the v0.0.1 schema and is
  rejected with a pointer to
  [`docs/operations/migration-v0.0.1-to-v0.1.0.md`](docs/operations/migration-v0.0.1-to-v0.1.0.md).
- `[[listeners]]` requires `name` and `address`; there is no implicit default.
- Upstream URLs are origin-only `http://`: no path, query, credentials, or fragment.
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
| 504 | `upstream_timeout` | The upstream missed the response-header deadline |

A `502` covers both a refused connection and a transport failure after connect;
the log `outcome` distinguishes `upstream_connect` from `upstream_error` while
the client-visible code stays stable. Hostnames in upstream URLs are resolved by
the system resolver at connect time, not at startup.

Bodies are `{"error":{"code":"...","message":"..."}}`. A malformed HTTP message
rejected by the HTTP library before it reaches the gateway is not guaranteed a
JSON body.

Every response carries `X-Request-Id`, and the matching log event repeats it.
An inbound ID is honoured only when the peer is listed in the listener's
`trusted_proxies` and the value is a short identifier; otherwise the gateway
generates one. The list is empty by default, so inbound IDs are always replaced.

`Host` is rewritten to the configured upstream authority unless the upstream
sets `preserve_host = true`. `X-Forwarded-For`, `X-Forwarded-Proto`, and
`X-Forwarded-Host` are generated for every request; inbound `Forwarded` and
`X-Forwarded-*` values are replaced unless the peer is a trusted proxy.

Paths are normalized once, before routing, and the same value is forwarded: dot
segments are resolved, repeated slashes are preserved, and `%2F`, `%5C`, NUL, or
invalid percent encoding is refused with `400`. See
[`docs/operations/PATH_NORMALIZATION.md`](docs/operations/PATH_NORMALIZATION.md).

## Not in this version

TLS termination, upstream TLS, authentication, rate limiting, load balancing,
retries, circuit breakers, health checks, caching, request or response
transformation, WebSockets, CONNECT, HTTP/2, HTTP/3, gRPC, hot reload, an admin
API, metrics, tracing export, and any database.

These are roadmap items, not omissions to be worked around.

## Project documents

| Document | Purpose |
|---|---|
| [`versions/connduit-v0.0.1-engineering-pack/`](versions/connduit-v0.0.1-engineering-pack/) | The frozen v0.0.1 specification and task board |
| [`AGENTS.md`](AGENTS.md) | Binding engineering contract for contributors and agents |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Component model and invariants |
| [`docs/implementation/`](docs/implementation/) | Module map, work breakdown, traceability, GitHub conventions |
| [`docs/engineering/`](docs/engineering/) | Coding standards, testing strategy, quality gates |
| [`SECURITY.md`](SECURITY.md) | Threat model and disclosure process |
| [`config/connduit.example.toml`](config/connduit.example.toml) | Example configuration, validated by a test |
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
