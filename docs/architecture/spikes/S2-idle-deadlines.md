# Spike S2: read-idle and write-idle deadlines at the I/O layer

- **Issue:** #85 (M00-03)
- **Date:** 2026-12-01
- **Status:** Complete
- **Evidence:** [`tests/spike_s2_idle.rs`](../../../tests/spike_s2_idle.rs) — 4 passing tests

## Question

`HTTP_CONTRACT.md` requires `read_idle` and `write_idle` to be enforced **where the
I/O happens**, not "merely around body-frame polling". Is that achievable, and what
does it cost?

## Method

Two async helpers wrap a single read or write with `tokio::time::timeout`. A body
loop would call them per operation, so the deadline belongs to the I/O rather than
to the frame loop.

```rust
async fn read_with_idle<R>(reader: &mut R, buf: &mut [u8], idle: Duration) -> io::Result<usize>
async fn write_with_idle<W>(writer: &mut W, buf: &[u8], idle: Duration) -> io::Result<usize>
```

## Findings

| Claim | Measured |
|---|---|
| A stalled read hits the deadline | `a_stalled_read_hits_the_deadline`: `TimedOut` after ≥ 45 ms of a 50 ms deadline |
| A prompt read is unaffected | `a_prompt_read_succeeds` |
| A stalled write hits the deadline | `a_stalled_write_hits_the_deadline`: a 64-byte pipe with no reader blocks, then times out |
| The wrapper does not dominate throughput | 8 MiB at 64 KiB chunks: **raw 918 MiB/s, wrapped 1010 MiB/s** |

The throughput difference is **below run-to-run noise**. This is a loopback
measurement on one machine, not a benchmark; it only needs to rule out the wrapper
dominating the cost, and it does.

## What this means for v0.1.0

**1. Deadline-per-operation is the right shape.**
It satisfies "at the I/O layer" without threading a deadline through the body
combinators, and it composes with backpressure: a blocked read is a stalled peer,
which is exactly what `read_idle` is for.

**2. Read cancellation is safe; write cancellation is not, and must not be.**
Dropping a pending `read` loses no bytes. Dropping a pending `write` can lose track
of how many bytes the kernel accepted. Therefore a `write_idle` expiry must **abort
the connection**, never retry the write — the downstream is gone either way, and
retrying could duplicate or reorder bytes.

**Later finding, from #333: above TLS, a ready write is not progress.**
This spike measured the wrapper over a plain socket, where `Ready(Ok(n))` from
`poll_write` means the kernel accepted `n` bytes -- so treating a ready write as
progress was correct. With a TLS layer between the wrapper and the socket it is
not: `tokio-rustls` returns `Ready(Ok(n))` once it has copied plaintext into its
own buffer, and documents that "it does not guarantee the final data to be sent.
To be cautious, you must manually call `flush`." A client that stopped reading
could therefore clear the deadline once per buffered frame, measured at 6005 ms
against a 3 s bound.

The write deadline is now cleared by a completed **flush** rather than by a
write, because `Stream::poll_flush` drives `write_io`, which returns `Pending`
on `WouldBlock` from the socket. So "at the I/O layer" is satisfied at the TLS
layer's boundary with the socket rather than at the socket itself. A ready
**read** is still progress and is unchanged: TLS yields plaintext only after
decrypting a complete record, which requires bytes off the socket.

**Superseded in part, from #415: over TLS a flush does not complete at all
while a response is streaming.** The paragraph above is right about what a
completed flush proves and wrong to assume one arrives. Measured, with the
shipping default `write_idle = 30s`: a TLS client reading at a healthy
483 KiB/s was **cut at 30.03 s** having received 15,063,727 of 25,165,824
bytes, while `origin/main` served the same 24 MiB in 50.90 s. On *both*
branches **zero flushes completed after t = 16 ms**; `main` survived only
because a ready write still cleared the deadline there.

Two mechanisms, the second sharper than the issue predicted:

- a flush completes only when rustls' `sendable_tls` is empty, and hyper
  refills it from the body while `can_buffer_body()` holds, so it never is —
  46 of 46 flush polls returned `Pending`;
- `Buffered::poll_flush` drains hyper's own `write_buf` through `poll_write`
  first and returns `Pending` the moment a write does, so hyper often never
  reaches the TLS flush: `poll_flush` was polled **58** times against **702**
  polls of `poll_write`, and the expiry fired in `after_buffered_write`, on a
  pending **write**.

After the response head, therefore, no poll on the stream could clear the
deadline. The failure was not confined to slow clients: **every TLS response
taking longer than `write_idle` to deliver was cut.**

A plaintext control completed on both branches, with 27–28 completed flushes
spread right through the transfer and zero pending ones — over a plain socket a
ready write means the kernel took the bytes, `write_buf` empties, and the
socket's own no-op flush completes. The HTTP machinery was never the problem.

**The fix, and what it does to this finding.** The socket is wrapped in a
counting adapter before the TLS handshake and the deadline credits any advance
in that count (ADR-0024). The wrapper itself does not move: only the
observation crosses the TLS layer, because the `LINGER`/`close_notify` ordering
and the 0.2.1 fixes for #308 and #311 sit in the wrapper. So **"at the I/O
layer" is now satisfied at the socket**, as this spike originally had it, and
the qualification above applies only to what the *wrapper's own polls* can
prove.

After the fix, on the same machine and client: 24 MiB delivered complete in
51.52 s at 477 KiB/s, **no deadline expiry**, with completed flushes still only
at t ≤ 26 ms and t ≥ 50 976 ms, and 381 socket-progress credits spread evenly
from t = 27 ms to t = 50 878 ms. 4 MiB at `write_idle = 2s`: complete in 8.56 s,
where the branch had cut at 2.54 s. #333's own case still cuts, and sooner than
#333 measured it: a client that takes nothing at all is cut at 3022 ms against
a 3 s bound, where #333 measured 6005 ms. Its overrun is in bytes, not in time
— 256,397 bytes the socket accepted before it stopped, one kernel send buffer
plus one 64 KiB rustls buffer plus the client's receive buffer.

**One caveat on generality, stated as an assumption rather than a fact.** Every
number here is one machine: Windows 11, loopback, `tokio-rustls` 0.26.6,
`rustls` 0.23.48, `hyper` 1.13.0. Platform buffer sizes change how large the
opening overrun is, not whether the deadline is ever cleared again — that
follows from the `tokio-rustls` flush contract, which is platform-independent.
No Linux or macOS run has been done.

**3. The feature flag is part of the finding.**
`AsyncReadExt` / `AsyncWriteExt` require tokio's `io-util` feature, which the crate
did not enable. It is added here. This is a feature on an approved dependency, not
a new dependency, but M01-02's ADR should record it.

**4. Small chunks are the interesting case.**
A wrapper that costs per call is invisible at 64 KiB and could matter at 1 KiB. The
production chunk size comes from the body adapters, not from this spike; if a future
profile shows per-call overhead on tiny chunks, the fallback is a single
`tokio::time::Sleep` arm in a `select!` around each operation, with the same
semantics.

## Consequences for implementation

- `proxy` reads and writes through these helpers; the body loop never owns a
  wall-clock deadline.
- `read_idle` expiry and `write_idle` expiry map to the same abort path as a
  mid-stream upstream failure (I8), because headers may already be sent.
- No new dependency; one tokio feature.

## Not answered here

- Behaviour on platforms where timer granularity is coarse. Tokio's timer wheel is
  sufficient for second-scale deadlines; precision is not part of the contract.
