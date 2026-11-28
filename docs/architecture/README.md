# Architecture Documentation

This directory contains the structural and decision records for Connduit. It answers two different questions:

- **What is the system?** → [`ARCHITECTURE.md`](../../ARCHITECTURE.md) and the normative [`DESIGN.md`](../../DESIGN.md).
- **Why is it this way?** → the [Architecture Decision Records](adr/README.md).

---

## 1. Document hierarchy

| Layer | Document | Status | Authority |
|---|---|---|---|
| Behavior | `DESIGN.md` | Normative | Defines protocol and observable behavior |
| Structure | `ARCHITECTURE.md` | Descriptive | Explains components, boundaries, invariants |
| Decisions | `docs/architecture/adr/*` | Binding | Records accepted decisions and their consequences |
| Threats | `docs/security/THREAT_MODEL.md` | Binding | Defines trust boundaries and required mitigations |
| Operations | `docs/operations/` | Binding | Defines how the service is run and recovered |

If the descriptive architecture and the normative design disagree, `DESIGN.md` wins and `ARCHITECTURE.md` is corrected. If a decision record and the architecture disagree, the ADR wins until it is superseded.

---

## 2. Current status

| Item | Status | Note |
|---|---|---|
| `DESIGN.md` Baseline 1.1 | **Missing** | 0 bytes in the repository; blocks implementation |
| `ARCHITECTURE.md` | Baseline | Derived from README; open questions listed |
| ADR-0001 (record decisions) | Accepted | Process baseline |
| ADR-0002 (AI-assisted development) | Accepted | Agent governance |
| ADR-0003 (specification before implementation) | Accepted | Blocks implementation until the spec is restored |
| ADR-0004 (Rust toolchain baseline) | Accepted | Edition 2024, MSRV 1.85, stable channel |
| Threat model | Baseline | Requires review before the first network-facing release |
| Runtime and HTTP stack | Undecided | Requires an ADR before implementation |

The missing specification is the single largest architectural risk. See `docs/engineering/BOOTSTRAP_AUDIT.md`.

---

## 3. How to change the architecture

1. **Describe the problem.** What forces require a change? What fails if we do nothing?
2. **Write an ADR in `proposed` status.** Include at least two alternatives and the consequences of each.
3. **Update `ARCHITECTURE.md`** in the same PR if the change alters components, boundaries, or invariants.
4. **Update `DESIGN.md`** if observable behavior changes.
5. **Update the threat model** if a trust boundary moves.
6. **Get review.** Security-sensitive changes need a security review; dependency changes need license and audit checks.
7. **Accept and merge.** Change the ADR status to `accepted`; do not rewrite it later.

An architecture change without an ADR is a defect, even if the code works.

---

## 4. Invariants

The invariants in `ARCHITECTURE.md` §5 are the contract between components. A change that violates one requires an ADR that explicitly supersedes it. Invariants must have executable fitness functions before the related feature is considered complete.

---

## 5. Open decisions

The following decisions are unresolved and must not be assumed in code:

- exact normalization algorithm and ordering;
- supported HTTP versions at the listener and upstream;
- TLS termination versus pass-through;
- default and maximum limits;
- configuration format and schema version;
- public library API versus binary-only;
- observability exporters;
- retry definition for stale reused connections;
- error response body contract;
- supported platforms and MSRV.

Each decision becomes an ADR before implementation.

---

## 6. Review cadence

- Architecture is reviewed at every phase gate in `ROADMAP.md`.
- The threat model is reviewed before any network-facing release and after any security incident.
- ADRs are never edited after acceptance; supersede them with a new record.
- Stale documents are corrected or deleted, not left to mislead.
