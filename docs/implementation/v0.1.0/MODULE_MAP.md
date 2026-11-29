# Module Map — CONNDUIT v0.1.0

**Status:** Implementation baseline (proposed)
**Scope:** v0.1.0 only
**Specification:** [`versions/connduit-v0.1.0-engineering-pack/`](../../../versions/connduit-v0.1.0-engineering-pack/)
**Work tracking:** [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)

Derived from the pack's `DESIGN.md` §2.2 (source layout) and §2.3 (component responsibilities). Where this document and `DESIGN.md` differ, `DESIGN.md` wins and this document is corrected.

---

## 1. Design rules

1. **One binary, one library.** `main` is a composition root; behaviour lives in `lib`.
2. **Create a module when its first behaviour is implemented.** No empty scaffolding, per `IMPLEMENTATION_PLAN.md`.
3. **Migrate incrementally.** The flat v0.0.1 files become the design's directory modules when a milestone first needs to change them. No big-bang restructure.
4. **Dependency direction:** `main -> lib -> {cli, config, listener, request, routing, proxy, upstream, runtime, limits, errors, admin, telemetry}`. No cycles.
5. **No layer reaches around another.** `routing` does not parse TOML; `config` does no network I/O; `telemetry` depends on nothing but `std` and `tracing`; `upstream` knows no route semantics.
6. **One owner per state.** Configuration is immutable after activation; permits are owned by `limits`; the client pool is owned by `upstream`.
7. **No placeholder config fields.** A field exists only when the behaviour behind it exists, and unknown fields are rejected.

---

## 2. Target layout

```text
connduit/
├── Cargo.toml
├── Cargo.lock
├── src/
│   ├── main.rs            composition root
│   ├── lib.rs             module surface, run/validate entry points
│   ├── cli/               argument parsing, subcommands
│   ├── config/            TOML model, validation, snapshot
│   ├── listener/          accept loop, connection limits, shutdown
│   ├── request/           framing validation, request context
│   ├── routing/           path normalization, matching, rewrite
│   ├── proxy/             header policy, body streaming, response relay
│   ├── upstream/          target resolution, client, connection reuse
│   ├── runtime/           active snapshot, registries, drain state
│   ├── limits/            permits, queues, body caps
│   ├── errors/            taxonomy, codes, JSON body
│   ├── admin/             localhost liveness/readiness/stats
│   └── telemetry/         JSON logs, counters, bounded queue
├── testkit/
│   └── mock_upstream/     deterministic local backends
├── tests/
│   ├── integration/       end-to-end through real sockets
│   └── security/          framing, smuggling, redaction
├── fuzz/                  cargo-fuzz targets
├── benches/               benchmark harness
└── docs/
```

### Current state and migration

| v0.0.1 today | v0.1.0 target | Migrated by |
|---|---|---|
| `src/config.rs` + `src/config/validation.rs` | `src/config/` | M03-01 |
| `src/routing.rs` | `src/routing/` | M03-03 |
| `src/forwarding.rs` | `src/proxy/` + `src/upstream/` | M04-03 |
| `src/error.rs` | `src/errors/` | M04-06 |
| `src/lib.rs` (handler + state) | `src/proxy/`, `src/runtime/` | M04-01 |
| `tests/*.rs` (flat) | `tests/integration/*.rs` | M02-01 |

The rename happens inside the issue that first needs the module, not as a separate sweep. Until then the flat files stay; duplicating them would violate rule 2.

---

## 3. Module responsibilities

| Module | Owns | Must not |
|---|---|---|
| `cli` | `--config`, `validate`, `--version`; exit codes | Read files, resolve config |
| `config` | TOML model, strict parse, validation diagnostics, immutable snapshot | Network, routing decisions |
| `listener` | `TcpListener`, accept loop, connection accounting, shutdown signal | Parse HTTP, know routes |
| `request` | Framing checks (CL/TE, duplicates, obs-fold, NUL, methods), request context, request ID | Choose an upstream |
| `routing` | Path normalization, exact/prefix match, method decision, `strip_prefix` | Forward, choose timeouts |
| `proxy` | Header policy, `Host` rewrite, forwarding metadata, body streaming, mid-stream abort | Parse TOML, own the client |
| `upstream` | Target URL, DNS at connect, client builder, connection reuse, stale-connection classification | Know route IDs |
| `runtime` | Active snapshot, registries, readiness/draining state | Business rules |
| `limits` | Global/per-upstream permits, queue wait, body caps | Decide responses |
| `errors` | Taxonomy, stable codes, JSON body, status mapping | Invent messages from internals |
| `admin` | `/livez`, `/readyz`, read-only stats on a separate listener | Mutate state |
| `telemetry` | JSON log events, counters, bounded queue, redaction rules | Block the request path |
| `testkit` | Deterministic mock upstreams, fault injection | Be linked into the binary |

---

## 4. Key interfaces

Signatures are indicative; the pinned crate APIs may adjust them.

