# ADR-0021: Milestone structure from 0.3.0 to 1.0

**Status:** accepted
**Date:** 2026-12-10
**Issue:** #360 (Decision 1)
**Amends:** `ROADMAP.md`; the milestone table in `versions/connduit-v0.1.0-engineering-pack/DESIGN.md` section 15 (lines 950-1040)
**Amended:** 2026-12-16 -- the no-eligible-target `503` listed in the 0.3.0 row
belongs to 0.4.0 (D11, #405). The table below is left exactly as written; see
**Amendment** at the end. No other row changes, and no part of the milestone
structure is reversed.

## Context

The design pack defines seven milestones: `v0.1 --- Working HTTP gateway`
(DESIGN:952), `v0.2 --- Safe to expose` (:979), `v0.3 --- Access control`
(:994), `v0.4 --- Traffic management` (:1003), `v0.5 --- Operations` (:1012),
`v0.6 --- Hardening and release candidate` (:1021), and `v1.0 --- Stable`
(:1031).

The repository has drifted from that numbering, and nothing recorded it:

- Release 0.2.0 shipped the design's `v0.2` TLS items **plus** Windows as a
  Tier 1 platform, which the design places in `v0.3` (ADR-0018).
- `versions/connduit-v0.2.0-engineering-pack/VERSION_SCOPE.md:32` defers the
  rest of the design's `v0.2` — multiple targets and round-robin, the
  per-target health state machine, DNS policy, safe reload with state
  continuity, old-generation monitoring, and slow-client protection — to the
  repository's 0.3.0.
- Consequently the design's `v0.3 --- Access control` and
  `v0.4 --- Traffic management` had **no repository milestone at all**, and no
  new issue could answer "which release is this for".
- Upstream client certificates were one third of a single `v0.2` design bullet
  ("upstream HTTPS, custom CA bundle, and optional client certificate"); 0.2.0
  shipped the first two and excluded the third (`VERSION_SCOPE.md:23`), leaving
  mutual TLS in no release.

A straight shift-by-one would fix the numbering but leaves 0.3.0 holding six
interdependent features, four of which are unspecified beyond a one-line
mention. The root `DESIGN.md:87-92` is explicit about that:

> "Beyond the v0.2.0 pack — HTTP/2, authentication, general retries, multiple
> targets, health checks, reload, metrics export — is not specified. Do not
> infer it."

So every one of those features needs a decision or an ADR before code. A
release that bundles six of them has six open decisions in its critical path
and cannot be scheduled or finished.

## Decision

The remaining work is regrouped into **eight releases**, keeping the design's
content intact and changing only how it is grouped and numbered. The design's
milestone *contents* are preserved exactly; nothing is dropped.

| Release | Theme | Contents | Design origin |
|---|---|---|---|
| **0.3.0** | Static redundancy | Snapshot-handle refactor; multiple targets per upstream; round-robin selection; the no-eligible-target `503`; slow-client protection | `v0.2` remainder (part) |
| **0.4.0** | Adaptive resilience | Per-target health state machine, passive signals first then active probes; DNS policy | `v0.2` remainder (part) |
| **0.5.0** | Safe reload | State registry with compatibility fingerprints; reload over SIGHUP, a local Unix socket, and a Windows named pipe; state continuity; old-generation monitoring | `v0.2` remainder (part) |
| **0.6.0** | Access control | API keys, rate limiting, CORS, secret references, audit events | design `v0.3` |
| **0.7.0** | Traffic management | Power-of-two-choices least-in-flight selection, weights, retry budgets, outlier ejection | design `v0.4` |
| **0.8.0** | Operations | The design's `v0.5` contents | design `v0.5` |
| **0.9.0** | Hardening and release candidate | The design's `v0.6` contents | design `v0.6` |
| **1.0.0** | Stable | The design's `v1.0` contents; the public API and configuration schema become compatibility commitments | design `v1.0` |

Upstream mutual TLS is **backlog with no milestone**. The design calls the
client certificate "optional" and no operator has asked for it; it gets a
milestone when there is a reason, not on speculation.

Three rules govern the grouping:

1. **A release holds at most one unspecified feature area.** The reason 0.3.0
   is split off is that multiple targets is the one deferred feature whose
   schema the design already shaped (section 8.1, lines 546-555), so it needs
   the fewest new decisions.
2. **Behaviour-neutral refactors ship before the features that need them**, and
   alone. The snapshot-handle refactor is in 0.3.0 rather than 0.5.0 with
   reload, because it touches the security-sensitive request path and is far
   easier to review when it changes no behaviour.
3. **Old-generation monitoring ships with reload, not after it.** The design
   requires a live generation count and a warning when an old generation
   outlives a threshold (DESIGN:744-746). Reload without it is not operationally
   supportable, so they are one release.

## Consequences

- Every open and future issue has a milestone that can be checked. That was
  Decision 1's stated requirement on #360.
- Releases get smaller and more frequent. 0.3.0 delivers one capability —
  two backends behind one upstream — which is the most-requested thing a
  reverse proxy without it cannot do, and the v0.1 schema was shaped so that
  it needs no configuration migration (DESIGN:548-551).
- The design pack's milestone numbers no longer match the repository's. This
  ADR is the mapping, and the design pack stays unedited as released history.
- Eight releases to 1.0 is more than the design's five remaining. The work is
  the same; the increments are smaller. A release that cannot be finished is
  worse than two that can.
- 1.0 now carries an explicit meaning: the public API and configuration schema
  become compatibility commitments. Before 1.0 the library API may break with
  a changelog note, which 0.3.0 will need when `ValidatedUpstream` gains
  multiple targets.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Shift every design milestone down by one | Fixes the numbering but leaves 0.3.0 holding six interdependent features and six open decisions. Unschedulable, and the first release would be the largest in the project's history |
| Keep the design's numbers and absorb access control into 0.3.0 | Makes the mismatch worse: 0.3.0 would hold the deferred resilience work *and* the design's `v0.3`, and nothing would record why |
| Define 0.3.0 only, leave later milestones unnumbered | Leaves "which release is this for" unanswerable for anything beyond the next release, which is the exact problem #360 raised |
| Put the snapshot refactor in 0.5.0 with reload | The refactor touches the request path. Reviewing it inside a reload change means reviewing a behaviour-neutral restructuring and a new control channel at once, in the file that holds the GHSA-3gfq-p833-x2r9 fix |

## Amendment, 2026-12-16: the `503` is 0.4.0 content

The 0.3.0 row lists "the no-eligible-target `503`" among this release's
contents. It is not in v0.3.0 and was never implemented there.

D11 moved it to 0.4.0 before any of it was built, and the reason is that in
0.3.0 the condition **cannot occur**: validation guarantees every upstream has
at least one target, there is no health checking until 0.4.0, so no target can
become ineligible, and two failed connects already answer `502 upstream_connect`,
which says more than a `503` would. Implementing it in 0.3.0 would have added an
`Outcome` variant whose counter is always zero, and the `Retry-After` value the
design allows (DESIGN:781-782) can only be derived from a recovery interval that
0.3.0 has no way to know.

The row is annotated rather than rewritten because `README.md` section 7 lists
editing an accepted ADR as an anti-pattern -- it destroys the historical record
-- and because the row is evidence of something worth keeping: this is what the
milestone looked like when the structure was decided, before the release found
out that one of its features had no reachable condition. The release gate for
v0.3.0 (#403) is what caught the drift.

The 0.4.0 row's "per-target health state machine" is where the `503` lands,
which is the same place its `Retry-After` value comes from.
