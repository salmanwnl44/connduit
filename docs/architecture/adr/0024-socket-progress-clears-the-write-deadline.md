# ADR-0024: A socket byte counter, read across the TLS layer, clears the write deadline

**Status:** accepted
**Date:** 2026-12-11
**Issue:** #415 (the measurement), #387 (the pull request this corrects), #333 (the finding #387 acted on)
**Relates to:** ADR-0010 (own HTTP/1 connection loop), ADR-0019 (TLS stack), ADR-0023 (the response throughput floor shares this measurement point), Spike S2 (`docs/architecture/spikes/S2-idle-deadlines.md`)

## Context

`write_idle` bounds how long the gateway will wait for a client to take bytes.
The wrapper that enforces it, `idle::IdleTimeoutStream`, sits **above** the TLS
layer, between it and hyper.

#333 found that a `Ready(Ok(n))` return from `poll_write` is not progress
there: `tokio-rustls` returns it once it has copied plaintext into its own
64 KiB buffer, and documents that "it does not guarantee the final data to be
sent. To be cautious, you must manually call `flush`." A client that had
stopped reading could therefore clear the deadline once per buffered frame,
measured at 6005 ms against a 3 s bound. #387 answered it by crediting only a
**completed flush**, on the reasoning that `Stream::poll_flush` drives
`write_io`, which returns `Pending` on `WouldBlock` from the socket.

That reasoning is correct about what a completed flush proves. #415 asked the
next question — whether a flush ever completes for a client that is slow but
healthy — and measured it. The answer is no, and the consequence was a
default-on regression:

| | #387's branch | `origin/main` |
|---|---|---|
| client reading at 483 KiB/s, `write_idle = 30s` (the default) | **cut at 30.03 s** after 15,063,727 of 25,165,824 bytes | completed 24 MiB in 50.90 s |
| completed flushes after t = 16 ms | **zero** | zero until the body was exhausted |
| `poll_flush` polls / `poll_write` polls in 30 s | 58 / 702 | — |
| deadline expiry | 1, at t = 30 028 ms, in `after_buffered_write` on a pending **write** | none |

Two mechanisms combine, and the second is sharper than #415 predicted:

1. A flush completes only when rustls' `sendable_tls` is empty, and hyper
   refills it from the response body while `can_buffer_body()` holds, so it
   never empties. 46 of 46 flush polls returned `Pending`.
2. `Buffered::poll_flush` drains hyper's own `write_buf` through `poll_write`
   first and returns `Pending` the moment a write does. So hyper often never
   reaches the TLS flush at all — hence 58 flush polls against 702 write
   polls.

After the response head, therefore, **no poll on that stream can clear the
deadline**. It is armed at the first pending write and runs unopposed to
expiry. That makes the failure broader than "slow clients are at risk": every
TLS response taking longer than `write_idle` to deliver is cut, at any client
rate below the gateway's production rate. With the shipping default, any TLS
download over ~30 seconds.

A plaintext control completed on both branches, with 27–28 completed flushes
spread through the transfer: over a plain socket a ready write means the kernel
took the bytes, `write_buf` empties, and the socket's own no-op flush
completes. The HTTP machinery is not at fault; the TLS flush contract is.

## Decision

**The accepted socket is wrapped in a counting adapter (`idle::CountingStream`)
before the TLS handshake, and the write deadline above TLS is cleared by any
advance in that count since it last looked.**

The counter is an `Arc<AtomicU64>` (`idle::SocketProgress`) shared by the two
layers. The adapter adds what the socket's `poll_write` and
`poll_write_vectored` return; the deadline reads it wherever it would otherwise
arm or fire — on a pending write, a pending flush, and a pending shutdown.

Three things this decision deliberately does **not** do.

**It does not move `IdleTimeoutStream` below TLS.** #387 was right to reject
that in favour of crediting flushes: the `LINGER` and `close_notify` ordering
and the 0.2.1 fixes for #308 and #311 are all in that blast radius. Only an
*observation* crosses the layer; the wrapper does not move, the handshake path
does not change, and the `ReadIdleGate` suspension rules do not change.

