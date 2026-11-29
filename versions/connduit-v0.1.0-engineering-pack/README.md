# CONNDUIT v0.1.0 Engineering Pack

**Purpose:** implementation and release specification for the v0.1 working HTTP gateway.

This archive translates the supplied *CONNDUIT Final Engineering Design* into a versioned, practical engineering pack. The design document is the source of truth; the companion documents summarize its v0.1 scope and turn it into implementation and release checklists.

## Important status

This is a **specification/documentation pack**, not a compiled CONNDUIT release. It does not contain Rust implementation code, prebuilt binaries, or a published npm package. It does not claim that every v0.1 capability is already implemented.

The source design calls this milestone **v0.1**. This pack names the corresponding SemVer target **v0.1.0**.

## Release promise

Route configured HTTP requests to configured backends while preserving documented streaming and HTTP behavior.

## Package contents

- `DESIGN.md` — complete supplied engineering design, retained as the authoritative baseline.
- `VERSION_SCOPE.md` — exact v0.1.0 feature boundary and exclusions.
- `IMPLEMENTATION_PLAN.md` — milestones M00–M07 and exit criteria.
- `CONFIGURATION.md` and `config/connduit.example.toml` — v0.1 configuration contract and example.
- `HTTP_CONTRACT.md` — routing, framing, headers, streaming, timeout, and failure semantics.
- `TEST_PLAN.md` — required unit, integration, property, fuzz, and release checks.
- `DISTRIBUTION.md` — binary, container, and npm developer-channel responsibilities.
- `SECURITY.md` — security requirements and release safeguards.
- `SUPPORT_MATRIX.md` — supported protocol/platform boundary.
- `RELEASE_CHECKLIST.md` — pre-release gates.
- `CHANGELOG.md` — initial unreleased entry.

## How to use this pack

1. Read `DESIGN.md` first. It defines the intended architecture and contracts.
2. Use `VERSION_SCOPE.md` to prevent later-version features from leaking into v0.1.0.
3. Implement in the order in `IMPLEMENTATION_PLAN.md`.
4. Treat a capability as supported only when it is implemented, tested, documented, and operationally understood.
5. Do not publish until all release gates are checked and owner decisions (especially the license) are resolved.

## Authority and conflicts

If a summary document appears to differ from `DESIGN.md`, use `DESIGN.md` and update the summary. The pack is intentionally not a second Rust project skeleton and does not invent a Cargo manifest, npm manifest, license, or implementation status.
