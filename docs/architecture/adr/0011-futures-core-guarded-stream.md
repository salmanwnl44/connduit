# ADR-0011: Use `futures-core` for a permit-holding response stream

**Status:** accepted
**Date:** 2026-12-01
**Issue:** #113 (M05-03)

## Context

An in-flight permit must live until the response body finishes, not only until
the upstream headers arrive. That means the body stream has to own the permit.
`axum::body::Body::from_stream` accepts any `futures_core::Stream`, so the
adapter must implement that trait.

## Decision

Add `futures-core` as a direct dependency and implement a small
`GuardedStream<S, G>` that polls a boxed inner stream and drops `G` (the
permits) with itself.

## Consequences

- `futures-core` is already in `Cargo.lock` through `reqwest` and `hyper`; it is
  a trait-only crate with no runtime and no MSRV impact.
- The permit is released on every path the body can end: completion, client
  abort, upstream error, and shutdown, because all of them drop the body.
- No task or channel is introduced to carry the permit, so there is nothing to
  leak or join.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Hold the permit only until headers | A slow body would consume unbounded upstream capacity |
| Spawn a task to stream into a channel | Adds a task and a buffer to leak-check for no benefit |
| Attach the permit to a request extension | Extensions live on the request, not the response body |
