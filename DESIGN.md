# Design

**Status:** v0.1.0 released 2026-12-02. v0.0.1 is superseded.

Two specification packs exist. `DESIGN.md` ranks above `ARCHITECTURE.md` and below
`SECURITY.md` when documents conflict, and within each pack the pack's own
`DESIGN.md` is authoritative over its summaries.

## Released: v0.1.0

The current release. Normative documents:

| Document | Contents |
|---|---|
| [`versions/connduit-v0.1.0-engineering-pack/DESIGN.md`](versions/connduit-v0.1.0-engineering-pack/DESIGN.md) | Authoritative engineering design |
| [`versions/connduit-v0.1.0-engineering-pack/VERSION_SCOPE.md`](versions/connduit-v0.1.0-engineering-pack/VERSION_SCOPE.md) | What v0.1.0 includes and excludes |
| [`versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md`](versions/connduit-v0.1.0-engineering-pack/HTTP_CONTRACT.md) | Routing, framing, headers, deadlines, capacity |
| [`versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md`](versions/connduit-v0.1.0-engineering-pack/CONFIGURATION.md) | Configuration contract |
| [`versions/connduit-v0.1.0-engineering-pack/TEST_PLAN.md`](versions/connduit-v0.1.0-engineering-pack/TEST_PLAN.md) | Required test layers |
| [`versions/connduit-v0.1.0-engineering-pack/RELEASE_CHECKLIST.md`](versions/connduit-v0.1.0-engineering-pack/RELEASE_CHECKLIST.md) | Pre-release gates |

Ships as `connduit 0.1.0`:

- configuration schema `version = 2`, validated at startup;
- paths normalized once, then exact and prefix routing, exact first, with
  optional `strip_prefix` rewriting;
- one public listener and a separate loopback admin listener serving `/livez`,
  `/readyz`, and `/stats`;
- split client-header, upstream-connect, upstream-TTFB, read-idle, and
  write-idle deadlines;
- global and per-upstream in-flight capacity, a request-body cap, and one
  stale-connection retry for bodyless requests;
- bounded counters and one structured JSON log event per request, correlated by
  request ID.

Distribution: GitHub release archives with checksums and build provenance, the
`@connduit/connduit` npm launcher with four platform packages, and the
`connduit` crate on crates.io. See
[`docs/operations/SUPPORT_MATRIX.md`](docs/operations/SUPPORT_MATRIX.md).

## Superseded: v0.0.1

Kept for history; `v0.1.0` supersedes it. Its configuration schema (`version = 1`)
is rejected by the current binary, and
[`docs/operations/migration-v0.0.1-to-v0.1.0.md`](docs/operations/migration-v0.0.1-to-v0.1.0.md)
describes the manual migration.

| Document | Contents |
|---|---|
| [`versions/connduit-v0.0.1-engineering-pack/DESIGN.md`](versions/connduit-v0.0.1-engineering-pack/DESIGN.md) | Protocol and behaviour contract |
| [`versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md`](versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md) | Configuration schema and validation rules |
| [`versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md`](versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md) | Routing, headers, streaming, timeout, errors |

`v0.0.1` shipped `connduit --config <PATH>`, longest-prefix routing, streamed
bodies, and one fixed 10-second response-header deadline.

## Resolved conflicts

The contradictions recorded when the v0.1.0 pack was published are closed, each
by a decision record rather than by a silent edit:

| # | Contradiction | Resolution |
|---|---|---|
| 1 | `VERSION_SCOPE.md` excludes TLS; spike S6 and `DISTRIBUTION.md` required a TLS provider | ADR-0007 D3: spike S6 removed; a TLS provider gates only a release where TLS is in scope |
| 2 | Windows excluded from v0.1.0 while v0.0.1 shipped a Windows binary and CI builds one | ADR-0006: Windows is not a v0.1.0 target; CI keeps building it as a portability signal; no artefact is published |
| 3 | Both versions used `version = 1` for incompatible schemas | ADR-0005: schema is `version = 2`; there is no automatic migration |
| 4 | `ROADMAP.md` Phase 3 expected metrics that the pack excludes | ADR-0007 D4: counters only; no Prometheus or OTLP endpoint |
| 5 | `RELEASE_CHECKLIST.md` asked to select a licence that was already chosen | ADR-0007 D5: MIT, recorded |

## Not defined

Beyond v0.1.0 — TLS, HTTP/2, authentication, general retries, metrics export — is
not specified. Do not infer it. See [`ROADMAP.md`](ROADMAP.md) for the intended
sequence.

Per `AGENTS.md` §2, this file ranks above `ARCHITECTURE.md` and below `SECURITY.md`.
