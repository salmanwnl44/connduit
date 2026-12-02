# Architecture

**Status:** Descriptive baseline. Normative protocol and behavior live in [`DESIGN.md`](DESIGN.md).
**Owner:** Maintainer
**Last updated:** 2026-11-26

> **Specification:** [`DESIGN.md`](DESIGN.md) is the normative specification and
> points at the released v0.1.0 pack. This document is descriptive: it explains
> the component model behind that specification and must not be used to invent
> behavior. The bootstrap-era gap recorded in
> `docs/engineering/BOOTSTRAP_AUDIT.md` is closed.

---

## 1. Context

Connduit is a reverse proxy and API gateway. It accepts client HTTP requests, selects an upstream from a configured route table, forwards the request with RFC-compliant semantics, and streams the response back. It is deliberately small: routing, forwarding, and resource governance, with no plugin marketplace, no control plane, and no business logic.

```mermaid
flowchart LR
    C[Client] -->|HTTP/1.1 or HTTP/2| G[Connduit]
    G -->|validated request| R[Routing]
    R -->|selected upstream| F[Forwarding]
    F -->|pooled connection| U1[Upstream A]
    F -->|pooled connection| U2[Upstream B]
    G -->|logs, metrics, traces| O[Observability]
```

### Goals

- Deterministic, auditable route selection.
- Transparent, RFC-compliant forwarding.
- Predictable resource usage under overload.
- A small, reviewable codebase with explicit failure modes.

### Non-goals

- Service discovery, orchestration, or a control plane.
- Authentication and authorization policy (delegated to upstreams unless a future ADR says otherwise).
- Request/response transformation beyond protocol correctness.
- Caching, rate limiting, or billing (candidates for future ADRs, not baseline assumptions).

---

## 2. Quality attributes

| Attribute | Requirement | How it is protected |
|---|---|---|
| Correctness | No silent fallthrough; no ambiguous framing | Table-driven tests, property tests, fuzzing |
| Determinism | Same input and config produce the same route | Pure matching functions; no iteration-order dependence |
| Performance | Bounded overhead and allocations per request | Benchmarks, allocation budgets, hot-path review |
| Security | No smuggling, traversal, or header injection | Threat model, strict parsing, regression tests |
| Operability | Every failure is observable and bounded | Structured logs, metrics, timeouts, limits |
| Evolvability | Boundaries change only through ADRs | ADR process, dependency rules |

Performance and availability targets are **proposed** until ratified in `DESIGN.md`. Until then, record benchmark baselines and reject unexplained regressions greater than 5%.

---

## 3. Component model

| Component | Responsibility | Must not |
|---|---|---|
| `config` | Parse, validate, and freeze configuration | Perform I/O during request handling; log secrets |
| `routing` | Normalize the path, match routes, select a method | Forward requests; mutate global state |
| `forwarding` | Select a pooled connection, send the request, stream the response, enforce timeouts | Make routing decisions; retry non-idempotent requests |
| `error` | Typed error taxonomy and HTTP mapping | Leak internal details to clients |
| `lib` | Stable composition of the above; public API | Contain binary concerns such as signal handling |
| `main` | Parse process arguments, initialize telemetry, build the runtime, wire components, handle shutdown | Contain routing or forwarding logic |

### Dependency direction

```text
main
 └── lib
      ├── config
      ├── routing
      ├── forwarding
      └── error

forwarding ──> routing (route target type)
routing    ──> config  (compiled route table)
config     ──> error
error      ──> std only
```

Rules:

- Dependencies point inward and downward. No cycles.
- `error` depends on nothing but `std` and a small error-derive crate if approved.
- `config` must not depend on `routing` or `forwarding`.
- `routing` must be pure: given a normalized path, method, and route table, it returns a decision. It performs no I/O.
- `forwarding` owns all upstream I/O and connection state.

---

