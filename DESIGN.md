# Design

**Status:** v0.0.1 frozen. The broader Baseline 1.1 is not defined yet.

The normative design for the shipped version is the frozen v0.0.1 engineering
pack:

| Document | Contents |
|---|---|
| [`versions/connduit-v0.0.1-engineering-pack/DESIGN.md`](versions/connduit-v0.0.1-engineering-pack/DESIGN.md) | Protocol and behavior contract |
| [`versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md`](versions/connduit-v0.0.1-engineering-pack/docs/CONFIGURATION.md) | Configuration schema and validation rules |
| [`versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md`](versions/connduit-v0.0.1-engineering-pack/docs/HTTP_BEHAVIOR.md) | Routing, headers, streaming, timeout, errors |
| [`versions/connduit-v0.0.1-engineering-pack/docs/TEST_PLAN.md`](versions/connduit-v0.0.1-engineering-pack/docs/TEST_PLAN.md) | Required automated and manual tests |
| [`versions/connduit-v0.0.1-engineering-pack/docs/PRODUCT_SCOPE.md`](versions/connduit-v0.0.1-engineering-pack/docs/PRODUCT_SCOPE.md) | What the version does and does not promise |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Component model and invariants |

## Baseline 1.1

Baseline 1.1 — HTTP/2, connection-pooling policy, one stale-connection retry, TLS
policy, and metrics — is **not** defined in this repository. Until it is written
and accepted, implement only what the v0.0.1 pack specifies; do not infer the
later behaviour. See [`ROADMAP.md`](ROADMAP.md) for the intended sequence.

Per `AGENTS.md` §2, this file ranks above `ARCHITECTURE.md` and below `SECURITY.md`
when documents conflict.
