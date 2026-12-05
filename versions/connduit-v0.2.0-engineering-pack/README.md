# CONNDUIT v0.2.0 Engineering Pack

**Purpose:** scope and contracts for v0.2.0, the release that follows v0.1.0.

**Status:** planned. Nothing in this pack is a claim that the behaviour exists; the support matrix is updated only when a row is implemented, tested, and documented.

## Release promise

The gateway from v0.1.0, corrected by the post-release audit, running on Windows as well as Linux and macOS, and able to terminate and originate TLS.

## Contents

- [`VERSION_SCOPE.md`](VERSION_SCOPE.md) — what v0.2.0 includes, excludes, and defers.
- [`WINDOWS.md`](WINDOWS.md) — the Windows platform contract.
- [`TLS.md`](TLS.md) — the listener and upstream TLS contract.
- [`RELEASE_CHECKLIST.md`](RELEASE_CHECKLIST.md) — gates before the tag.

The v0.1.0 pack remains the baseline. Where this pack is silent, the v0.1.0 contract as amended by ADR-0014 to ADR-0017 applies.

## Plan

Modules, tasks, and dependencies: [`docs/implementation/v0.2.0/`](../../docs/implementation/v0.2.0/).
