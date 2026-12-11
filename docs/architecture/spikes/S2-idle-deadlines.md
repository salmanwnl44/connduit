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
