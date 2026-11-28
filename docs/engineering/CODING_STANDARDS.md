# Coding Standards — Rust

**Status:** Binding
**Owner:** Maintainer
**Scope:** all Rust code in `src/`, `tests/`, `benches/`, and `fuzz/`.

These standards exist to make the code predictable to review, safe to change, and cheap to operate. They are not style preferences. Where a rule is marked **MUST**, a deviation requires a written justification in the PR.

---

## 1. Toolchain and edition

- **Edition:** 2024.
- **MSRV:** declared in `Cargo.toml` and tested in CI. Do not use a feature newer than the MSRV.
- **Toolchain:** pinned in `rust-toolchain.toml`. CI uses the same channel.
- **Formatting:** `rustfmt` with the repository's `rustfmt.toml`. Formatting is not reviewed by hand.
- **Linting:** `clippy` with `-D warnings`. Do not add crate-level `allow` attributes.

---

## 2. Module and API design

### 2.1 Visibility

- Default to private. Use `pub(crate)` for internal sharing.
- `pub` is a compatibility promise. Every `pub` item needs documentation and a reason to be public.
- Do not expose internal types in public signatures. Define a stable boundary type instead.
- Re-exports are allowed only to present a deliberate public API, never to paper over a messy module graph.

### 2.2 Module boundaries

- One responsibility per module. If a module needs "and" to describe it, split it.
- Keep `lib.rs` a composition surface, not an implementation dump.
- `main.rs` is a composition root: parse arguments, initialize telemetry, build dependencies, run, shut down. No routing or forwarding logic.
- No cyclic dependencies. If two modules need each other, extract the shared concept or invert the dependency.

### 2.3 Functions

- Prefer small functions with explicit inputs and outputs.
- Avoid boolean parameters; use an enum or a named type.
- Avoid more than five parameters; group related values into a struct.
- Return `Result` rather than writing to an out-parameter.
- Do not hide I/O in a function that looks pure. Name it for what it does.

### 2.4 Types

- Make illegal states unrepresentable. Prefer enums over stringly-typed modes.
- Use newtypes for identifiers that must not be confused (`RouteId`, `UpstreamId`).
- Do not use `String` for a closed set of values.
- Derive only the traits you need. `Debug` must not print secrets; implement it manually where necessary.
- Avoid `Clone` on large request/response bodies. Clone handles, not payloads.

---

## 3. Naming

| Item | Convention | Example |
|---|---|---|
| Types, traits, enums | `UpperCamelCase` | `RouteTable`, `UpstreamPool` |
| Functions, modules, variables | `snake_case` | `select_route`, `connect_timeout` |
| Constants | `SCREAMING_SNAKE_CASE` | `MAX_HEADER_BYTES` |
| Type parameters | short `UpperCamelCase` | `T`, `E`, `S` |
| Lifetimes | short lowercase | `'a`, `'req` |

Names must describe intent, not implementation. `normalized_path` is better than `path2`. Avoid abbreviations except well-known ones (`http`, `tcp`, `uri`). Do not encode types in names (`path_str`).

---

## 4. Error handling

### 4.1 Library errors

- Use a typed error enum with `thiserror` (or the approved equivalent).
- Preserve the source chain. Do not convert an error to a string and discard it.
- Add context at the boundary where the operation is known: "connect to upstream", not "I/O error".
- Do not use `Box<dyn Error>` in library APIs.
- Error variants must be actionable. A variant that says `Internal(String)` is a code smell.

### 4.2 Binary errors

- `main` may use `anyhow` (or the approved equivalent) to add process-level context.
- `main` returns `Result<(), E>` and exits non-zero on failure. Do not call `process::exit` deep in the call stack.
- Print a concise diagnostic to stderr; put detail in structured logs.

### 4.3 Panics

- **MUST NOT** panic on untrusted input.
- `unwrap` and `expect` are forbidden in request-handling paths. In tests and startup validation, they are acceptable when the invariant is obvious.
- Indexing and slicing must be proven in-bounds. Prefer `get`.
- Arithmetic on untrusted lengths must use checked operations.
- `panic = "abort"` may be used in release builds only after an ADR confirms that no code relies on unwinding.

### 4.4 HTTP mapping

- Map errors to responses in one place.
- Client errors (`4xx`) must not leak internal detail.
- Server errors (`5xx`) return a stable body and a correlation ID; the detail goes to logs.
- Never include an upstream address, file path, dependency version, or stack trace in a response.

---

## 5. Async and concurrency

- **No blocking calls on the async runtime.** Use the blocking pool for file I/O, DNS if the resolver is blocking, and CPU-heavy work.
- **Every await has a deadline** at the request boundary: connect, header, idle, TTFB, total.
- **Cancellation safety:** a future may be dropped at any `.await`. Do not leave a connection checked out, a lock held, or a buffer half-written.
- **Bounded everything:** channels, queues, pools, and buffers have explicit limits.
- **No `tokio::spawn` without ownership and supervision.** A detached task must have a shutdown path and a way to report failure.
- **No shared mutable state without a clear owner.** Prefer message passing or `Arc` with immutable data.
- **Locks are not held across `.await`.** Use the runtime's async lock only when necessary, and document why.
- **`select!` branches must be cancel-safe.** If a branch is not cancel-safe, restructure it.
- **Backpressure over buffering.** When a bound is reached, fail fast with a defined status.

