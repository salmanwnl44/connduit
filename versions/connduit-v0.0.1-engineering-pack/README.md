# CONNDUIT v0.0.1

A small, self-hosted HTTP reverse proxy written in Rust.

CONNDUIT accepts an HTTP request, selects a configured path-prefix route, forwards the request to that route's upstream, and streams the response back to the client.

## v0.0.1 promise

Given a valid TOML configuration, CONNDUIT can:

1. Start one HTTP listener.
2. Match requests using deterministic path-prefix routing.
3. Enforce an explicit method allowlist per route.
4. Forward requests to one configured HTTP upstream per route.
5. Stream request and response bodies without collecting complete bodies.
6. Return predictable errors for route and upstream failures.

This is an experimental developer preview for local and controlled environments. It is not a hardened public-facing gateway.

## Quick start

Copy the example configuration:

macOS / Linux:

```bash
cp config/connduit.example.toml config/connduit.toml
```

Windows PowerShell:

```powershell
Copy-Item config/connduit.example.toml config/connduit.toml
```

After the Rust implementation is complete and `Cargo.toml` has been created from `Cargo.toml.example`:

```bash
cargo run -- --config config/connduit.toml
```

The example expects services at `127.0.0.1:3001` and `127.0.0.1:3002`.

Test a route:

```bash
curl -i http://127.0.0.1:8080/api/users
```

## Documentation

| Document | Purpose |
|---|---|
| `docs/PRODUCT_SCOPE.md` | Included features and exclusions |
| `DESIGN.md` | Complete v0.0.1 technical design |
| `docs/ARCHITECTURE.md` | Components, ownership, and request lifecycle |
| `docs/CONFIGURATION.md` | TOML schema and validation |
| `docs/HTTP_BEHAVIOR.md` | Routing, forwarding, headers, streaming, and errors |
| `docs/IMPLEMENTATION_PLAN.md` | Ordered implementation phases |
| `docs/TEST_PLAN.md` | Required automated and manual tests |
| `docs/AI_CODING_GUIDE.md` | Rules for AI-assisted implementation |
| `docs/DEFINITION_OF_DONE.md` | Completion and verification gates |
| `docs/architecture/adr/0001-technology-stack.md` | Technology choices |
| `TASKS.md` | Task checklist |
| `AGENTS.md.example` | Repository-level AI instructions |

## Scope boundary

Do not add authentication, rate limiting, load balancing, retries, health checks, TLS termination, hot reload, an admin API, metrics exporters, a dashboard, a database, npm packaging, or distributed components to v0.0.1.

## Design authority

The existing repository-root `AGENTS.md` remains the only active agent instruction file. Merge the v0.0.1 scope rules from `AGENTS.md.example` into it; do not copy the example as a second active file. Reconcile the root Cargo manifest and architecture with this v0.0.1 slice only after reviewing their current contents. Keep later-version roadmap work documented but outside this release's implementation scope.
