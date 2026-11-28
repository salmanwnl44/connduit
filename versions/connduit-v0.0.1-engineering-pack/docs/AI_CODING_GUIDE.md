# AI Coding Guide — CONNDUIT v0.0.1

> This is a feature-specific supplement. The existing repository-root `AGENTS.md` remains authoritative. Merge the v0.0.1 scope rules into that file; do not create a competing nested `AGENTS.md`.

## 1. Purpose

This guide constrains AI-assisted changes. The agent is an implementation partner, not an independent product architect.

## 2. Read before coding

Read:
1. `README.md`
2. `docs/PRODUCT_SCOPE.md`
3. `DESIGN.md`
4. `docs/ARCHITECTURE.md`
5. `docs/CONFIGURATION.md`
6. `docs/HTTP_BEHAVIOR.md`
7. `docs/DEFINITION_OF_DONE.md`
8. `TASKS.md`

The repository-root `AGENTS.md` remains authoritative. Reference this guide from it; do not create another active `AGENTS.md`.

## 3. Scope lock

Implement only the v0.0.1 product scope. Do not add authentication, rate limiting, load balancing, retries, health checks, TLS, admin APIs, hot reload, metrics exporters, databases, dashboards, npm packaging, Docker publishing, or plugin frameworks.

Do not add dependencies for hypothetical future features.

## 4. Before coding

For each task:
1. State the task and acceptance criteria.
2. Inspect the current implementation.
3. Identify the smallest set of files to change.
4. Identify tests to add or update.
5. Call out ambiguity before choosing behavior.
6. Implement only the requested behavior.

Do not rewrite unrelated modules.

## 5. Architecture rules

- One Cargo package and one executable.
- Keep `main.rs` thin.
- Keep config loading/validation separate from routing.
- Keep routing pure and free of network I/O.
- Keep header filtering centralized.
- Construct one shared HTTP client at startup.
- Share validated immutable configuration.
- Do not create an HTTP client per request.
- Do not introduce global mutable state.
- Do not create empty placeholder modules.
- Avoid premature traits and generic frameworks.
- Do not change the TOML contract without updating docs and tests.

## 6. HTTP and streaming rules

- Do not collect complete request or response bodies in the proxy path.
- Do not use `to_bytes`, `collect`, or equivalent for normal forwarding.
- Preserve method, path, query, status, and permitted headers.
- Remove hop-by-hop and `Connection`-nominated headers.
- Remove `Proxy-Connection`.
- Let HTTP libraries manage framing.
- Never use a request-controlled absolute URL as the upstream.
- Do not follow redirects or retry.
- Append the documented `Via` entry.
- Do not replace a response after downstream headers have been sent.
- Do not configure a total Reqwest timeout for the response-header deadline.
- Do not claim the timeout covers response streaming.

## 7. Dependency rules

- Prefer dependencies in `Cargo.toml.example`.
- Before adding a crate, explain why current dependencies cannot solve the task.
- Keep default features disabled where practical and enable only required features.
- Do not upgrade dependencies opportunistically.
- Do not add infrastructure crates for hypothetical later versions.

## 8. Change protocol

1. Inspect current files.
2. State a short plan.
3. Implement the smallest coherent change.
4. Add or update tests.
5. Run formatting, check, tests, and Clippy.
6. Inspect the diff.
7. Report changed files, behavior, actual test results, and limitations.

Never claim a command passed unless it was executed and its output inspected.

## 9. Error and safety rules

- Do not swallow errors.
- Avoid `unwrap()` and `expect()` on runtime or user-controlled input.
- Use typed errors for expected failure categories.
- Keep internal diagnostics separate from client-facing messages.
- Never expose stack traces or raw internal errors to clients.
- Never log secrets, authorization values, cookies, or full query strings.

## 10. Stop conditions

Stop and ask for direction if:
- a requested change conflicts with the frozen scope;
- protocol behavior is undefined;
- a dependency would materially change the architecture;
- a test reveals a contract ambiguity;
- implementation requires weakening a documented safety rule;
- a public config field needs incompatible behavior.

## 11. Required implementation report

After a task, report:

- **Implemented:** exact behavior.
- **Files changed:** paths and purpose.
- **Tests:** commands actually run and observed results.
- **Decisions:** choices made within the documented contract.
- **Limitations:** remaining gaps.
- **Next task:** the next task in `TASKS.md`.