## 4. Request lifecycle

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server
    participant N as Normalizer
    participant R as Router
    participant P as Pool
    participant U as Upstream

    C->>S: request line + headers
    S->>S: validate framing, limits, timeouts
    S->>N: path + query
    N->>N: ordered normalization (exactly once)
    N->>R: normalized path
    R->>R: exact match, then longest segment prefix
    R-->>S: route + method decision
    alt no route
        S-->>C: 404
    else method not allowed
        S-->>C: 405 + Allow
    else matched
        S->>P: acquire connection
        P->>U: forwarded request
        U-->>P: response
        P-->>S: streamed response
        S-->>C: streamed response
    end
```

The lifecycle is intentionally linear. Cross-cutting concerns (limits, timeouts, telemetry, cancellation) wrap the request rather than being scattered through routing and forwarding.

---

## 5. Invariants

These are architectural invariants. Each must have an executable fitness function before the corresponding feature is considered complete.

| ID | Invariant | Enforcement |
|---|---|---|
| I1 | Route selection is deterministic: exact match first, then longest segment prefix. | Table tests; property test for determinism |
| I2 | A known path with an unsupported method returns `405` with a correct `Allow` header. No silent fallthrough. | Contract tests |
| I3 | Path normalization runs exactly once, in the specified order, before matching. | Golden-file tests; idempotence property |
| I4 | The query string is forwarded byte-for-byte, with no re-encoding. | Integration test with reserved characters |
| I5 | Unreserved characters are preserved; encoded separators never change route selection. | Normalization table tests |
| I6 | Hop-by-hop headers are consumed, not forwarded. `Connection` tokens are honored. | Header matrix tests |
| I7 | Request and response bodies are streamed with bounded buffers. | Memory-bound test; code review |
| I8 | Retries occur only for idempotent requests, only on a stale reused connection, and at most once. | Fault-injection tests |
| I9 | Every wait has a deadline: header, idle, connect, and TTFB. | Timeout tests with paused time |
| I10 | File descriptors and in-flight requests are budgeted; exhaustion fails fast with `503`. | Load and saturation tests |
| I11 | Untrusted input never causes a panic, unbounded allocation, or blocking call on the async runtime. | Fuzzing; lint; review |
| I12 | Error responses never expose internal paths, upstream addresses, or stack traces. | Error-mapping tests |

Normative details (status codes, header ordering, retry conditions) are defined in `DESIGN.md`, not here.

---

## 6. Concurrency and resource model

- **Runtime:** a multi-threaded async runtime. The exact runtime and version are recorded in an ADR before implementation.
- **No blocking:** file, DNS, and CPU-heavy work must use a blocking pool or a bounded worker. Blocking the reactor is a defect.
- **Backpressure:** every channel, queue, and pool is bounded. When a bound is reached, fail fast with a defined status rather than growing memory.
- **Cancellation:** request futures must be cancellation-safe. Dropping a future must not leak a connection or corrupt pool state.
- **Shutdown:** on `SIGTERM`/`SIGINT`, stop accepting, drain in-flight requests up to a deadline, then exit non-zero if the deadline is exceeded.
- **Per-request budget:** header size, body size, header count, connection lifetime, and total request time are all bounded.

Concrete numbers belong in `DESIGN.md` and the configuration reference. Do not hard-code policy in multiple modules.

---

## 7. Error model

- The library exposes typed errors (`thiserror` or equivalent) that preserve context and sources.
- `main` may use a type-erased error (`anyhow`) at the process boundary only.
- Errors are mapped to HTTP responses in one place. Handlers do not construct ad-hoc responses.
- Log once, at the boundary, with a stable error code. Do not log the same failure at every layer.
- Client-facing errors use a stable, minimal body. Internal detail goes to logs with a correlation ID.
- `panic = "abort"` is a release-profile decision, not a substitute for error handling.

Proposed error classes: configuration, routing (not found / method not allowed), upstream (connect, timeout, protocol), resource (limit exceeded), internal. The final taxonomy is part of `DESIGN.md`.

---

## 8. Configuration model

- Configuration is loaded and validated once at startup. Invalid configuration fails closed with a non-zero exit code.
- The validated configuration is immutable and shared behind an `Arc`. No module mutates it.
- Secrets are referenced indirectly (environment or file path), never embedded in logs or debug output.
- Unknown keys are rejected unless a compatibility ADR explicitly allows them.
- If hot reload is added, it must be atomic: build and validate a new snapshot, then swap it. A failed reload leaves the previous snapshot active.
- The configuration schema is versioned. Breaking changes require a migration note and a changelog entry.

---

## 9. Observability hooks

The architecture reserves explicit seams for:

- **Logs:** structured, one event per request outcome, with redaction at the boundary.
- **Metrics:** request count, duration, status class, route ID, upstream ID, retries, pool saturation, in-flight requests, FD usage.
- **Traces:** W3C `traceparent` propagation; spans for receive, route, connect, TTFB, and stream.
- **Health:** liveness (process alive) and readiness (configuration valid, listeners bound). They must not depend on upstream availability.

Details: `docs/engineering/OBSERVABILITY.md`.

---

## 10. Security boundaries

| Boundary | Trust | Control |
|---|---|---|
| Client → gateway | Untrusted | Strict parsing, limits, timeouts, normalization |
| Gateway → upstream | Conditionally trusted | TLS policy, header filtering, no implicit retries |
| Config → gateway | Trusted but fallible | Schema validation, fail closed, no secrets in logs |
| Build → artifact | Untrusted supply chain | Lockfile, `cargo deny`, `cargo audit`, SBOM, signing |
| AI tooling → repository | Untrusted output | `AGENTS.md`, review, least privilege, no secrets |

Full analysis: `docs/security/THREAT_MODEL.md`.

---

## 11. Extension points

The baseline is deliberately closed. Future extensions must enter through an ADR:

- new protocol versions;
- TLS termination or client certificate policy;
- authentication/authorization hooks;
- rate limiting and quotas;
- dynamic configuration;
- alternate upstream discovery;
- plugin or middleware interfaces.

Until an ADR is accepted, do not add extension points "for later". Speculative abstraction is a maintenance cost with no current user.

---

## 12. Decision records

Architecture decisions are recorded in `docs/architecture/adr/`. Start with:

- `0001-record-architecture-decisions.md`
- `0002-ai-assisted-development-governance.md`
- `0003-specification-before-implementation.md`
- `0004-rust-toolchain-baseline.md`

A change that contradicts an accepted ADR requires a new ADR that supersedes it. ADRs are immutable once accepted.

---

## 13. Fitness functions

These checks make the architecture executable:

| Function | Type | Gate |
|---|---|---|
| Normalization golden table | Unit | PR |
| Route determinism property | Property | PR |
| Method selection and `Allow` header | Contract | PR |
| Query byte preservation | Integration | PR |
| Hop-by-hop header matrix | Contract | PR |
| No panic on arbitrary request bytes | Fuzz | Nightly / pre-release |
| Timeout behavior with paused time | Integration | PR |
| Saturation behavior under a bounded pool | Load | Pre-release |
| Dependency direction | Review + module graph | PR |
| Benchmark regression ≤ 5% | Benchmark | Pre-release |

---

## 14. Open questions

These must be resolved in `DESIGN.md` or an ADR before the related code is written:

1. What is the exact normalization algorithm and its ordered steps?
2. Which HTTP versions are supported at the listener and upstream?
3. Is TLS terminated, passed through, or both?
4. What are the default and maximum limits for headers, body, connections, and timeouts?
5. What is the configuration format and schema version?
6. What is the public library API, if any, versus a binary-only product?
7. Which observability exporters are supported?
8. What is the retry policy's exact definition of "stale reused connection"?
9. What is the error response body contract?
10. What are the supported platforms and MSRV?

Do not answer these by inference in code.
