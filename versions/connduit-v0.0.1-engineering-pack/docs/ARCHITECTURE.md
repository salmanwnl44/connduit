# Architecture — CONNDUIT v0.0.1

## 1. Architectural style

A modular monolith: one Rust package, one executable, one process. Keep module boundaries clear without creating microservices or speculative abstractions.

## 2. Source layout

```text
connduit/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── AGENTS.md                 # existing repository-level instructions
├── DESIGN.md
├── TASKS.md
├── config/
│   └── connduit.example.toml
├── src/
│   ├── main.rs
│   ├── lib.rs
│   ├── config.rs
│   ├── routing.rs
│   ├── forwarding.rs
│   └── error.rs
└── tests/
    ├── config_tests.rs
    ├── routing_tests.rs
    └── forwarding_integration.rs
```

This flat structure is intentional for a small first release. Split a file into a submodule only when it becomes difficult to understand or has a distinct responsibility. Do not create empty future modules.

## 3. Component responsibilities

| File | Responsibility | Must not do |
|---|---|---|
| `main.rs` | Parse CLI, initialize logs, load config, start listener, return exit status | Implement route matching or proxy forwarding |
| `config.rs` | Read, deserialize, and validate TOML | Perform network requests |
| `routing.rs` | Deterministic path/method matching | Perform network I/O |
| `forwarding.rs` | Build upstream request, filter headers, stream request/response | Parse TOML |
| `error.rs` | Gateway error types and client response mapping | Log secrets or choose routes |
| `lib.rs` | Export modules and reusable application startup entry point | Become a second implementation layer |

`tracing_subscriber` initialization may live in `main.rs`; a separate telemetry module is not justified yet.

## 4. Core data model

Conceptual model:

```rust
struct AppConfig {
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

After validation, create a runtime configuration with:
- routes sorted by descending prefix length;
- upstream IDs mapped to parsed URLs;
- methods parsed into HTTP method values.

Do not parse URLs or methods on every request.

## 5. Dependency direction

```mermaid
flowchart TD
    Main["main.rs"] --> Config["config.rs"]
    Main --> Server["server startup"]
    Server --> Routing["routing.rs"]
    Server --> Proxy["forwarding.rs"]
    Proxy --> Errors["error.rs"]
    Routing --> Config
    Proxy --> Config
```

Rules:
- Configuration does not depend on forwarding.
- Routing is pure and does not perform network I/O.
- Forwarding does not parse configuration files.
- `main.rs` remains thin.
- Avoid circular dependencies.

## 6. Shared application state

The server state contains:
- validated immutable configuration;
- precomputed route table;
- one shared Reqwest client.

Wrap it in `Arc` where required by Axum. Do not create a client per request.

## 7. Request lifecycle

```mermaid
sequenceDiagram
    participant C as Client
    participant A as Axum Listener
    participant H as Proxy Handler
    participant R as Router
    participant Q as Reqwest Client
    participant U as Upstream

    C->>A: HTTP request
    A->>H: Request + shared state
    H->>R: path + method
    R-->>H: route / 404 / 405
    H->>Q: Request with streamed body
    Q->>U: HTTP request
    U-->>Q: Response headers
    Q-->>H: Response + body stream
    U-->>Q: Response body chunks
    Q-->>H: Body chunks
    H-->>C: Streamed response
```

## 8. Failure boundaries

- Configuration error: process exits before binding.
- Listener bind error: process exits non-zero.
- Route miss: 404.
- Method mismatch: 405 with `Allow`.
- Upstream transport failure: 502.
- Upstream response-header deadline: 504.
- Stream failure after response headers: terminate stream; do not replace response.
- Parser-level malformed HTTP may be rejected before the handler and is not guaranteed to use the gateway JSON error body.

## 9. Future expansion rule

Do not create placeholder modules for authentication, limits, health, admin, reload, metrics, or load balancing. Introduce a new module only when a feature is approved for a later version and has a concrete implementation task.
