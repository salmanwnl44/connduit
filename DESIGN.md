# Design

**Status:** v0.0.1 shipped. v0.1.0 in progress.

Two specification packs exist. `DESIGN.md` ranks above `ARCHITECTURE.md` and below
`SECURITY.md` when documents conflict, and within each pack the pack's own
`DESIGN.md` is authoritative over its summaries.

## Shipped: v0.0.1

The released gateway. Normative documents:

| Document | Contents |
|---|---|
| [`versions/connduit-v0.0.1-engineering-pack/DESIGN.md`](versions/connduit-v0.0.1-engineering-pack/DESIGN.md) | Protocol and behaviour contract |
| [`versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md`](versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md) | Configuration schema and validation rules |
| [`versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md`](versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md) | Routing, headers, streaming, timeout, errors |

Ships as `v0.0.1`: `connduit --config <PATH>`, longest-prefix routing, streamed
bodies, one fixed 10-second response-header deadline.

## In progress: v0.1.0

The next milestone. Normative documents:

| Document | Contents |
|---|---|
| [`versions/connduit-v0.1.0-engineering-pack/DESIGN.md`](versions/connduit-v0.1.0-engineering-pack/DESIGN.md) | Authoritative engineering design |
| [`versions/connduit-v0.1.0-engineering-pack/VERSION_SCOPE.md`](versions/connduit-v0.1.0-engineering-pack/VERSION_SCOPE.md) | What v0.1.0 includes and excludes |
| [`versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md`](versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md) | Routing, framing, headers, deadlines, capacity |
| [`versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md`](versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md) | Configuration contract |
| [`versions/connduit-v0.1.0-engineering-pack/TEST_PLAN.md`](versions/connduit-v0.1.0-engineering-pack/TEST_PLAN.md) | Required test layers |
| [`versions/connduit-v0.1.0-engineering-pack/RELEASE_CHECKLIST.md`](versions/connduit-v0.1.0-engineering-pack/RELEASE_CHECKLIST.md) | Pre-release gates |
| [`docs/implementation/v0.1.0/MODULE_MAP.md`](docs/implementation/v0.1.0/MODULE_MAP.md) | Module architecture derived from the pack |
| [`docs/implementation/v0.1.0/WORK_BREAKDOWN.md`](docs/implementation/v0.1.0/WORK_BREAKDOWN.md) | 44 tracked work packages |

### Known conflicts inside the v0.1.0 pack

Recorded, not silently resolved. **M00-01 (`#81`-series issue) owns the decisions.**

1. TLS is excluded by `VERSION_SCOPE.md` but spike S6 and `DISTRIBUTION.md` require a TLS provider to cross-compile.
2. Windows is excluded from the v0.1 matrix while `v0.0.1` ships a Windows binary and CI builds one.
3. Both versions use `version = 1` for incompatible schemas; migration is undefined.
4. `ROADMAP.md` Phase 3 expects metrics that the pack excludes.
5. `RELEASE_CHECKLIST.md` still asks for a licence decision that was made (MIT).

Until these are decided, implement only what is unambiguous.

## Not defined

Beyond v0.1.0 — TLS, HTTP/2, authentication, general retries, metrics export — is
not specified. Do not infer it. See [`ROADMAP.md`](ROADMAP.md) for the intended
sequence.

Per `AGENTS.md` §2, this file ranks above `ARCHITECTURE.md` and below `SECURITY.md`.