---

## 6. Unsafe

- `unsafe` is forbidden by default (`unsafe_code = "forbid"`).
- An exception requires an ADR covering the need, alternatives, invariants, and test strategy.
- Every `unsafe` block must have a `// SAFETY:` comment that proves each invariant.
- Unsafe code must be covered by unit tests, Miri where applicable, and fuzzing for parser-adjacent code.
- Do not use `unsafe` to micro-optimize before a profile proves it matters.

---

## 7. Logging and telemetry

- Use the approved structured logging facade (`tracing` is the default).
- Log events, not sentences. Include stable fields: `request_id`, `route_id`, `upstream_id`, `status`, `duration_ms`, `error_code`.
- **Never log** authorization headers, cookies, API keys, query parameters that may contain tokens, or full request bodies.
- Do not log at `debug` in a hot loop without a sampling or rate-limit strategy.
- Log a failure once, at the boundary. Do not log and re-log at every layer.
- Metrics must have bounded cardinality. Never use a raw path, user ID, or IP as a label.
- See `docs/engineering/OBSERVABILITY.md`.

---

## 8. Comments and documentation

- Comments explain **why**, not **what**. The code explains what.
- Every public item has a doc comment that states behavior, errors, and panics.
- Document invariants and safety assumptions at the type or function that relies on them.
- Do not leave commented-out code. Delete it; git remembers.
- Do not write comments that restate the next line (`// increment counter`).
- TODOs must include an owner and an issue: `// TODO(@user, #123): ...`.
- Keep documentation close to the code it describes; link to design docs for the full rationale.

---

## 9. Dependencies

- `std` first. Add a crate only when it removes more risk than it introduces.
- Every new dependency needs an ADR covering purpose, alternatives, license, maintenance, MSRV, binary size, and security surface.
- Disable default features unless the ADR justifies them.
- Pin major versions in `Cargo.toml`; commit `Cargo.lock` for the binary.
- No git or path dependencies in release builds.
- Run `cargo deny check` and `cargo audit` before proposing the change.
- Prefer crates with a clear security policy, recent releases, and a small transitive graph.

---

## 10. Configuration

- Validate at startup; fail closed with a non-zero exit.
- Reject unknown keys unless a compatibility ADR allows them.
- Keep configuration immutable after validation. Share it behind an `Arc`.
- Never embed secrets in configuration files that are logged or committed.
- Provide safe defaults for every optional value, and document the unsafe ones.
- Configuration changes are behavior changes: update the reference and the changelog.

---

## 11. Performance

- Do not optimize without a profile. Record the profile and the hypothesis.
- Keep allocations out of the request hot path where practical. Reuse buffers from a bounded pool.
- Prefer streaming over collecting. Do not read a body into memory to forward it.
- Avoid `format!` in hot paths; use structured fields and lazy formatting.
- Benchmark before and after. A performance claim without a benchmark is not accepted.
- A regression greater than 5% on a tracked benchmark requires an ADR or a waiver.

---

## 12. Testing

- Every behavior change has a test.
- Every bug fix has a regression test that fails on the previous revision.
- Tests are deterministic, isolated, and free of `sleep`.
- Unit tests live next to the code; integration tests live in `tests/`; benchmarks in `benches/`; fuzz targets in `fuzz/`.
- Do not test private implementation details when a public behavior test is possible.
- See `docs/engineering/TESTING_STRATEGY.md`.

---

## 13. Review checklist for the author

Before requesting review:

- [ ] The diff is one logical concern and within budget.
- [ ] Names describe intent; no abbreviations or type suffixes.
- [ ] Public items are documented; errors and panics are stated.
- [ ] No `unwrap`/`expect` in request paths.
- [ ] No blocking call on the async runtime.
- [ ] Every queue, buffer, and wait is bounded.
- [ ] Errors preserve context and do not leak internals.
- [ ] Logs contain no secrets and have bounded cardinality.
- [ ] Tests cover success, failure, and boundary cases.
- [ ] No new dependency without an ADR.
- [ ] `cargo fmt`, `clippy`, and `test` pass.
- [ ] Docs and changelog are updated.

---

## 14. Anti-patterns

| Anti-pattern | Why it is rejected | Do instead |
|---|---|---|
| `unwrap()` in a handler | Crashes the process on hostile input | Return a typed error |
| `Box<dyn Error>` in a library API | Erases actionable context | Use a typed enum |
| `String` for a closed set | Invalid states, typos | Use an enum |
| `clone()` on a body | Doubles memory per request | Pass a handle or stream |
| `tokio::spawn` with no supervision | Leaks tasks and hides failures | Own the task and its shutdown |
| `Mutex` held across `.await` | Deadlock and latency | Restructure or use an async lock with proof |
| `#[allow(clippy::all)]` | Hides real defects | Fix the lint or allow one lint with a reason |
| Logging a full URL | Leaks tokens and PII | Log route ID and redacted path |
| Retrying every error | Amplifies outages | Retry only the defined, idempotent case |
| Catch-all `Internal(String)` | Unactionable and leaky | Define specific variants |
| Speculative abstraction | Cost with no user | Add it when the second use case exists |
