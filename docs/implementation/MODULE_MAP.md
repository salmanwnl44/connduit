# Module Map — CONNDUIT v0.0.1

**Status:** Implementation baseline
**Scope:** v0.0.1 only
**Specification:** [`versions/connduit-v0.0.1-engineering-pack/`](../../versions/connduit-v0.0.1-engineering-pack/)
**Work tracking:** [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)

This document defines the physical and logical module structure for v0.0.1. It is derived from the frozen specification pack, not from later-version roadmap items.

---

## 1. Design rules

1. One Cargo package, one binary, one library.
2. Flat module layout for v0.0.1. No `src/config/` directory until `config.rs` becomes hard to review.
3. A physical submodule is created only when at least one is true:
   - the file exceeds roughly 400 lines of non-test code;
   - two responsibilities have independent change cadence;
   - the module needs its own test module and the tests dominate the file.
4. Logical submodules are tracked as work packages even when they share one file.
5. Dependency direction is inward: `main -> lib -> {config, routing, forwarding, error}`.
6. `routing` is pure. `config` performs no network I/O. `forwarding` performs no TOML parsing. `error` depends only on `std`, `http`, and the approved error crate.
7. No placeholder modules for later versions. A module appears when its behavior is implemented.

---

## 2. Physical layout

```text
connduit/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── rustfmt.toml
├── clippy.toml
├── deny.toml
├── config/
│   └── connduit.example.toml
├── src/
│   ├── main.rs
│   ├── lib.rs
│   ├── config.rs
│   ├── config/
│   │   └── validation.rs
│   ├── routing.rs
│   ├── forwarding.rs
│   └── error.rs
└── tests/
    ├── config_tests.rs
    ├── routing_tests.rs
    └── forwarding_integration.rs
```

