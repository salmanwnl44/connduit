# Mutation Passes

**Status:** Evidence
**Owner:** Maintainer
**Scope:** one section per pass, in date order. Appended to, not rewritten.

A mutation pass breaks each claim a module makes, one fault at a time, and asks
whether any test notices. It is the standard section 4 of
`docs/implementation/v0.3.0/WORK_BREAKDOWN.md` holds every work package to, and
`docs/engineering/TESTING_STRATEGY.md` section 10 carries the method and the
ways a run misleads.

This file is the record of the passes themselves: the fault, the test that
caught it, and what was done about the ones nothing caught. It exists so that
the next pass over the same module does not rediscover the same survivors, and
so that a survivor called unkillable can be argued with rather than taken on
trust.

A pass is evidence, not policy. Nothing here constrains a change; it records
what was true of a tree at a date.

---

## 2026-12-11 — `src/selection.rs` and `src/idle.rs` (v0.3.0, #401 / M06-02)

**Tree:** `f84992f` plus the tests this pass added. `main` moved to `2129c84`
while the pass ran; nothing in that merge touches either module, and the gates
were re-run on the rebased tree.

**Incomplete by design.** `src/throughput.rs` (M04-03, #414) had not landed, so
it is not covered; see [Remaining](#remaining-for-401).

Forty-one faults: eleven in `src/selection.rs`, thirty in `src/idle.rs`.
Twenty-five were caught, but only twenty-one by a test that failed and named
itself; the other four stopped the suite terminating at all, which is a
finding of its own and is written up below. Sixteen survived the whole suite.
**Ten of those sixteen were gaps** -- a claim with no test behind it -- and each
is closed by a test in this change, confirmed to fail with its fault
re-applied. The remaining six are argued, one by one, to be unkillable rather
than merely unkilled.

No defect was found. Every gap was a missing test, not wrong behaviour; a
defect would have been reported as its own issue rather than fixed inside a
verification pass.

### Method

Each fault is one hand-written edit, applied on its own to an otherwise clean
tree, followed by a test run and a revert. The faults are anchored on a claim
rather than on a token -- "the write arm takes no socket credit" is a single
match-arm edit that `cargo mutants` has no operator for -- and each is named so
that a later reader can re-apply it. The cost of hand-writing them is that the
set is not exhaustive the way a tool's is: it covers the claims listed below
and nothing else.

Two tiers, which is #349's lesson applied in the cheap direction:

1. `cargo test --all-features --lib` -- about 20 s a fault.
2. every fault that survived tier 1 is re-applied and run against the whole
   suite, `cargo test --all-features` -- about 160 s a fault.

**A survivor is only reported after tier 2.** #349's `validation.rs` campaign
over-reported survivors by 44% because four of its nine were killed by
integration tests that its `--lib --test config_tests` scope excluded. Nothing
below is called a survivor on the strength of a scoped run -- and it mattered
once here: I21 passed every unit test in `src/idle.rs` and was killed by
`a_flowing_response_outlives_read_idle` in `tests/idle_tests.rs`, which is the
only test that streams a body slower than the bound through the whole gateway.
A scoped run would have reported it as a gap and sent someone to write a test
that already exists.

Windows 11, `rustc 1.100.0`, `cargo 1.100.0`, `TMP=D:/tmp TEMP=D:/tmp`, from
the worktree root, against a green baseline on `f84992f`.

### `src/selection.rs` — eleven faults

Round-robin rotation across an upstream's targets. The unit tests in the module
caught eight of eleven. Of the three survivors, one was a gap -- the wrap the
module's own comment calls out -- and two are equivalent mutants.

| # | Claim | Fault | Caught by |
|---|---|---|---|
| S1 | rotation is even across targets | `index_for` returns `Some(0)` | `a_cursor_hands_out_consecutive_positions`, `every_target_is_visited_in_document_order`, `the_counter_wraps_without_leaving_the_rotation`, `two_upstreams_rotate_independently` |
| S2 | an empty target list has no position, rather than dividing by zero | `if len == 0` becomes `if false` | `a_rotation_of_nothing_has_no_position`, `an_upstream_with_no_targets_chooses_nothing` |
| S3 | the position is the counter's own place in the rotation, across the wrap | `counter % len` becomes `counter.wrapping_add(1) % len` | `a_cursor_hands_out_consecutive_positions`, `every_target_is_visited_in_document_order`, `the_counter_wraps_without_leaving_the_rotation`, `two_upstreams_rotate_independently` |
| S4 | every call takes the next position | `fetch_add(1)` becomes `fetch_add(0)` | `a_cursor_hands_out_consecutive_positions`, `every_target_is_visited_in_document_order`, `two_upstreams_rotate_independently` |
| S5 | the `AtomicUsize` wrap at 2^64 continues the rotation rather than failing | `fetch_add(1)` becomes `load` + `checked_add(1).expect(..)` + `store` | **survived** — gap |
| S6 | one cursor per upstream: one upstream's traffic must not advance another's | `cursors.get(&upstream.id)` becomes `cursors.values().next()` | `an_upstream_without_a_cursor_chooses_nothing`, `two_upstreams_rotate_independently` |
| S7 | an unknown upstream picks nothing, rather than pinning traffic to one target | a missing cursor returns `upstream.targets.first()` | `an_upstream_without_a_cursor_chooses_nothing` |
| S8 | `for_upstreams` builds a cursor for every upstream | `for_upstreams` takes only the first upstream | `two_upstreams_rotate_independently` |
| S9 | an empty target list chooses nothing | `cursor.next(len)?` becomes `cursor.next(len).unwrap_or(0)` | **survived** — equivalent |
| S10 | the rotation length is the upstream's target count | `cursor.next(upstream.targets.len())` becomes `cursor.next(1)` | `every_target_is_visited_in_document_order`, `two_upstreams_rotate_independently` |
| S11 | the counter's ordering is a contention choice, not a correctness one | `Ordering::Relaxed` becomes `Ordering::SeqCst` | **survived** — equivalent |

A single-target upstream (S1, S10) and concurrent requests to one upstream are
also covered by `tests/selection_tests.rs` through the whole gateway; every
fault above was killed by the unit tests first, so the integration tests are
not named.

### `src/idle.rs` — thirty faults

Read and write deadlines, the gate that suspends the read deadline while the
gateway rather than the client is the one keeping the connection, the socket
counter that reports progress from under TLS, the idle bound on an upstream
body, and the linger on shutdown. Thirteen of thirty were caught by a named
test, four only by a run that would not finish, and thirteen survived: nine
gaps, closed here, and four that no test can kill.

| # | Claim | Fault | Caught by |
|---|---|---|---|
| I1 | CountingStream counts the bytes the socket accepted, not those offered | `accepted(*written)` becomes `accepted(buffer.len())` in `poll_write` | **survived** -- gap |
| I2 | a write the socket refused counts nothing | `poll_write` counts unconditionally, `Pending` included | `the_counting_stream_counts_only_accepted_bytes` |
| I3 | a vectored write counts what the socket accepted (the TLS path) | `poll_write_vectored` counts nothing | **survived** -- gap |
| I4 | #387's load-bearing proof: the socket count crossing TLS clears the deadline | the whole credit block in `write_is_idle` is deleted | `a_socket_that_stops_accepting_is_cut_one_period_later`, `a_tls_client_the_socket_is_draining_is_never_cut` |
| I5 | the after_write (flush/shutdown) pending arm credits socket progress | `after_write`: `write_is_idle(cx)` becomes `write.expired(cx)` | `a_socket_that_stops_accepting_is_cut_one_period_later`, `a_tls_client_the_socket_is_draining_is_never_cut` |
| I6 | the after_buffered_write (write) pending arm credits socket progress | `after_buffered_write`: `write_is_idle(cx)` becomes `write.expired(cx)` | **survived** -- gap |
| I7 | a completed flush clears the write deadline | `after_write` no longer calls `write.clear()` on `Ready` | `a_client_that_keeps_draining_is_never_cut` |
| I8 | #333: a buffered write is not progress and must not clear the deadline | `after_buffered_write` calls `write.clear()` on `Ready` (the #333 defect) | the suite does not terminate (and see below) |
| I9 | watching_socket starts from the count at the handshake, not from zero | `watching_socket`: `observed: progress.count()` becomes `observed: 0` | **survived** -- unkillable |
| I10 | watching_socket installs the counter | `watching_socket` leaves `self.socket` as `None` | `a_socket_that_stops_accepting_is_cut_one_period_later`, `a_tls_client_the_socket_is_draining_is_never_cut` |
| I11 | watching_socket is opt-in (expected equivalent mutant: a counter nothing feeds) | `new` installs a `SocketWatch` of its own | **survived** -- unkillable |
| I12 | read_idle and write_idle are independent fields | `new` swaps the `read_idle` and `write_idle` timers | `a_body_nobody_has_asked_for_does_not_run_the_read_deadline`, `a_pending_read_survives_while_writes_make_progress`, `a_socket_that_stops_accepting_is_cut_one_period_later`, `a_stalled_read_aborts_at_the_deadline`, `a_stalled_write_aborts_at_the_deadline`, `a_watched_write_the_socket_never_takes_is_cut_after_one_period`, `a_write_the_socket_never_takes_is_cut_after_one_period`, `an_unfinished_request_body_keeps_the_read_deadline`, `the_read_deadline_is_suspended_while_the_upstream_is_awaited` |
| I13 | bytes written to the client are activity for the pending read | `poll_write` no longer calls `read.touch()` | `a_pending_read_survives_while_writes_make_progress` |
| I14 | only a write that moved bytes is activity (expected equivalent mutant) | `if written > 0` becomes `if matches!(result, Ready(Ok(_)))` | **survived** -- unkillable |
| I15 | a suspended read deadline restarts from zero when it resumes | the suspended read arm no longer calls `read.clear()` | **survived** -- gap |
| I16 | the gate suspends once the request body is done | `is_suspended` drops the `body_done` term | `polling_a_request_body_starts_the_read_deadline` |
| I17 | between requests the pending read is the keep-alive wait and is bounded | `is_suspended` drops the `in_flight` term | the suite does not terminate |
| I18 | activity during a wait restarts the bound | `IdleTimer::touch` becomes a no-op | `a_pending_read_survives_while_writes_make_progress`, `a_socket_that_stops_accepting_is_cut_one_period_later`, `a_tls_client_the_socket_is_draining_is_never_cut` |
| I19 | activity outside a wait does not start one (an operation gets its whole bound) | `IdleTimer::touch` drops its `waiting_since.is_some()` guard | **survived** -- gap |
| I20 | due() saturates far in the future instead of overflowing | `due` becomes `start + idle` | **survived** -- gap |
| I21 | IdleStream bounds the gap between items, not the whole body | `IdleStream` no longer clears its timer on an item | `a_flowing_response_outlives_read_idle` |
| I22 | IdleStream ends after an error or the end of the body | `IdleStream` never sets `finished` | **survived** -- gap |
| I23 | a stalled upstream body fails at read_idle | `IdleStream` never reports its timer as expired | the suite does not terminate |
| I24 | a closing connection lingers for LINGER and no longer | the linger sleeps for `LINGER * 2` | `shutdown_is_bounded_against_a_client_that_keeps_sending`, `shutdown_stops_lingering_at_the_bound` |
| I25 | the linger is bounded even while inbound bytes keep arriving | the linger loop stops polling its deadline while bytes arrive | **survived** -- gap |
| I26 | a second shutdown returns at once | `poll_shutdown` leaves `Closing::Open` instead of `Done` | `shutdown_lingers_only_once` |
| I27 | the gate is armed before the poll that can wake the connection task | `GatedBody` arms the gate after the poll instead of before | **survived** -- unkillable |
| I28 | between frames the client owes nothing it has been asked for | a received frame no longer clears `body_awaited` | **survived** -- gap |
| I29 | a dropped request body ends the wait for it | `GatedBody::drop` no longer finishes the body | `polling_a_request_body_starts_the_read_deadline` |
| I30 | the gate stays suspended until the response body is gone | `GatedResponse::drop` no longer ends the exchange | the suite does not terminate |

### The gaps, and the tests that close them

**I6 -- the write arm took no socket credit.** `write_is_idle` is reached from
two places: `after_write`, for a flush or a shutdown, and
`after_buffered_write`, for a write. Removing the credit from `after_write`
alone is caught at once, by both of the tests #387 named. Removing it from
`after_buffered_write` alone **passed the whole suite**.

That asymmetry is the defect #387 fixed, in miniature. #415 measured the expiry
firing in `after_buffered_write` on a pending *write* -- 702 polls of
`poll_write` against 58 of `poll_flush` in the 30 s before the cut -- so the
arm the suite did not hold is the arm that fires in production. A client the
socket was draining would have been cut at `write_idle` again with every
existing test still green.

Closed by `a_pending_write_takes_credit_for_bytes_the_socket_accepted` and
`a_pending_write_the_socket_stops_taking_is_cut_one_period_later`, which pin
that arm in both directions the way #387's pair pins the flush arm. Their
writer returns `Pending` from `poll_write` having just moved bytes onto the
socket, which is what `tokio-rustls` does when its plaintext buffer is full:
`Stream::poll_write` returns `Pending` exactly when the rustls writer accepted
nothing, whatever `write_io` pushed out first.

**I3 -- a vectored write counted nothing.** `CountingStream` counts in
`poll_write` and in `poll_write_vectored`, and reports the socket's own
`is_write_vectored`. On a `TcpStream` that is `true`, and rustls writes a
record as several slices, so over TLS **every counted byte goes through the
vectored path**. Deleting that arm's credit passed the whole suite: the counter
would have stayed at zero for the configuration the gateway runs, leaving the
write deadline with no signal at all mid-response -- #415 again, by a different
route. Closed by `the_counting_stream_counts_an_accepted_vectored_write`.

**I1 -- the counter added what was offered, not what moved.** With
`accepted(buffer.len())` in place of `accepted(*written)`, nothing failed. For
the deadline the difference is small, since it only asks whether the count
changed. For the response-throughput floor it is not: ADR-0024 commits #414 to
this counter as its per-window byte source, and a floor computed from offered
bytes is a floor on nothing. Closed by
`the_counting_stream_counts_a_partly_accepted_write`.

**I15 -- a resumed read deadline kept its old start.** The suspended arm of
`poll_read` clears the read timer, so when the gate reopens the client gets a
whole `read_idle` from then. Deleting that `clear` passed the whole suite,
because every existing suspension test suspends a deadline that was never
armed: `request_started` runs before the first read in each of them, so
`waiting_since` is `None` and the `clear` is a no-op. The sequence that shows
it is an upload that *was* being awaited, then the body ending, then the
keep-alive wait -- which with the `clear` gone is cut immediately, because its
start is however long ago the upload stopped. Closed by
`a_resumed_read_deadline_starts_from_the_resume`.

**I19 -- activity could arm a wait that had not started.** `IdleTimer::touch`
moves the start of a wait that is already in progress, and does nothing
otherwise. Dropping that guard passed the whole suite, and what it costs is a
deadline measured from the wrong moment: a write credits the *read* timer, so a
response written at `t` would arm the read bound at `t`, and a keep-alive read
beginning at `t + 0.75 * read_idle` would be cut a quarter of a period later
instead of a whole one. This is the read-side twin of #197, which was the same
mistake in the other direction (the deadline ran from the last successful
write, so a prompt write failed). Closed by
`a_read_that_starts_after_a_write_gets_its_whole_bound`.

**I28 -- the read deadline could run between frames.** `GatedBody` arms the
gate before each poll of the inner body and disarms it on the frame that
answers that poll, because the deadline is a bound on *what the gateway is
waiting for*, not on how long an upload takes. Removing the disarm passed the
whole suite. The client that pays is one that has already sent its frame and
is waiting on a gateway busy forwarding it: an upstream applying backpressure
for longer than `read_idle` is enough, and the client is cut for owing nothing.
`an_unfinished_request_body_keeps_the_read_deadline` covers the other
direction, the deadline that *must* run, which is the direction a reviewer
reaches for first. Closed by
`a_frame_that_arrived_suspends_the_read_deadline_again`.

**I25 -- the linger could be held open by the client it protects.** The linger
loop discards whatever a closing client is still sending, and it polls its
deadline in both arms: the one that got bytes and the one that got `Pending`.
Dropping the poll from the arm that got bytes passed the whole suite, including
`shutdown_is_bounded_against_a_client_that_keeps_sending`, which promises
exactly this property in its name. That test's client writes once every 10 ms,
so all but one of its reads return `Pending` -- and `Pending` is the arm whose
deadline poll the fault leaves alone. A client that keeps the socket full
instead of sending in sips never reaches that arm, and with the fault in place
holds `poll_shutdown` inside its own loop, spinning a core for as long as it
likes: one connection, unbounded. The code is right and has a comment saying
why; nothing held it. Closed by
`the_linger_ends_at_its_bound_without_draining_the_client`, which counts the
reads and asserts the loop stops at the deadline rather than draining 1000
waiting frames.

The test has to pause the flood once. A client that never pauses spins the loop
under paused time whatever the code does, because the clock cannot advance
while a task is runnable -- so the one shape that cannot be tested here is the
one the fault is worst for. The test covers the deadline check itself, which is
what the fault removes.

**I22 -- a body that ended could be polled again.** `IdleStream` sets
`finished` in two places: when its timer expires, and when the inner stream
returns `None` or an error.
`a_stalled_upstream_stream_fails_at_the_idle_bound_then_ends` pins the first --
it asserts the stream is fused after the stall -- and
**nothing covered the second**, which is the arm every successful response goes
through. Replacing it with `finished = false` passed the whole suite, and what
it costs is a poll of an upstream body after that body has returned `None`,
which `Stream` says a caller must not do. Closed by
`an_ended_upstream_stream_is_not_polled_again`, which counts the inner polls.
The error arm shares the line, and the expiry path already covers a stream that
ends badly.

**I20 -- `due` could overflow instead of saturating.** `due` is
`start.checked_add(idle)` with a 30-year fallback, which is the same choice
`tokio::time::sleep` makes for the same reason. Replacing it with `start + idle`
passed the whole suite, because no test uses a bound large enough to overflow
an `Instant`. The timer resets its sleep from `due` on every poll, so the panic
would abort the connection task rather than one request. Closed by
`a_bound_no_instant_can_hold_does_not_overflow`, which is cheap: a
`Duration::MAX` bound and one poll.

**S5 -- the 2^64 wrap.** `index_for` was split out of `Cursor::next` so the
wrap could be tested, and at that level it is. The cursor itself was not:
replacing `fetch_add` with a `checked_add().expect()` -- a guard that panics at
the boundary instead of wrapping -- passed the whole suite. Closed by
`a_cursor_at_the_wrap_keeps_rotating`, which seeds the counter next to the
boundary, since no test can drive one 2^64 steps.

### #387's "load-bearing" claim, checked rather than trusted

#387 said of `a_tls_client_the_socket_is_draining_is_never_cut`:
"**Load-bearing**: with the credit removed from `write_is_idle` it fails on the
second round with `write idle timeout`". Of
`a_socket_that_stops_accepting_is_cut_one_period_later` it said that with the
credit removed "it cuts at `WRITE` instead, so this test pins the credit in
both directions".

Deleting the credit block from `write_is_idle` (fault I4) failed **exactly
those two tests and no others**, at tier 1, in 13 s. The claim holds as
written, and two further faults land on the same pair and nothing else:
removing the credit from the `after_write` arm (I5) and making
`watching_socket` a no-op (I10). Those two tests carry the socket-credit
mechanism between them.

What the claim does not say, and what a reader could fairly take it to mean, is
that the credit is held *wherever it is applied*. It was not: the
`after_buffered_write` arm had nothing on it (I6, above). With the two tests
this pass adds, re-applying I4 now fails four tests rather than two, and the
second arm is covered as well as the first.

### Each new test, against the fault it exists for

A test added by a mutation pass is worth nothing unless the fault that
motivated it fails it. Each row was confirmed by re-applying the fault with the
new test in place and running tier 1.

| Test | Fault re-applied | Without it |
|---|---|---|
| `a_pending_write_takes_credit_for_bytes_the_socket_accepted` | I6 | cut on the second round, `write idle timeout` |
| `a_pending_write_the_socket_stops_taking_is_cut_one_period_later` | I6 | cut at `WRITE` instead of `WRITE * 2` |
| `the_counting_stream_counts_an_accepted_vectored_write` | I3 | the counter stays at 0 |
| `the_counting_stream_counts_a_partly_accepted_write` | I1 | the counter reads 4 for 2 bytes moved |
| `a_resumed_read_deadline_starts_from_the_resume` | I15 | the keep-alive wait is cut at once |
| `a_read_that_starts_after_a_write_gets_its_whole_bound` | I19 | cut after a quarter of the bound |
| `an_ended_upstream_stream_is_not_polled_again` | I22 | the ended inner stream is polled a third time |
| `the_linger_ends_at_its_bound_without_draining_the_client` | I25 | the loop drains 1000 more frames past the bound |
| `a_frame_that_arrived_suspends_the_read_deadline_again` | I28 | the parked read is cut while nobody is waiting on it |
| `a_bound_no_instant_can_hold_does_not_overflow` | I20 | panics in `due` |
| `a_cursor_at_the_wrap_keeps_rotating` | S5 | panics at the boundary |

### The six survivors no test can kill

**S9 -- `cursor.next(len)?` to `.unwrap_or(0)`.** `next` returns `None` only
when `len` is zero, and `len` is zero only when the target list is empty, in
which case `targets.get(0)` is `None` too. The two spellings return the same
value for every input. Unkillable in principle, in #349's sense.

**S11 -- `Relaxed` to `SeqCst`.** A stronger ordering on a counter nothing
publishes through changes what it costs, not what it says. The module documents
the choice as a contention trade-off; only a benchmark could see it.

**I9 -- `observed: progress.count()` to `observed: 0`.** This one looks like a
real claim: handshake bytes must not be credited to the response, and the
source argues it. It is nevertheless unobservable, for a reason worth writing
down. The first comparison against `observed` happens on the first pending
write-side poll, and `IdleTimer::touch` only moves a wait that has already
started, so the spurious credit lands before the deadline is armed and does
nothing. The line is correct and documents intent; it protects nothing a test
can see **while `touch` keeps its guard**. I19 is the fault that removes that
guard, which is what would make this line load-bearing.

**I11 -- `new` installs a `SocketWatch` of its own.** This is the opt-in claim:
`IdleTimeoutStream::new` without `watching_socket` must behave as it did before
ADR-0024. Giving `new` its own `SocketProgress` is not a behaviour change,
because nothing writes to that counter: no `CountingStream` holds a clone of
it, the count never moves off `observed`, no credit is ever taken, and
`write_is_idle` falls through to `write.expired(cx)` exactly as the `None` arm
does. Byte-identical for every input, so unkillable in principle -- and the
opt-in property is really held by I10, which is caught.

**I27 -- arming the gate after the poll instead of before.** A race, not a
sequence: see [what this pass does not cover](#what-this-pass-does-not-cover).

**I14 -- `if written > 0` to `if matches!(result, Ready(Ok(_)))`.** The only
input that tells the two apart is a write of zero bytes, and nothing above this
layer issues one: hyper does not, and `tokio-rustls` returns `Ready(Ok(0))`
only for an empty plaintext buffer. Unkillable for want of an input rather than
in principle. The guard is a cheap insurance against a signal that would
otherwise be free.

### Four faults are caught by a test that never finishes

I8, I17, I23 and I30 each stop a deadline reaching the operation it bounds, and
the test that holds each one waits for the cut that no longer comes. None of
the four fails.

One spins. `write_until_cut` polls until the deadline fires, and under paused
time that loop runs as fast as the scheduler allows: the first run of this pass
spent 3423 seconds on I8 before it was killed by hand, where a clean run of the
same tests takes about 20, and the orphaned test binary went on spinning after
its `cargo test` was gone.

The other three park for ever, which is the quieter and worse version: the
awaited operation is `Pending`, no timer is left for auto-advance to jump to,
so the paused clock cannot move and the task is never woken again. No CPU, no
output, no end.

Every one of the four is a claim this module exists for -- #333's stalled
client, a stalled read, a stalled upstream body, and the keep-alive wait that
begins when a response is dropped -- so the deadlines the suite reports on
least clearly are the ones it was written for.

The claims are held, in the sense that the suite cannot pass with any of the
four faults in place. But the signal is a hung CI job rather than a red test,
and a job that never ends is the one outcome nobody reads -- least of all under
a usage limit or a CI timeout, where it comes back as "the run was cut off"
rather than "the deadline broke".

`write_until_cut` is bounded at 1000 rounds in this change, so the #333
regression fails with its own message instead of hanging. No assertion changed:
a bound on a loop expected to end in two or three rounds cannot weaken the
test. Re-applying I8 with the bound in place ends in **7.8 seconds** with three
named failures -- `a_write_the_socket_never_takes_is_cut_after_one_period`,
`a_watched_write_the_socket_never_takes_is_cut_after_one_period` and
`a_socket_that_stops_accepting_is_cut_one_period_later` -- against the 3423
seconds of spinning before it.

The parked case is the same shape in six "must be cut" tests, which await
the operation directly while their "must keep waiting" counterparts wrap it in
`tokio::time::timeout`; making that consistent is a larger edit to existing
tests than a verification pass should carry, so it is filed as #428
rather than done here, with the three faults named so the fix can be checked
against them.

### What this pass does not cover

**The real-socket case.** Paused time cannot reproduce it -- auto-advance jumps
the clock exactly when a backpressured write idles every task -- and pacing a
real socket needs wall-clock sleeping, which `AGENTS.md` section 8 forbids.
#387 says the same of its own evidence, and #415 is where the measurement
lives. The mocks here stand in for the *shape* of the TLS pipeline, so a fault
that only a real socket would catch is not in this set.

**Cross-thread ordering.** `GatedBody` arms the gate before the poll that can
wake the connection task on another thread (I27). Moving it after the poll is a
race, not a sequence: a single-threaded test cannot see it and a multi-threaded
one would see it only sometimes.

**Mechanical mutants.** A `cargo mutants` run over the same two files would
also try the faults no claim names -- a wrong `with_capacity`, an inverted
comparison in a line that only logs -- and its survivors would need the same
triage. It has not been run here; see Remaining.

### Remaining for #401

- **`src/throughput.rs` (M04-03, #414)** has not been passed. The fault named
  in ADR-0024's consequences and in #416 is now fixed and covered: the floor's
  byte source is the socket counter, because `RateMeter::flushed` would have
  counted zero bytes for every window of the transfer #415 measured, and
  `a_tls_client_the_socket_is_draining_is_never_cut` fails with that source
  restored (#416, ADR-0025). A pass over the module should still check the
  first-window grace, the per-response generation that grants it, and the
  wire-versus-body difference ADR-0025 records.
- **A `cargo mutants` sweep** over `src/selection.rs` and `src/idle.rs`, for
  the mechanical faults a hand-written set does not enumerate. Both drives on
  the machine this pass ran on were at 91% full, so point `TMP`/`TEMP` at
  whichever has room and check the log for all four failure faces section 10
  of the testing strategy lists before believing a survivor count.
- **`src/forwarding.rs`, `src/lib.rs` and `src/telemetry/access.rs`** took
  further 0.3.0 behaviour while this pass was running: per-target upstream
  clients and the chosen target in the access event, merged as #424. They are
  in M06-02's scope and are not passed here. The selection-adjacent claim to
  start with is the one this pass could not reach from `src/selection.rs`
  alone: that a target's identity travels with the client that serves it.
- **The "must be cut" tests** in `src/idle.rs` have no outer bound, so a broken
  deadline hangs the suite instead of failing it. `write_until_cut` is bounded
  here; the rest are #428.
- **The four faults caught only by a hang** (I8, I17, I23, I30) are each worth
  re-running once #428 is done, as the check that the fix works.
- **The disk-space acceptance item** on #401 is not met in its own terms. This
  pass's logs are clean of `os error 112`, `invalid metadata` and `exit code
  110x` other than the 1104 face described in section 10, but no `cargo
  mutants` run was attempted, which is what that item is about.
