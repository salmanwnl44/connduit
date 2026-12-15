# ADR-0025: The response throughput floor is credited by the socket byte counter, not by a completed flush

**Status:** accepted
**Date:** 2026-12-13
**Issue:** #416 (this correction), #415 (the measurement), #407 and #414 (the floor)
**Supersedes:** [ADR-0023](0023-minimum-response-throughput.md), decision clause 2 and the matching Validation item, for 0.3.0 and later. Everything else ADR-0023 decided — the tumbling window, the fixed 10-second `W`, the exempt first window, the single global knob, `0` as the default, the `client_too_slow` outcome — stands unchanged.
**Relates to:** [ADR-0024](0024-socket-progress-clears-the-write-deadline.md) (the counter this adopts), #333 (the finding both corrections descend from), Spike S2 (`docs/architecture/spikes/S2-idle-deadlines.md`)

## Context

ADR-0023 decided the floor's measurement point in one line:

> 2. **Bytes are counted where they are flushed to the socket,** not where
>    plaintext is accepted by the TLS layer.

It took that point from #333, which had established the first half: above TLS a
`Ready(Ok(n))` from `poll_write` means `tokio-rustls` copied plaintext into its
own buffer, and the library documents that this "does not guarantee the final
data to be sent." A measurement taken there reports a stalled TLS client as
fast. The implementation followed the clause exactly: `RateMeter::wrote` parked
bytes and `RateMeter::flushed` moved them into the window.

**The clause is right about what a completed flush proves and wrong to assume
one arrives.** #415 measured the question ADR-0023 did not ask — whether a
flush ever completes while a response is streaming over TLS:

| | measured |
|---|---|
| client reading at 483 KiB/s, 24 MiB response | 15,063,727 bytes delivered in the first 30 s |
| completed flushes after t = 16 ms | **zero** |
| flush polls returning `Pending` | 46 of 46 |
| `poll_flush` polls / `poll_write` polls in 30 s | 58 / 702 |

Two mechanisms, recorded in full in ADR-0024 and the S2 spike: a flush
completes only when rustls' `sendable_tls` is empty, and hyper refills it from
the response body while `can_buffer_body()` holds, so it never empties; and
`Buffered::poll_flush` drains hyper's own `write_buf` through `poll_write`
first and returns `Pending` the moment a write does, so hyper often never
reaches the TLS flush at all.

So `RateMeter::flushed` would have credited **zero bytes for every window** of
exactly the transfer the floor exists to judge. With `min_response_rate` set,
that healthy client would have been cut at two windows — 20 s with the fixed
10 s `W` — and logged `client_too_slow`. ADR-0023's own first Validation item
is that a client at or above the floor is never cut, "the test that matters
most: a floor that cuts healthy slow clients is worse than no floor." The
shipped code would have failed it on every TLS response.

It did not reach an operator, because `min_response_rate` defaults to `0` and
off installs no meter. That is why this is a correction and not an advisory.

ADR-0024 answered the same measurement for `write_idle` by wrapping the
accepted socket in a counting adapter (`idle::CountingStream`) **before** the
TLS handshake and reading that count from above the TLS layer
(`idle::SocketProgress`). Its consequences section names this branch as
needing the same signal and leaves it to a follow-up issue, which is #416.

## Decision

**The floor's windows are credited with bytes the socket accepted, read from
the same `idle::SocketProgress` counter the write deadline reads. A completed
flush credits nothing.**

`RateMeter` holds a clone of the connection's counter and the total it last
credited. `RateMeter::observe`, which already runs after every write-path poll,
begins by adding the difference: one relaxed load and one wrapping subtraction,
from the task that writes the counter. `RateMeter::wrote` and
`RateMeter::flushed` are removed, so neither write-path arm in
`idle::IdleTimeoutStream` credits the meter directly any more.

The counter is passed to `IdleTimeoutStream::with_rate_floor` as an argument
rather than read back out of the stream, so a floor cannot be installed on a
stream that has no counter — a configuration in which every client is credited
zero bytes and cut.

Two properties of the counter the floor now inherits, stated here rather than
left to be discovered:

**The count is wire bytes, not body bytes.** Measured on the #415 harness:
25,191,513 socket-accepted bytes for 25,165,959 bytes of body, about 0.1%
above it, the difference being TLS record headers and MACs. A floor measured
on the counter is therefore marginally generous. 0.1% is far inside any rate
an operator would set, and `docs/operations/CONFIG_VALIDATION.md` says "bytes
on the wire" rather than implying body bytes.

**Socket acceptance is not delivery, and the first window absorbs the
difference.** A client that stops reading entirely still has one kernel send
buffer plus one 64 KiB rustls buffer accepted on its behalf — 256,397 bytes on
Windows loopback — before the counter stops advancing. That is a bounded,
one-off start-up overrun, and it lands in the response's exempt first window,
which ADR-0023 already granted for a different reason. Nothing carries forward
out of a window, so the overrun cannot be spent later, and because the grace
period is keyed on `RateMeter`'s response counter a keep-alive connection
cannot re-earn it per request without delivering anything.

## Consequences

- A healthy TLS client is no longer cut by a floor it is comfortably above,
  which is ADR-0023's first Validation item and the reason the feature exists.