```rust
// config
pub fn load(path: &Path) -> Result<Config, ConfigError>;
pub fn validate(raw: RawConfig) -> Result<Snapshot, Vec<ValidationError>>;

// routing
pub fn normalize(path: &str) -> Result<NormalizedPath, NormalizeError>;
pub fn resolve(snapshot: &Snapshot, path: &NormalizedPath, method: &Method) -> RouteMatch;

// proxy
pub async fn forward(state: &AppState, request: Request<Body>) -> Response;

// upstream
pub async fn execute(&self, plans: RequestPlan) -> Result<UpstreamResponse, UpstreamError>;

// limits
pub async fn acquire(&self, upstream: Option<&UpstreamId>) -> Result<Permit, LimitError>;
```

Rules:

- `RouteMatch` distinguishes `Matched`, `NotFound`, `MethodNotAllowed { allow }`, and `Rejected { reason }` for framing-level refusals.
- `NormalizedPath` is a newtype: matching and forwarding consume the *same* value exactly once, so normalization cannot be skipped.
- `Snapshot` is built once per activation and never mutated; an `Arc` cheaply shares it.
- Every permit is released on success, error, timeout, and cancellation — proven by test, not by inspection.

---

## 5. Data model (config v2)

Whether this ships as `version = 2` or keeps `version = 1` with dual-schema support is **decision D1** (see §9).

```toml
version = 2

[[listeners]]
name = "public"
address = "0.0.0.0:8080"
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
path_type = "prefix"      # or "exact"
path = "/api/users"

[routes.rewrite]
strip_prefix = false
```

Validation additions over v0.0.1: listener/admin address conflicts, timeout and limit ranges, connection limit versus file-descriptor budget, trusted-proxy CIDRs, unsupported multi-target upstreams.

---

## 6. Runtime model

```text
listener accepts
  └─ connection permit (limits)
       └─ request parsed (request)
            ├─ global in-flight permit (limits)
            └─ route resolved (routing)
                 └─ per-upstream permit + queue wait (limits)
                      └─ upstream execute (upstream)
                           └─ stream request body -> stream response body (proxy)
```

- One `Snapshot` per activation; no hot reload in v0.1.
- Readiness turns false when draining starts; liveness stays true while the process can serve.
- Draining stops accepting, lets in-flight requests finish within a bound, then exits.

---

## 7. Invariants

| ID | Invariant | Owner |
|---|---|---|
| I1 | Configuration is fully validated before the listener binds. | config |
| I2 | Normalization happens exactly once and the normalized path is what is matched *and* forwarded. | routing |
| I3 | No client-supplied value selects an upstream host. | proxy/upstream |
| I4 | Request and response bodies stream; no full-body collection in the request path. | proxy |
| I5 | Every deadline is enforced where the I/O happens, not around it. | limits/proxy |
| I6 | Every permit is released on success, failure, timeout, and cancellation. | limits |
| I7 | At most one retry, only for the documented stale-connection case. | upstream |
| I8 | After response headers are sent, failure truncates; it never becomes a JSON error. | proxy |
| I9 | Logs never contain credentials, cookies, authorization, or sensitive query values. | telemetry |
| I10 | Admin endpoints are reachable only on the configured admin address. | admin |

---

## 8. Split and merge triggers

Split a module when any is true:

1. It exceeds ~400 lines of non-test code.
2. Two responsibilities change for different reasons.
3. A test module dominates the file.
4. A reviewer cannot hold it in working memory.

Do not split for symmetry. `proxy` and `upstream` are separate because queueing/pooling changes independently of header and body handling.

---

## 9. Decisions (resolved 2026-11-30)

| ID | Decision | Recorded in |
|---|---|---|
| D1 | Config schema is **version 2**; version 1 is rejected with a migration pointer; no auto-migration | ADR-0005 |
| D2 | Windows is **not** a v0.1.0 release target: CI still builds it as a portability signal, no artefact is published | ADR-0006 |
| D3 | TLS spike S6 removed; TLS cross-compilation becomes a gate only when TLS enters scope | ADR-0007 |
| D4 | Counters only for v0.1.0; no Prometheus or OTel export | ADR-0007 |
| D5 | Root `DESIGN.md` points at both packs, shipped vs in progress | ADR-0007 |
| D6 | `testkit` starts as a `tests/support` module, promoted to a crate only if fuzz and benches both need it | ADR-0007 |

The migration path for operators is documented in
[`docs/operations/migration-v0.0.1-to-v0.1.0.md`](../../operations/migration-v0.0.1-to-v0.1.0.md).

---

## 10. References

- `versions/connduit-v0.1.0-engineering-pack/DESIGN.md` §2, §4–§9
- `versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md`
- `versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md`
- `versions/connduit-v0.1.0-engineering-pack/IMPLEMENTATION_PLAN.md`
- `AGENTS.md`, `docs/engineering/CODING_STANDARDS.md`