**It does not claim that socket acceptance is delivery.** `TcpStream::poll_write`
returning `Ready(Ok(n))` means the operating system took `n` bytes into the
send buffer. A client that stops reading entirely therefore absorbs one kernel
send buffer plus one 64 KiB rustls buffer before the counter stops advancing,
and is cut one period after that. That is a **bounded, one-off start-up
overrun**, fixed by the platform's buffer sizes — not the per-frame credit #333
measured, which grew with every frame the TLS buffer still had room for. #333
stays fixed; this does not reopen it.

**It does not credit a completed flush any less.** A completed flush still
clears the deadline. It is a correct signal that is simply absent mid-response
over TLS; it is the only signal on the plaintext path and at the end of every
response.

The plaintext path is wrapped on the same terms, for one code path rather than
two. There the count is exactly what Spike S2 measured and called progress
before TLS existed in the gateway, so nothing about plaintext behaviour is
weakened — and the measurement noted in passing that a plaintext client under
roughly 16 KiB/s would otherwise start to be exposed to the 30 s default too.

## Consequences

- `write_idle` once again bounds *a client that has stopped taking bytes*,
  which is what `HTTP_CONTRACT.md` asks of it, rather than bounding the
  duration of a TLS response.
- "At the I/O layer" is now satisfied **at the socket**, not at the TLS layer's
  boundary with it. Spike S2's qualification of its own finding is superseded
  in that respect and records both states.
- A client that takes nothing gets one bounded overrun before the cut: on
  Windows loopback, one send buffer plus 64 KiB. Operators sizing `write_idle`
  should read it as "one period after the socket stops accepting", not "one
  period after the last byte the client read".
- **The signal is cheap but not free.** One relaxed atomic add per socket write
  and one relaxed load per pending write-side poll, on a counter that is read
  from the same task that writes it.
- **The throughput floor (#407, ADR-0023, PR #414) must use the same signal.**
  `RateMeter::flushed` would have counted zero bytes for every window of a
  transfer that delivered 15 MB, so with `min_response_rate` set a healthy TLS
  client would be cut at two windows. That branch is not edited here; a
  follow-up issue carries it.
- The adapter is one more layer in the per-connection stack. It is a
  pass-through for reads, flush, shutdown, and vectored-write capability, so it
  neither buffers nor changes what rustls sees.

## Alternatives considered

**Revert to crediting a ready write (`origin/main`'s behaviour).** It is what
survives the measured download, and it is why `main` completed at 50.90 s.
Rejected: it is exactly the defect #333 measured, and the credit it gives grows
with the TLS buffer rather than being bounded by it.

**Credit partial drain of `sendable_tls`.** The same fact observed one layer
up, and arguably the most precise signal: it distinguishes "the socket took
bytes" from "the queue is shrinking". Rejected: it needs rustls connection
state that `tokio-rustls` does not expose, so it would mean either a fork or
reaching around the TLS wrapper, and it buys nothing the socket counter does
not already give for the cases that matter.

**Move `IdleTimeoutStream` below TLS, so a ready write is a socket write.**
The structurally cleanest answer, and it needs no counter. Rejected for the
reason #387 gave: the deadline wrapper also owns the `LINGER` read-drain after
shutdown, and moving it under the TLS layer reorders that against
`close_notify`, which is what #308 and #311 were fixed for. A counter crossing
the layer is a far smaller change than the layering it replaces.

**Bound the response as a whole instead, and drop the idle semantics.** A
total deadline would cut the measured client too, just more honestly.
Rejected: `HTTP_CONTRACT.md` specifies an idle bound, and a total bound on a
streaming proxy is a different product decision, not a bug fix.

## Stated assumption, not a verified fact

The measurement is one machine: Windows 11, loopback, `tokio-rustls` 0.26.6,
`rustls` 0.23.48 (aws-lc-rs), `hyper` 1.13.0. It is assumed to generalise
because platform socket buffer sizes change **how long the opening grace period
lasts**, not whether the deadline is ever cleared again — the latter follows
from the `tokio-rustls` flush contract, which is platform-independent. That is
an argument, not a Linux run. It is recorded here so a future Linux or macOS
measurement that disagrees is understood to contradict a stated assumption
rather than an unexamined one.