- **The floor and `write_idle` now share one signal.** One counter per
  connection answers both "has this client taken anything?" and "has it taken
  enough?", so the two bounds cannot disagree about whether bytes moved. The
  threshold between them is unchanged: the earliest the floor can cut is still
  two windows, so a `write_idle` below twenty seconds still takes the
  attribution for a client that stops dead, and the shipped 30-second default
  is still above that threshold.
- The floor now works on a plaintext listener and a TLS listener through the
  same code path, as the deadline does.
- **A slightly generous floor.** 0.1% of TLS framing counts towards the
  client's requirement, and the start-up overrun is credited to the exempt
  window rather than to nobody. Both favour keeping a client; a floor's
  failure mode has to be chosen, and cutting a healthy client is the worse
  one.
- **The resolution is no longer one write buffer.** The old source left up to
  one buffer of written-but-unflushed bytes uncounted at a window boundary.
  The counter has no such lag: what the socket took is credited on the poll
  that took it.
- The cost is what ADR-0024 priced: one relaxed load per write-path poll, plus
  one subtraction, on a counter already being maintained. `0` still installs
  no meter, so the default is still untouched.
- `RateMeter` now shares state with a layer below TLS. It is one `Arc<AtomicU64>`
  read from the task that writes it, and the meter's own window state stays
  plain.

## Alternatives considered

**Keep crediting completed flushes, and accept the TLS behaviour.** It is what
ADR-0023 decided and what #414 shipped. Rejected on the measurement: the
signal is absent for the whole of a streaming TLS response, so the floor would
judge every TLS client by a number that is always zero. A control that is
wrong by default in its main case is worse than no control.

**Credit a completed flush *or* an advance in the counter.** Strictly more
signal, and harmless for the deadline, which only asks "did anything move?".
Rejected for a *rate*: a completed flush carries no byte count of its own, so
crediting it means re-adding the parked-plaintext bookkeeping (`wrote`) that
#333 showed does not mean delivery, and double-counting whatever the counter
has already credited. The counter is a superset in bytes; the flush adds only
ambiguity.

**Count body bytes in `MeteredResponse::poll_frame`.** Exact body bytes, no TLS
framing, and the simplest place to put a counter. Rejected because it measures
the wrong party: a frame leaving the body is a frame hyper *buffered*, not one
the client took, so a client that has stopped reading still shows bytes flowing
until every buffer between the upstream and the socket is full. That is the
#333 defect one layer further from the socket.

**Count plaintext the TLS layer accepted (`RateMeter::wrote` alone).** Rejected
by #333, measured: a client that stops reading clears a bound once per frame
the TLS buffer still has room for.

**Move `IdleTimeoutStream` below TLS so a ready write is a socket write.**
Rejected for the reason ADR-0024 gives: the wrapper owns the `LINGER`
read-drain after shutdown, and moving it under TLS reorders that against
`close_notify`, which is what #308 and #311 were fixed for.

## Validation

- A TLS-shaped stream whose `poll_flush` never completes, over a socket that
  keeps accepting, is **not** cut, across six windows. This is the test that
  distinguishes the two byte sources: with the credit back on a completed
  flush it fails in the first judged window with `minimum response
  throughput`. It is the floor's mirror of
  `idle::tests::a_tls_client_the_socket_is_draining_is_never_cut`.
- The same stream over a socket that accepts its 256,397-byte overrun and then
  nothing **is** cut, at two windows, with the overrun absorbed by the exempt
  first window.
- Over real TLS, a client that completes a handshake and reads nothing is cut
  at two windows while the TLS layer above the socket accepts more than two
  windows' worth of plaintext.
- ADR-0023's other Validation items keep passing unchanged, including the
  slow-but-steady client, the burst-then-stall client, the client the gateway
  owes nothing, and `0` installing no meter.
- On a real socket, with the floor at 100 KiB/s, `write_idle` at the shipped
  30 s, and a 24 MiB TLS response: a client reading at an effective 241 KiB/s
  is delivered **complete** — 25,165,824 bytes in 101.7 s, about ten judged
  windows, logged `forwarded`. A client that reads 2,391 bytes and then holds
  the connection open without reading is **cut at 20,021 ms and logged
  `client_too_slow`**, which is the two-window minimum, and is the floor
  beating a `write_idle` ten seconds further out. That run is evidence in the
  pull request, not a test.
- **What that run does and does not show.** It confirms the end-to-end
  behaviour on the new source, including that the floor and not the deadline
  takes a stopped client at the shipped default. It was **not** repeated
  against the old flush-credited source, so it is not a before/after: the
  before/after is the paused-time test above, and the case for the change
  rests on #415's recorded measurement and the `tokio-rustls` flush contract,
  which is platform-independent.
- **What the run does not measure.** `bytes_out` in that log line — 515,927
  for the cut client — is body bytes the gateway had pulled from the upstream
  and buffered across hyper, rustls and the kernel. It is an upper bound on
  the socket overrun, not the overrun itself; the 256,397-byte figure above is
  #415's, read off the socket counter directly. The two are different
  quantities and neither contradicts the other.
- The real-socket case stays uncovered by tests for the reason #415 gives:
  auto-advance jumps the paused clock whenever a backpressured write idles
  every task, and pacing a real socket needs wall-clock sleeping, which
  `AGENTS.md:230` forbids. The #415 harness re-run with `min_response_rate`
  set is evidence in the pull request, not a test.
