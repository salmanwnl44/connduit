# v0.0.1 Acceptance Supplement

> Apply the existing repository quality gates as the authority. This file adds only v0.0.1-specific acceptance checks; it does not replace root quality policy.

A task is complete only when all applicable conditions are satisfied.

## Behavior

- Matches the v0.0.1 scope and documented HTTP behavior.
- Success and failure paths are defined.
- No future-version capability is introduced accidentally.

## Architecture

- Responsibilities remain in the correct module.
- No circular dependency is introduced.
- No unnecessary abstraction or dependency is added.
- Shared client and immutable configuration are reused.

## Correctness

- Normal behavior is tested.
- Relevant failure and boundary cases are tested.
- Headers and body semantics follow the HTTP contract.
- Streaming is not replaced with full-body buffering.

## Reliability and safety

- Runtime input does not cause an avoidable panic.
- Errors are propagated or mapped deliberately.
- No unbounded application-level queue is introduced.
- Cancellation behavior is considered.
- No secrets are logged.
- No client-controlled URL selects the upstream.
- Raw internal errors are not returned to clients.
- Example configuration binds to loopback.

## Documentation

- Config changes are reflected in the example and reference.
- Observable HTTP behavior is documented.
- Known limitations are explicit.
- AI instructions match the current design.

## Verification

Run and inspect:

```bash
cargo fmt --check
cargo check --all-targets
cargo test --all-targets
cargo clippy --all-targets --all-features -- -D warnings
```

A task is not complete if required checks were skipped. If a command cannot run, state why and do not imply success.

## Status vocabulary

- **Planned:** documented, not implemented.
- **Implemented:** code exists, but support is not yet proven.
- **Tested:** relevant automated tests pass.
- **Supported:** tested, documented, and included in the v0.0.1 support statement.
