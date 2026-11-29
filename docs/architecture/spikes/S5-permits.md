# Spike S5: semaphore permits, queueing, and cancellation

- **Issue:** #88 (M00-06)
- **Date:** 2026-11-30
- **Status:** Complete
- **Evidence:** [`tests/spike_s5_permits.rs`](../../../tests/spike_s5_permits.rs) — 5 passing tests

## Questions

1. Does a semaphore keep concurrency at or below the limit under load?
2. Does a queued waiter proceed as soon as a permit is released?
3. Can a queue wait be bounded so capacity rejection can return `503`?
4. Does cancelling a holder release its permit?

## Findings

| Claim | Measured |
|---|---|
| The limit is never exceeded | `the_limit_is_never_exceeded_under_concurrency`: 40 tasks against a limit of 3, peak **≤ 3** |
| A queued waiter proceeds on release | `a_queued_waiter_proceeds_as_soon_as_a_permit_is_released`: still queued while held, completes after `drop` |
| A bounded wait fails rather than queueing forever | `a_bounded_wait_fails_instead_of_queueing_forever`: `timeout` fires, **no permit leaked** |
| Cancelling a holder releases its permit | `cancelling_a_holder_releases_its_permit`: after `abort`, reacquisition succeeds |
| Permits can be added at runtime | `permits_can_be_added_at_runtime_without_exceeding_the_new_limit` |

## What this means for v0.1.0

**1. `tokio::sync::Semaphore` with `acquire_owned` is sufficient.**
A permit is released by `Drop`, so success, error, timeout, and task cancellation all
return it. That is exactly invariant I6, and it does not need a hand-rolled guard.

**2. Bounded queue wait maps directly to `503`.**
`timeout(queue_wait, acquire())` produces the rejection the contract describes, and a
cancelled acquisition leaks nothing. `queue_wait = 0` means "no queueing", which the
same code path expresses with a zero duration.

**3. Dynamic resize is not needed.**
`add_permits` works, but v0.1.0 configuration is immutable after activation, so the
limit never changes at runtime. Keeping the resize path out of `limits` removes a
capability with no caller.

**4. Two semaphores, not one.**
A global in-flight semaphore and a per-upstream one are independent; acquiring both
in a fixed order (global, then upstream) avoids the deadlock that mixed ordering
would create. The ordering must be a written rule in `limits`.

## Consequences for implementation

- `limits` exposes `acquire(upstream: Option<&UpstreamId>) -> Result<Permit, LimitError>`
  with the fixed acquisition order documented at the type.
- `LimitError::Exhausted` is the only outcome that maps to `503`; a cancelled wait
  maps to nothing, because the request is gone.
- Connection limiting in `listener` uses the same primitive, with its own semaphore.

## Not answered here

- Fairness between upstreams under contention. Tokio's semaphore is FIFO; measured
  fairness is a benchmark question, not a correctness one.
- Interaction with the body cap (`413`). That is a byte counter, not a permit, and is
  covered by M05-04.