The layout matches [`docs/ARCHITECTURE.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/ARCHITECTURE.md). Do not create `src/proxy/`, `src/telemetry.rs`, or `src/cli.rs` in v0.0.1.

---

## 3. Module responsibilities

| ID | Module | Primary files | Owns | Must not |
|---|---|---|---|---|
| M00 | Foundation | `Cargo.toml`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `deny.toml`, `.github/workflows/ci.yml` | Build, toolchain, lints, CI, repository hygiene | Contain gateway behavior |
| M01 | Configuration | `src/config.rs`, `src/config/validation.rs` | Typed model, strict TOML load, semantic validation, diagnostics | Perform network I/O; choose routes |
| M02 | Routing | `src/routing.rs` | Segment-boundary prefix match, longest-prefix selection, method allowlist, 404/405 decision | Perform network I/O; parse TOML |
| M03 | Server | `src/main.rs`, `src/lib.rs` | CLI, logging init, shared state, listener, startup and shutdown | Implement routing or forwarding logic |
| M04 | Forwarding | `src/forwarding.rs` | Shared client, origin-only target construction, header filtering, body streaming, upstream deadline | Parse TOML; choose routes |
| M05 | Errors and observability | `src/error.rs`, log call sites | Error taxonomy, JSON body, status mapping, structured logs, redaction | Choose routes; forward requests |
| M06 | Verification and release | `tests/`, `README.md`, `CHANGELOG.md` | Test matrix, quality gate, clean-checkout smoke test, release statement | Add runtime behavior |

---

## 4. Logical submodules and assigned work

Each row is a tracked GitHub issue. Physical files are shared where the architecture requires a flat layout.

| ID | Parent | Responsibility | Physical location | Issue |
|---|---|---|---|---|
| M00-01 | M00 | Crate skeleton and manifest | `Cargo.toml`, `src/lib.rs`, `src/main.rs` | `M00-01` |
| M00-02 | M00 | Toolchain, formatting, and lints | `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `Cargo.toml` | `M00-02` |
| M00-03 | M00 | CI quality gates and repository hygiene | `.github/workflows/ci.yml`, `.gitignore`, `.editorconfig`, `.gitattributes`, `deny.toml` | `M00-03` |
| M01-01 | M01 | CLI `--config <PATH>` and startup errors | `src/main.rs`, `src/lib.rs` | `M01-01` |
| M01-02 | M01 | Typed configuration model | `src/config.rs` | `M01-02` |
| M01-03 | M01 | Strict TOML loader | `src/config.rs` | `M01-03` |
| M01-04 | M01 | Semantic validation and diagnostics | `src/config.rs` | `M01-04` |
| M01-05 | M01 | Configuration fixtures and unit tests | `tests/config_tests.rs`, `src/config.rs` | `M01-05` |
| M02-01 | M02 | Segment-boundary prefix matcher | `src/routing.rs` | `M02-01` |
| M02-02 | M02 | Longest-prefix route table | `src/routing.rs` | `M02-02` |
| M02-03 | M02 | Method allowlist and 404/405 decision | `src/routing.rs` | `M02-03` |
| M02-04 | M02 | Table-driven routing tests | `tests/routing_tests.rs` | `M02-04` |
| M03-01 | M03 | Shared application state | `src/lib.rs`, `src/main.rs` | `M03-01` |
| M03-02 | M03 | Axum listener and bind errors | `src/main.rs`, `src/lib.rs` | `M03-02` |
| M03-03 | M03 | Handler wiring and startup lifecycle | `src/main.rs`, `src/lib.rs` | `M03-03` |
| M03-04 | M03 | Graceful shutdown and process tests | `src/main.rs`, `tests/forwarding_integration.rs` | `M03-04` |
| M04-01 | M04 | Shared Reqwest client | `src/forwarding.rs` | `M04-01` |
| M04-02 | M04 | Origin-only upstream URI construction | `src/forwarding.rs` | `M04-02` |
| M04-03 | M04 | Request/response header filtering and `Via` | `src/forwarding.rs` | `M04-03` |
| M04-04 | M04 | Streamed request body | `src/forwarding.rs` | `M04-04` |
| M04-05 | M04 | Upstream execution and 10s header deadline | `src/forwarding.rs` | `M04-05` |
| M04-06 | M04 | Streamed response body | `src/forwarding.rs` | `M04-06` |
| M04-07 | M04 | Two-backend integration tests | `tests/forwarding_integration.rs` | `M04-07` |
| M05-01 | M05 | Error taxonomy and JSON body | `src/error.rs` | `M05-01` |
| M05-02 | M05 | Status and code mapping | `src/error.rs`, `src/forwarding.rs` | `M05-02` |
| M05-03 | M05 | Structured logs and redaction tests | `src/main.rs`, `src/forwarding.rs`, `tests/forwarding_integration.rs` | `M05-03` |
| M06-01 | M06 | Chunked, large-body, and early-chunk tests | `tests/forwarding_integration.rs` | `M06-01` |
| M06-02 | M06 | Stream-failure and cancellation tests | `tests/forwarding_integration.rs` | `M06-02` |
| M06-03 | M06 | Full quality gate and clean-checkout smoke test | CI, `tests/` | `M06-03` |
| M06-04 | M06 | Dependency/license review and release docs | `deny.toml`, `README.md`, `CHANGELOG.md` | `M06-04` |

---

## 5. Dependency graph

```mermaid
flowchart TD
    M00["M00 Foundation"]
    M01["M01 Configuration"]
    M02["M02 Routing"]
    M03["M03 Server"]
    M04["M04 Forwarding"]
    M05["M05 Errors & Observability"]
    M06["M06 Verification & Release"]

    M00 --> M01
    M00 --> M02
    M01 --> M03
    M02 --> M03
    M01 --> M04
    M02 --> M04
    M03 --> M04
    M04 --> M05
    M01 --> M05
    M02 --> M05
    M04 --> M06
    M05 --> M06
```

Critical path: `M00-01 -> M01-02 -> M01-04 -> M02-02 -> M03-01 -> M03-03 -> M04-05 -> M04-06 -> M06-01`.

---

## 6. Interfaces

Keep interfaces small and synchronous where possible. Exact signatures may vary with the pinned Axum/Reqwest body types.

```rust
pub fn load_config(path: &Path) -> Result<AppConfig, ConfigError>;
pub fn validate_config(config: AppConfig) -> Result<ValidatedConfig, Vec<ValidationError>>;
pub fn match_route(routes: &RouteTable, path: &str, method: &Method) -> RouteMatch;
pub fn build_upstream_uri(upstream: &Url, path_and_query: &str) -> Result<Uri, ProxyError>;
pub fn filter_request_headers(headers: &HeaderMap) -> HeaderMap;
pub fn filter_response_headers(headers: &HeaderMap) -> HeaderMap;
pub async fn proxy(state: Arc<AppState>, request: Request<Body>) -> Response;
```

Rules:

- `RouteMatch` is an enum: `Matched { route, upstream }`, `NotFound`, `MethodNotAllowed { allow }`.
- `ValidatedConfig` contains pre-parsed `Url` and `Method` values; no per-request parsing.
- `proxy` returns a response and never panics on request input.

---

## 7. Data model

```rust
struct AppConfig {
    version: u32,
    server: ServerConfig,
    upstreams: Vec<UpstreamConfig>,
    routes: Vec<RouteConfig>,
}

struct ServerConfig {
    address: SocketAddr,
}

struct UpstreamConfig {
    id: String,
    url: Url,
}

struct RouteConfig {
    id: String,
    path: String,
    methods: Vec<Method>,
    upstream: String,
}
```

After validation:

- routes are sorted by descending prefix length;
- upstream IDs map to parsed `Url` values;
- methods are parsed once;
- the result is immutable for the process lifetime.

---

## 8. Split triggers

Split a file into a submodule only when one of these is true:

1. The file exceeds ~400 lines of non-test code.
2. A distinct responsibility has its own change cadence.
3. Tests for one responsibility dominate the file.
4. Reviewers cannot hold the module in working memory.

When a split happens, preserve the dependency direction and update this document. Do not split for symmetry, future features, or file-count aesthetics.

---

## 9. Invariants

| ID | Invariant | Owner |
|---|---|---|
| I1 | Configuration is validated before the listener binds. | M01, M03 |
| I2 | Route matching is deterministic and performs no I/O. | M02 |
| I3 | No client-supplied absolute URL selects an upstream. | M04 |
| I4 | Request and response bodies are streamed, not collected. | M04 |
| I5 | The 10s deadline covers request dispatch through response headers only. | M04 |
| I6 | Hop-by-hop and `Connection`-nominated headers are removed. | M04 |
| I7 | No secrets, cookies, authorization values, or full query strings are logged. | M05 |
| I8 | Gateway errors use stable codes and never expose internals. | M05 |
| I9 | One Reqwest client is shared for the process lifetime. | M04 |
| I10 | No retries, redirects, TLS, auth, metrics, or admin API in v0.0.1. | All |

---

## 10. References

- [`DESIGN.md`](../../versions/connduit-v0.0.1-engineering-pack/DESIGN.md)
- [`docs/ARCHITECTURE.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/ARCHITECTURE.md)
- [`docs/CONFIGURATION.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md)
- [`docs/HTTP_BEHAVIOR.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md)
- [`docs/PRODUCT_SCOPE.md`](../../versions/connduit-v0.0.1-engineering-pack/docs/PRODUCT_SCOPE.md)
- [`TASKS.md`](../../versions/connduit-v0.0.1-engineering-pack/TASKS.md)
