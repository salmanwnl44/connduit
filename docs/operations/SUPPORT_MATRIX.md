# Support matrix — v0.1.0

**Status:** released as v0.1.0 on 2026-12-02
**Evidence:** CI jobs named in the table; release artefacts are produced by
`docs/operations/RELEASING.md`

## Platforms

| Platform | Rust target | Release artefact | CI |
|---|---|---|---|
| Linux x64 (glibc) | `x86_64-unknown-linux-gnu` | `.tar.gz` | Test (ubuntu-latest), Build |
| Linux ARM64 (glibc) | `aarch64-unknown-linux-gnu` | `.tar.gz` | Build |
| Linux x64 (musl) | `x86_64-unknown-linux-musl` | `.tar.gz` | Build |
| macOS ARM64 | `aarch64-apple-darwin` | `.tar.gz` | Test (macos-latest), Build |
| Windows x64 | `x86_64-pc-windows-msvc` | **none** | Test (windows-latest) only |

Windows is not a v0.1.0 release target (ADR-0006/D2). CI still builds and tests
it as a portability signal; no Windows artefact is published.

macOS x64 is not built: Tier 1 is Apple Silicon.

## crates.io

| Crate | Install | Source |
|---|---|---|
| [`connduit`](https://crates.io/crates/connduit) | `cargo install connduit` | builds from source, needs a linker |

## npm

| Platform | Package |
|---|---|
| Launcher (any supported host) | [`@connduit/connduit`](https://www.npmjs.com/package/@connduit/connduit) |
| Linux x64 (glibc) | [`@connduit/linux-x64-gnu`](https://www.npmjs.com/package/@connduit/linux-x64-gnu) |
| Linux x64 (musl) | [`@connduit/linux-x64-musl`](https://www.npmjs.com/package/@connduit/linux-x64-musl) |
| Linux ARM64 (glibc) | [`@connduit/linux-arm64-gnu`](https://www.npmjs.com/package/@connduit/linux-arm64-gnu) |
| macOS ARM64 | [`@connduit/darwin-arm64`](https://www.npmjs.com/package/@connduit/darwin-arm64) |

The launcher selects by `process.platform`, `process.arch`, and glibc/musl
detection. Unsupported platforms get a non-zero exit and the supported list.

## Features

| Area | v0.1.0 |
|---|---|
| HTTP/1.1 plaintext listener | yes |
| One public listener | yes |
| Path normalization and dot-segment resolution | yes |
| Exact and prefix routes, exact first | yes |
| `strip_prefix` rewriting | yes |
| Header filtering, `Host` policy, `X-Forwarded-*` | yes |
| Request IDs and trusted-proxy trust | yes |
| Split client-header, connect, TTFB, read-idle, write-idle deadlines | yes |
| Global and per-upstream in-flight capacity | yes |
| Request-body cap | yes |
| One stale-connection retry | yes |
| Admin listener: `/livez`, `/readyz`, `/stats` | yes |
| Bounded counters | yes |
| JSON logs with request correlation | yes |
| `Dockerfile` for a distroless, non-root image (build it yourself; no image is published) | yes |
| npm launcher and platform packages | yes |

## Not supported in v0.1.0

TLS termination, upstream TLS, authentication, authorisation, rate limiting,
load balancing across targets, caching, WebSocket/Upgrade, CONNECT, HTTP/2,
HTTP/3, gRPC, hot reload, metrics export (Prometheus/OTLP), traces, and
multi-listener configurations.

An upgrade request is answered `501 not_implemented`.

## Verification commands

```bash
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo +1.85.0 check --all-targets --locked
```
