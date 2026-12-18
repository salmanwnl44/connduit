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

> **Resolved 2026-12-16 (#428).** None of the four hangs any more: each
> now fails with a named assertion, measured at the end of this section.
> What follows records the pass as it ran.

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

#### How it was fixed, and what the faults cost now

**Resolved 2026-12-16 (#428).** Every awaited operation in `src/idle.rs`'s
tests that a deadline is supposed to cut now goes through `must_not_park`,
which wraps it in a `tokio::time::timeout` of four periods. That keeps a timer
pending, so auto-advance still has something to jump to, and turns "the
deadline never fired" from a hang into a failure that says so. No assertion
changed: the call sites keep their own `expect_err` and elapsed checks, and a
bound four times the deadline under test cannot cut a correct one short.

Re-applying each fault against the fixed suite:

| Fault | In this pass | With the bound in place |
| --- | --- | --- |
| I8 | 3423 s, killed by hand | FAILED, 3 named tests, 0.03 s |
| I17 | parked for ever | FAILED, 6 named tests, 0.00 s |
| I23 | parked for ever | FAILED, 1 named test, 0.01 s |
| I30 | parked for ever | FAILED, 1 named test, 0.00 s |

A clean run is 34 passed, 0 failed.

Two corrections to what this section says above.

**The count was six; it is eleven.** Eleven awaited operations across eleven
tests had the bare shape, not the six listed in #428. The five the issue did
not name are `a_pending_read_survives_while_writes_make_progress`,
`the_read_deadline_is_suspended_while_the_upstream_is_awaited`,
`a_body_nobody_has_asked_for_does_not_run_the_read_deadline`,
`a_stalled_upstream_stream_fails_at_the_idle_bound_then_ends` and
`the_gate_stays_suspended_until_the_response_body_is_dropped`. The last two are
the tests that hold I23 and I30, so a fix limited to the six named would have
left two of the four faults still hanging.

**I30 belongs with the other three.** This section names four faults, and #428
named three of them in its acceptance, leaving I30 out. Its test is in the
eleven and it is verified above.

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

---

## 2026-12-15 — `src/throughput.rs`, `src/forwarding.rs`, `src/lib.rs`, `src/telemetry/access.rs`, `Chosen::failover`, and a `cargo mutants` sweep (v0.3.0, #401 / M06-02)

**Tree:** the faults were run on 2026-12-13 against `1f9db54`, the tip of
`fix/floor-credits-socket-bytes`, which was #416 and ADR-0025 and had not yet
merged. That branch was the base rather than `main` because it changes the byte
source of the module this pass covers most heavily, and passing
`src/throughput.rs` as it stood would have been a pass over code that was
already superseded. It merged as `11ca2fe` on 2026-12-14; the tests, the
verification runs and the sweep are against that. Baseline on `1f9db54`:
**550 tests, 44 suites, 0 failed**. With this change: **568 tests, 44 suites,
0 failed**.

This is the second half of #401. The first pass (2026-12-11, #427) covered
`src/selection.rs` and `src/idle.rs` and left six items in its "Remaining for
#401"; this closes four of them -- the `src/throughput.rs` pass, the
`src/forwarding.rs`/`src/lib.rs`/`src/telemetry/access.rs` pass, the
`cargo mutants` sweep, and the disk-space acceptance item the sweep is about --
and carries the two that belong to #428. What is covered here:

- `src/throughput.rs` (M04-03, #414), with the floor's byte source as #416 and
  ADR-0025 leave it;
- the throughput seam inside `src/idle.rs` -- `too_slow` and
  `with_rate_floor`, which arrived with #414 and so were not in the first
  pass's thirty faults;
- `src/forwarding.rs`, `src/lib.rs` and `src/telemetry/access.rs`, which took
  per-target upstream clients and the chosen target in the access event from
  #424 while the first pass was running;
- `Chosen::failover` (#413, ADR-0022), which had no register row at all;
- a `cargo mutants` sweep over `src/selection.rs` and `src/idle.rs`, which is
  what #401's disk-space acceptance item is about.

**105 hand-written faults, and 89 of the sweep's 178.** Of the hand-written
set, 75 were caught, 29 survived, and 1 was detected only by a run that never
finished; the sweep added 13 survivors, which are two findings rather than
thirteen. Every survivor in this section is either killed by a test this change
adds, argued in place with the reason nothing can observe it, or filed.

No defect was found. Every gap was a missing test, not wrong behaviour.

### Method

Two tiers, as the first pass, and for the reason #401 states in its own words:
#349's `validation.rs` campaign over-reported survivors by 44% because its
scope excluded the integration tests that killed four of its nine. The tiering
here is built so that scope can never do that:

1. `cargo test --all-features --lib` -- about 45 s a fault. Used only for
   faults in a module that carries its own unit tests, and **only its red
   results are used**: a narrower suite can miss a kill but cannot invent one,
   so tier 1 going red is evidence and tier 1 going green is not.
2. the whole suite, `cargo test --all-features --locked` -- about 150 s a
   fault. Run for **every tier-1 survivor**, and run directly, without tier 1,
   for every fault in the wiring. `serve_connections`, the fail-over loop and
   `RecordedStream`'s outcome ladder are reached only from `tests/*.rs`, so a
   `--lib` run reports every wiring fault as a survivor and is not evidence
   about any of them.

**No survivor below is reported on the strength of a scoped run,** and three
rows that were measured only at the narrow tier say so in their own witness
column. It mattered more than expected: 29 faults passed tier 1 and
the whole suite killed 12 of them -- every one of `src/telemetry/access.rs`'s
three and nine of `src/forwarding.rs`'s eleven -- so a one-tier campaign would
have written up twelve gaps that are not gaps, which is #349's proportion
almost exactly.

Each fault is one hand-written edit, applied to an otherwise clean tree,
followed by a run and a `git checkout -- src`. The faults are anchored on a
claim rather than on a token, and each row names what was replaced with what,
so a later reader can re-apply it.

A second thing to read correctly: a timeout is only evidence that the *clock*
ran out. One fault here (T23) came back as a hang having apparently taken
54,722 seconds against a 900-second bound, which is sixty times the bound and
therefore not a measurement of anything: the machine suspended overnight with
the run in flight, and a subprocess timeout counts wall clock across a suspend.
Its log had reached the doc-tests stage with every target green. It was re-run.
The rule the register follows from here is that an elapsed time wildly in
excess of the timeout is a suspended machine, not a slow test, and the result
is void rather than interesting.

And the third, which cost the most: **a caught verdict can be a flake, and a
flake always reads as a kill.** A mutation run calls a fault caught when any
test fails, so a test that fails for its own reasons converts a survivor into a
kill and no test gets written for it -- the one direction of error this whole
exercise exists to prevent. Seven verdicts here had that shape, a single witness
with no path to the mutated line, and six of the seven came from one cause:
a CA-file label this pass's own new test shared with an existing one, so that
whichever TLS fixture finished first deleted the other's roots. S15 and all
five of the sweep's survivors were reported caught by that one test and are
not. The `src/selection.rs` section takes it apart; the fix is in this change.

The seventh is L27, whose only witness is
`memory_does_not_grow_with_the_number_of_closed_connections`, the one
load-sensitive test in the suite, against a fault that cannot affect
connection memory. It is recorded as a kill that has not been re-measured,
and it is the one verdict in this register that should be checked before it is
believed. The rule: a caught verdict whose witness list is a single test with
no path to the line is not a result, it is a re-run. Applied seven times here,
it was right six.

**The disk check #401 asks for.** Every surviving run log was grepped for
`os error 112`, `invalid metadata` and `exit code 110`, which catches 1102 and
1104 both: none of the 38 logs still in hand has any of them. Two faults did
come back **unviable** and were re-run: T20's log carried
`LNK1104: cannot open file ...connduit-...exe`, the stale-test-binary face of
section 10, and L1's an `unexpected closing delimiter` that its own edit text
cannot produce. Both are caught on the re-run, by
`time_the_gateway_spent_waiting_is_not_charged_to_the_client` and
`the_serve_wiring_cuts_a_client_that_trickles`. A fault reported unviable is
therefore treated here as a result to re-run rather than one to record, the
same rule as a caught verdict with an unrelated witness. The caveat on the 38:
the rest of the logs went with the scratch directory, which the closing section
is honest about.

Windows 11, `rustc 1.100.0 (0ef1bc386 2026-11-09)`,
`cargo 1.100.0 (3acc79c0c 2026-11-05)`, `cargo-mutants 27.1.0`,
`TMP=D:/tmp TEMP=D:/tmp`, from the worktree root.

### Two passes cannot share a machine, and not in the way section 10 describes

The sweep and the hand pass were started together. Three things went wrong, in
increasing order of how quietly:

**The disk.** Within the hour `cargo mutants -j 6` had taken D: from 44 GB free
to 7.1 GB: six copies of the tree, each building its own `target/`, at about
6 GB apiece. 37 GB for one run at `-j 6`, which is more than #401's reclaimed
26.9 GB. `-j 2` peaks near 12 GB -- measured again on the sweep below,
which took the drive from 110 GB free to 98 -- and `-j 2` is what it was
finally run at.

**The symptom was not a disk message.** Per-mutant build times went from the
baseline's 60 s to **144 s and then 497 s**, and three mutants had been tested
in forty-five minutes. Nothing in the log said `os error 112`. Section 10 of
the testing strategy describes the faces this failure wears once it has
arrived; the face it wears on the way there is simply that the run has become
too slow to finish, and that reads as a slow machine rather than as a full
drive. Had it been left, the next face would have been `unviable` counts that
were really disk exhaustion -- the silent one.

**The source copy.** `cargo mutants` copies the tree at start-up. Started while
the hand-pass driver had a fault applied, it copied *that* tree, and its
baseline failed with four `src/throughput.rs` tests red and
`ERROR cargo test failed in an unmutated tree, so no mutants were tested`. The
run was wasted, and its report would have been meaningless rather than absent
if the fault had happened to be one the lib tests did not catch. **A sweep and
a hand pass cannot overlap at all**, not merely at `-j 6`: the sweep needs the
tree clean at the instant it starts.

Everything below was therefore run one at a time, and the per-fault figures are
from the uncontended runs.

### `src/throughput.rs` — thirty-one faults

| # | Claim | Fault | Caught by |
|---|---|---|---|
| T1 | wrapping the response body arms the floor | `floor.response_started();` deleted | survived, now `wrapping_a_response_is_what_arms_the_floor` |
| T2 | dropping the response body disarms the floor | `self.floor.response_finished();` deleted | survived, now `dropping_a_response_is_what_disarms_the_floor` |
| T3 | each response gets its own generation, so a new one starts a new window | `self.0.response.fetch_add(1,` to `self.0.response.fetch_add(0,` | `a_new_response_starts_its_own_window` |
| T4 | a started response marks the gateway as owing bytes | `self.0.writing.store(true,` to `self.0.writing.store(false,` | `a_burst_then_stall_client_is_cut_after_one_window_and_the_grace`, `a_new_response_starts_its_own_window`, `a_tls_client_that_takes_nothing_is_cut_after_the_bounded_overrun`, `over_tls_only_the_bytes_the_socket_took_count`, `the_floor_cuts_before_the_shipped_write_idle_does` |
| T5 | a finished response stops owing bytes | `self.0.writing.store(false, Ordering::Release);` deleted | `a_client_the_gateway_owes_nothing_is_not_cut` |
| T6 | was_cut reports a cut to the access record | `self.0.cut.load(Ordering::Acquire)` to `false` | **caught** (tier 1) |
| T7 | record_cut records the cut | `self.0.cut.store(true, Ordering::Release);` deleted | **caught** (tier 1) |
| T8 | the requirement is bytes per window, not bytes per second | `rate.saturating_mul(WINDOW.as_secs()),` to `rate,` | survived, now `a_window_is_met_at_exactly_the_required_count` |
| T9 | the handshake's bytes are the opening baseline, not credit | `socket.count(),` to `0,` | **survived** |
| T10 | the first window of a response is its grace period | `0, grace: true,` to `0, grace: false,` | **survived** |
| T11 | a window is credited with the delta since the last look, not the counter total | `.saturating_add(accepted.wrapping_sub(self.observed));` to `.saturating_add(accepted);` | **caught** (tier 1) |
| T12 | crediting moves the baseline, so bytes are counted once | `self.observed = accepted;` deleted | **caught** (tier 1) |
| T13 | a wrapped counter total is not a negative delta | `accepted.wrapping_sub(self.observed)` to `accepted.saturating_sub(self.observed)` | survived, now `a_counter_at_the_wrap_still_credits_its_window` |
| T14 | bytes are credited before the restarts, so bytes accepted while nothing was owed are thrown away rather than banked | `self.credit();` deleted; `return false; }` to `return false; } self.credit();` | **survived** |
| T15 | a new response restarts the window | `self.restart();` deleted | **caught** (tier 1) |
| T16 | a new response gets a new grace period | `self.grace = true;` deleted | **caught** (tier 1) |
| T17 | a new response drops the span the last one was in | `since = None;` deleted | survived, now `an_idle_connection_does_not_shorten_the_next_response` |
| T18 | no window runs while the gateway owes the client nothing | `!self.floor.is_writing()` to `false` | **caught** (tier 1) |
| T19 | the keep-alive gap is not charged to the next window | `self.restart();` deleted | **survived** |
| T20 | only time that followed a blocked poll counts towards the window | `since.filter(\|_\| was_blocked)` to `since` | survived, now `time_the_gateway_spent_waiting_is_not_charged_to_the_client` |
| T21 | the window closes at WINDOW | `self.elapsed >=` to `self.elapsed >` | **caught** (tier 1) |
| T22 | a window is met by the bytes the socket accepted in it | `self.grace \|\| self.credited >= self.required;` to `self.grace;` | **caught** (tier 1) |
| T23 | the floor is met at exactly the required count | `self.credited >=` to `self.credited >` | survived (narrow tier), now `a_window_is_met_at_exactly_the_required_count` |
| T24 | grace is spent after one window | `self.grace = false;` deleted | **caught** (tier 1) |
| T25 | a restart credits nothing forward, so silence cannot be bought with an earlier burst | `self.credited = 0;` deleted | **caught** (tier 1) |
| T26 | a restart starts the window's clock over | `self.elapsed = Duration::ZERO;` deleted | **caught** (tier 1) |
| T27 | a missed window cuts the connection | `self.floor.record_cut(); return true;` to `self.floor.record_cut();` | **caught** (tier 1) |
| T28 | a missed window is recorded, so the access event says who cut the connection | `self.floor.record_cut();` deleted | **caught** (tier 1) |
| T29 | a blocked poll arms the window-end timer, so a client that stops reading is noticed while the write is parked | `if blocked { self.sleep .as_mut() .reset(due(now, WINDO…` deleted | **caught** (tier 1) |
| T30 | the timer fires at the end of the current window, not a whole window later | `WINDOW.saturating_sub(self.elapsed)));` to `WINDOW));` | survived, now `a_window_ends_on_time_after_a_spurious_wake` |
| T31 | the span that is now beginning is recorded | `self.since = Some(now);` deleted | **caught** (tier 1) |

### `src/idle.rs`, the throughput seam — six faults

| # | Claim | Fault | Caught by |
|---|---|---|---|
| X1 | the floor does not relabel a write that already failed | `if matches!(result, Poll::Ready(Err(_))) { return None;…` deleted | survived (narrow tier), now `a_write_that_failed_is_not_relabelled_as_a_slow_client` |
| X2 | the meter is told whether the poll left the write pending | `result.is_pending()))` to `false))` | **caught** (tier 1) |
| X3 | the floor is consulted from the write arm (#415's arm) | `if let Some(cut) = too_slow(this.floor.as_mut(), cx, &r…` deleted | survived (narrow tier), now `a_response_written_without_a_flush_is_still_measured` |
| X4 | the floor is consulted from the flush arm | `if let Some(cut) = too_slow(this.floor.as_mut(), cx, &r…` deleted | **caught** (tier 1) |
| X5 | with_rate_floor installs the meter | `self.floor = (rate > 0).then(\|\| Box::new(RateMeter::n…` to `let _ = (rate, floor, socket); self.floor = None;` | **caught** (tier 1) |
| X6 | a rate of 0 installs nothing | `(rate > 0).then(\|\| Box::new(RateMeter::new(rate,` to `Some(Box::new(RateMeter::new(rate,` | **caught** (tier 1) |

### `src/telemetry/access.rs` — sixteen faults

| # | Claim | Fault | Caught by |
|---|---|---|---|
| A1 | the floor's verdict comes first: a connection the gateway cut is not reported as one the client abandoned | `too_slow { "client_too_slow" } else if self.failed { "u…` to `self.failed { "upstream_abort" } else if !complete { "c…` | **caught** (tier 1) |
| A2 | too_slow asks the floor whether it cut, not whether one exists | `.is_some_and(crate::throughput::ResponseFloor::was_cut);` to `.is_some();` | **caught** (tier 1) |
| A3 | a stream that reached its end is complete | `= self.ended \|\|` to `=` | **caught** (tier 1) |
| A4 | a response that carries no body is complete without one | `!exchange.body_expected \|\|` deleted | **caught** (tier 1) |
| A5 | a declared length fully written is complete, though the stream never yielded its end | `!exchange.body_expected \|\| exchange.declared_length =…` to `!exchange.body_expected;` | **caught** (tier 1) |
| A6 | bytes_out counts the bytes relayed | `this.bytes_out = this .bytes_out .saturating_add(u64::t…` deleted | **caught** (tier 1) |
| A7 | an error from the upstream body marks the exchange failed | `this.failed = true,` to `{ }` | **caught** (tier 1) |
| A8 | the end of the upstream body marks the exchange ended | `this.ended = true,` to `{ }` | **caught** (tier 1) |
| A9 | a record dropped without an answer emits client_abort, and a finished one emits nothing more | `if self.finished` to `if !self.finished` | **caught** (tier 1) |
| A10 | finish marks the record finished, so exactly one event is emitted | `self.finished = true;` deleted | **caught** (tier 1) |
| A11 | selected remembers the target | `self.target = Some(target.to_owned());` to `let _ = target;` | `a_request_that_failed_over_names_the_target_that_served_it`, `a_request_that_ran_out_of_targets_names_the_last_one_it_tried`, `consecutive_requests_name_the_target_that_served_each_one`, `serving_two_targets_adds_no_counter_series` |
| A12 | the event names the target the request used | `self.target.as_deref().unwrap_or("-"),` to `"-",` | `a_request_that_failed_over_names_the_target_that_served_it`, `a_request_that_ran_out_of_targets_names_the_last_one_it_tried`, `consecutive_requests_name_the_target_that_served_each_one`, `serving_two_targets_adds_no_counter_series` |
| A13 | the event counts its outcome | `if let Some(outcome) = Outcome::from_code(outcome) { se…` deleted | **caught** (tier 1) |
| A14 | a forward that needed a second attempt is reported as such | `exchange.retried` to `!exchange.retried` | **caught** (tier 1) |
| A15 | the event reports the request bytes forwarded upstream | `self.bytes_in.load(Ordering::Relaxed),` to `0,` | `the_request_event_counts_the_body_bytes_that_were_forwarded` |
| A16 | a request that ended unanswered is logged as client_abort with 499 | `CLIENT_CLOSED_REQUEST, "client_abort",` to `200, "forwarded",` | **caught** (tier 1) |

### `src/forwarding.rs` — eighteen faults

| # | Claim | Fault | Caught by |
|---|---|---|---|
| F1 | a per-target executor keeps the configured response-header deadline | `self.header_timeout,` to `UPSTREAM_HEADER_TIMEOUT,` | survived, now `a_targets_own_client_keeps_the_configured_header_deadline` |
| F2 | a per-target executor shares the one retry counter | `Arc::clone(&self.retries),` to `Arc::new(AtomicU64::new(0)),` | **survived** |
| F3 | a per-target executor dials with the client it was given | `Self { client,` to `let _ = client; Self { client: self.client.clone(),` | `a_ca_file_is_trusted_only_by_its_own_upstream`, `a_failover_dials_the_second_target_with_its_own_roots`, `a_plaintext_upstream_is_unaffected`, `a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`, `a_target_without_a_ca_file_does_not_inherit_a_siblings_roots`, `a_targets_own_ca_file_is_used_when_that_target_is_dialled`, `two_targets_with_different_ca_files_each_get_their_own_trust` |
| F4 | only a target with its own roots gets its own client | `Some(roots) = target.ca.as_ref() else { continue; };` to `roots = target.ca.as_ref();`; `Some(roots))?,` to `roots)?,` | `a_target_without_a_ca_file_builds_no_client_of_its_own` |
| F5 | the inner key is the target URL, which is the target's identity within its upstream | `target.url.as_str().to_owned(),` to `upstream.id.clone(),` | `a_ca_file_is_trusted_only_by_its_own_upstream`, `a_failover_dials_the_second_target_with_its_own_roots`, `a_plaintext_upstream_is_unaffected`, `a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`, `a_target_without_a_ca_file_builds_no_client_of_its_own`, `a_target_without_a_ca_file_does_not_inherit_a_siblings_roots`, `a_targets_own_ca_file_is_used_when_that_target_is_dialled`, `two_targets_with_different_ca_files_each_get_their_own_trust` |
| F6 | the outer key is the upstream id | `clients.entry(upstream.id.clone()).or_default().insert(` to `clients.entry(String::new()).or_default().insert(` | `a_ca_file_is_trusted_only_by_its_own_upstream`, `a_failover_dials_the_second_target_with_its_own_roots`, `a_plaintext_upstream_is_unaffected`, `a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`, `a_target_without_a_ca_file_builds_no_client_of_its_own`, `a_target_without_a_ca_file_does_not_inherit_a_siblings_roots`, `a_targets_own_ca_file_is_used_when_that_target_is_dialled`, `two_targets_with_different_ca_files_each_get_their_own_trust` |
| F7 | a connect timeout is a timeout, not a refusal | `Self::ConnectTimeout,` to `Self::Connect,` | **caught** (tier 1) |
| F8 | a TLS failure is its own class, never mistaken for an unreachable upstream | `true) => Self::Tls,` to `true) => Self::Transport,` | **caught** (tier 1) |
| F9 | the response-header deadline bounds the dispatch | `tokio::time::timeout(self.header_timeout,` to `tokio::time::timeout(Duration::from_secs(3600),` | `a_target_that_accepts_then_stalls_is_not_failed_over` |
| F10 | a 3xx from the upstream is a response, not an instruction | `.redirect(reqwest::redirect::Policy::none())` to `.redirect(reqwest::redirect::Policy::limited(10))` | **caught** (tier 1) |
| F11 | the proxy environment is ignored | `.no_proxy()` deleted | `proxy_environment_variables_are_ignored` |
| F12 | the connect deadline is applied to the client | `.connect_timeout(connect_timeout)` deleted | `both_targets_timing_out_on_connect_spend_one_retry` |
| F13 | a target's own roots reach the client built for it | `.use_preconfigured_tls(crate::tls::client_config_with(r…` to `.use_preconfigured_tls(crate::tls::client_config_with(N…` | `a_ca_file_is_trusted_only_by_its_own_upstream`, `a_failover_dials_the_second_target_with_its_own_roots`, `a_plaintext_upstream_is_unaffected`, `a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`, `a_target_without_a_ca_file_does_not_inherit_a_siblings_roots`, `a_targets_own_ca_file_is_used_when_that_target_is_dialled`, `two_targets_with_different_ca_files_each_get_their_own_trust` |
| F14 | record_retry counts the second attempt | `self.retries.fetch_add(1,` to `self.retries.fetch_add(0,` | `a_connect_failure_moves_the_request_to_the_next_target`, `a_connect_timeout_moves_the_request_to_the_next_target`, `a_stale_connection_is_retried_on_the_same_target`, `both_targets_refusing_answers_502_upstream_connect`, `both_targets_timing_out_on_connect_spend_one_retry` |
| F15 | an untrusted client's forwarding metadata is stripped | `!context.trusted` to `context.trusted` | **caught** (tier 1) |
| F16 | the scheme the gateway observed wins over an untrusted client's claim | `context.trusted` to `!context.trusted` | **caught** (tier 1) |
| F17 | a Content-Length nominated by Connection is not re-added | `let nominated_length = nominated.contains(&CONTENT_LENG…` to `if let Some(length) = declared_length(headers)` | **caught** (tier 1) |
| F18 | hop-by-hop Connection does not cross the proxy | `CONNECTION \|\| name ==` deleted | **caught** (tier 1) |

### `src/lib.rs`, the wiring — twenty-eight faults

| # | Claim | Fault | Caught by |
|---|---|---|---|
| L1 | the throughput floor is installed on the connection's stream | `io = match stream_floor { None => io, Some(floor) => io…` to `_ = (stream_floor, socket);` | survived, now `the_serve_wiring_cuts_a_client_that_trickles` |
| L2 | the response body is wrapped so the floor is armed for exactly as long as the gateway owes bytes | `match floor { None => response, Some(floor) => response…` to `{ let _ = floor; response` | survived, now `the_serve_wiring_cuts_a_client_that_trickles` |
| L3 | the floor reaches the access record through the request extensions | `if let Some(floor) = &floor { request.extensions_mut().…` deleted | survived, now `the_serve_wiring_cuts_a_client_that_trickles` |
| L4 | the stream watches the socket byte counter | `stream_gate) .watching_socket(socket.clone());` to `stream_gate);` | survived, now `the_serve_wiring_credits_the_socket_against_the_write_deadline` |
| L5 | the floor and the write deadline read the same counter | `io.with_rate_floor(min_response_rate, floor, socket),` to `io.with_rate_floor( min_response_rate, floor, idle::Soc…` | **survived** |
| L6 | the byte counter sits below the TLS layer | `let io = idle::CountingStream::new(io, socket.clone());` deleted; `let io =` to `let io = idle::CountingStream::new(io, socket.clone());…` | **survived** |
| L7 | the gate is told whether the request body is already complete | `gate.request_started(hyper::body::Body::is_end_stream(r…` to `gate.request_started(true);` | `a_client_that_stalls_mid_upload_is_logged_as_a_timeout_not_an_abort` |
| L8 | the request body is gated, so the read deadline is suspended while the gateway holds it | `request .map(\|body\| Body::new(idle::GatedBody::new(bo…` to `request.map(Body::new);` | `a_client_that_stalls_mid_upload_is_logged_as_a_timeout_not_an_abort` |
| L9 | the response body closes the gate's exchange when it is gone | `response = response .map(\|body\| Body::new(idle::Gated…` to `_ = gate;` | survived, now `the_serve_wiring_bounds_the_keep_alive_wait` |
| L10 | the executor is resolved against the target this attempt dials, inside the fail-over loop | `retried = false; let` to `retried = false; let hoisted = state.upstream_for(upstr…`; `state .upstream_for(upstream_id, chosen.target()) .exec…` to `hoisted.execute(request).await` | `a_failover_dials_the_second_target_with_its_own_roots` |
| L11 | a target with no roots of its own falls back to the shared client, never to a sibling's | `targets.get(target.url.as_str()))` to `{ targets .get(target.url.as_str()) .or_else(\|\| targe…` | `a_target_without_a_ca_file_does_not_inherit_a_siblings_roots` |
| L12 | the chosen target is re-recorded before each attempt, so the event names the target the outcome belongs to | `if let Some(record) = record.as_mut() { record.selected…` deleted; `retried = false;` to `retried = false; if let Some(record) = record.as_mut() …` | `a_request_that_failed_over_names_the_target_that_served_it`, `a_request_that_ran_out_of_targets_names_the_last_one_it_tried` |
| L13 | the chosen target reaches the access event | `if let Some(record) = record.as_mut() { record.selected…` deleted | `a_request_that_failed_over_names_the_target_that_served_it`, `a_request_that_ran_out_of_targets_names_the_last_one_it_tried`, `consecutive_requests_name_the_target_that_served_each_one`, `serving_two_targets_adds_no_counter_series` |
| L14 | the route and upstream are remembered for a request that ends unanswered | `if let Some(record) = record.as_mut() { record.routed(&…` deleted | `a_client_that_leaves_before_the_answer_is_logged_as_499` |
| L15 | the record travels with the response body, so the exchange is final only when the body ends | `match record.take()` to `match record.take().filter(\|_\| false)` | `a_request_that_failed_over_names_the_target_that_served_it`, `the_access_event_reports_how_long_the_request_and_the_upstream_took` |
| L16 | the floor reaches the exchange that decides the outcome | `axum::http::StatusCode::NOT_MODIFIED, floor,` to `axum::http::StatusCode::NOT_MODIFIED, floor: None,` | survived, now `the_serve_wiring_cuts_a_client_that_trickles` |
| L17 | a HEAD response is complete without a body | `method != Method::HEAD &&` deleted | survived, now `a_head_request_is_logged_as_forwarded` |
| L18 | the declared response length reaches the exchange | `headers .get(axum::http::header::CONTENT_LENGTH) .and_t…` to `None,` | `a_request_that_failed_over_names_the_target_that_served_it` |
| L19 | a fail-over moves the chosen target as well as the address | `chosen` to `let _` | `a_request_that_failed_over_names_the_target_that_served_it`, `a_request_that_ran_out_of_targets_names_the_last_one_it_tried` |
| L20 | the second target is addressed as itself, not as the one that refused | `(uri, filtered)` to `let _` | `a_request_that_failed_over_names_the_target_that_served_it` |
| L21 | a fail-over counts as the one retry: two targets do not buy two attempts | `retried = true;` deleted | **hang** |
| L22 | the upstream body is bounded by read_idle | `idle::IdleStream::new( body::Prepended::new(first, rest…` to `body::Prepended::new(first, rest);` | `an_upstream_that_stalls_mid_body_is_cut_and_its_permits_released` |
| L23 | the capacity permits live until the response body finishes | `let body = capacity::GuardedStream::new(body, guard);` to `drop(guard);` | survived, now `a_streaming_response_holds_its_permit_until_the_body_ends` |
| L24 | only a connect failure is failed over to another target | `&& is_connect_failure(&error)` deleted | `a_target_that_accepts_then_stalls_is_not_failed_over` |
| L25 | only a replayable request is failed over | `&& replayable &&` to `&&` | `a_bodyless_post_is_not_failed_over`, `a_put_with_a_body_is_not_failed_over` |
| L26 | forward reads the floor the connection put on the request | `floor = parts.extensions.get::<throughput::ResponseFloo…` to `floor: Option<throughput::ResponseFloor> = None;` | survived, now `the_serve_wiring_cuts_a_client_that_trickles` |
| L27 | a fail-over reports the connect failure rather than a 400 invented on the way to the second target | `break Err(error);` to `return (GatewayError::BadRequest.response(request_id), …` | `memory_does_not_grow_with_the_number_of_closed_connections` -- **suspect**, not re-measured |
| L28 | startup gives the targets that carry their own trust roots their own clients | `state = AppState::new(validated, client).with_target_cl…` to `_ = target_clients; let state = AppState::new(validated…` | **survived** |

### The gaps, and the tests that close them

**T1, T2 — nothing held the wrapper that arms the floor.** `MeteredResponse` is
the only thing in the gateway that calls `response_started`, and dropping it is
the only thing that calls `response_finished`: `serve_connections` wraps every
response body in one, and that wrapping *is* the floor's arming. Every test the
module had armed the floor by hand, so deleting `floor.response_started()` from
`MeteredResponse::new` passed the whole suite with no response ever measured,
and deleting `response_finished` from its `Drop` passed it with the floor
measuring the keep-alive wait as well. The feature would have been inert in one
direction and over-eager in the other, and the unit tests of `RateMeter` would
have been green throughout. Closed by
`wrapping_a_response_is_what_arms_the_floor` and
`dropping_a_response_is_what_disarms_the_floor`.

**X3 — the floor's write arm had nothing on it, which is I6 again.** The first
pass found that `write_is_idle` was held in its flush arm and not in its write
arm, and that the write arm is the one real TLS traffic uses: #415 measured 702
`poll_write` polls against 58 `poll_flush` polls in the thirty seconds before a
cut. The floor is consulted from both arms for the same reason, and **the same
asymmetry was here**: removing `too_slow` from `poll_flush` fails five tests,
removing it from `poll_write` passed the whole suite. The cause is the same too
-- every existing test writes through `write_frame`, which flushes every frame,
so every cut in the module could have come from the flush arm alone. Closed by
`a_response_written_without_a_flush_is_still_measured`, which writes the way
hyper writes.

**T8 — a floor ten times too permissive.** `required` is
`rate * WINDOW.as_secs()`; replacing it with `rate` passed the whole suite.
Nothing distinguished the two, because both existing cut tests stall
completely: a client delivering nothing fails a requirement of 10,240 bytes and
one of 1,024 bytes alike, and the one client above the floor is four times
above it. The missing test is the obvious one -- a client **steadily below**
the floor -- and the module had no such test at all. Closed by
`a_steady_client_below_the_floor_is_cut`, whose client reads at a fifth of the
floor, and by `a_window_is_met_at_exactly_the_required_count`.

**T23 — the boundary.** `credited >= required` to `credited > required` passed
the whole suite. ADR-0023's first validation item is that a client *at or
above* the floor is never cut, and `>` cuts a client delivering exactly the
configured rate. No socket test can hit the boundary -- `PacedSink` cannot
deliver an exact count at an exact instant -- so
`a_window_is_met_at_exactly_the_required_count` drives `RateMeter` directly and
feeds the counter through a `CountingStream`, asserting both sides of the edge.
The same test kills T8.

**T10 — the grace window had no test of its own, and the fault that found that
cannot be killed.** The first window of a response is exempt, and
`grace: false` in `RateMeter::new` passed the whole suite. The gap it pointed
at was real: every cut test meets its first window on **credit** rather than on
the exemption -- `BurstThenStall` delivers 64 KiB and the TLS client delivers
its bounded 256 KiB overrun -- so a response that delivers nothing at all from
its first byte had no test, and that is the response the grace period exists
for. Two tests now cover it,
`a_response_written_without_a_flush_is_still_measured` and
`a_window_ends_on_time_after_a_spurious_wake`, both asserting the cut lands at
`WINDOW * 2` against a client that delivers nothing.

Neither kills T10, and re-applying it with both in the tree is what showed why:
`observe` sets `self.grace = true` in its response-generation branch, and
`RateMeter::new` leaves `response: 0`, so the **first** observe of any armed
response takes that branch and overwrites whatever the constructor put there.
The initialiser is dead for every input the type allows. The live assignment is
T16, which deletes exactly that line and is caught. T10 therefore moves to the
argued list below, and it is the one survivor in this pass whose argument was
produced by the verification run rather than by reading -- which is the case
for writing the tests before writing the register.

**T20 — the gateway's own waiting could be charged to the client.** Only time
that followed a *blocked* poll counts towards a window, because the gap after a
poll that completed may have been spent waiting for the upstream. Dropping the
`was_blocked` filter passed the whole suite. What it costs is the most
co-operative client there is: one that takes everything the instant it is
offered, served by a gateway whose upstream produces a frame every few seconds,
is cut for the upstream's slowness -- and logged `client_too_slow`, which names
the wrong party. Closed by
`time_the_gateway_spent_waiting_is_not_charged_to_the_client`.

**T17 — an idle connection could shorten the next response.** A new response
drops the span the last one was in, so the time a keep-alive connection spent
idle is not charged to the response that follows. Deleting that `since = None`
passed the whole suite, because `a_new_response_starts_its_own_window` starts
its second response in the same instant the first ended, where the span is
zero. With a real keep-alive gap of one window the second response's grace
period is consumed before its first byte and the cut comes a window early.
Closed by `an_idle_connection_does_not_shorten_the_next_response`.

**T30 — a window could run long.** The window-end timer is reset to
`WINDOW - elapsed`, not to `WINDOW`, and the difference only shows when a
blocked span was ended by something other than that timer. No existing test has
one: `BurstThenStall` takes its whole burst in a single poll, so every arming
happens with an empty window where the two are the same timer. The shape that
tells them apart is a peer that signals writability and then takes nothing,
which is what `tokio-rustls` does with a full plaintext buffer. With the fault
in place each such wake pushes the window's end out by the length of the span
that preceded it, so the floor is quietly more lenient than configured. Closed
by `a_window_ends_on_time_after_a_spurious_wake`.

**T13 — a wrapped counter read as no progress at all.** The counter wraps
rather than overflowing, so `credit` takes its delta with `wrapping_sub`.
`saturating_sub` passed the whole suite, and what it costs is a client that is
delivering being credited zero for the window the wrap falls in, and cut for
it. No test can drive a counter 2^64 bytes, so the counter is seeded beside the
boundary, as the first pass's `a_cursor_at_the_wrap_keeps_rotating` seeds the
cursor. That needs a test-only `SocketProgress::seed`, which is the same kind
of `#[cfg(test)]` accessor as `IdleTimeoutStream::meters_throughput`. Closed by
`a_counter_at_the_wrap_still_credits_its_window`.

**X1 — the floor could take the blame for another failure.** `too_slow` returns
early for a poll that already failed, and the source says why: "the connection
is ending either way, and the floor must not relabel another failure as a slow
client." Deleting the guard passed the whole suite. A client that resets
mid-response, with a window already lost, would be reported `client_too_slow`
-- which asserts that the *gateway* cut the connection -- instead of
`client_abort`. That is the attribution the whole outcome exists to get right.
Closed by `a_write_that_failed_is_not_relabelled_as_a_slow_client`.

### Survivors argued rather than killed

Three of the four are the same shape: a value the type sets twice, once in a
constructor where nothing can read it and once in `observe` where everything
does. That shape is worth naming, because a fault pass turns up a lot of it and
none of it is a gap -- the second assignment is the one carrying the claim, and
in every case here that second assignment has a test. The fourth, T14, is a
statement order rather than a duplicate value, and it is redundant for a
different reason.

**T10 — `grace: true` to `grace: false` in `RateMeter::new`.** Argued above,
under the gap it pointed at. The constructor's value is overwritten by
`observe`'s generation branch on the first observe of every armed response; the
live assignment is T16, which is caught.

**T9 — `observed: socket.count()` to `observed: 0`.** The exact twin of the
first pass's I9, unobservable for the same structural reason. The spurious
credit is whatever the handshake put on the counter, and it is taken at the
meter's first look, which falls in the response's **grace** window -- exempt --
or while nothing is owed, where `restart` throws it away. Nothing carries out of
a window, so it cannot be spent later. The line is correct and documents
intent; what would make it load-bearing is removing the grace period, which is
T16 -- and T16 is caught.

**T14 — crediting after the restarts rather than before.** The source comment
says the order exists so that "bytes the socket accepted while nothing was owed
move the baseline and are then thrown away by the restarts below, instead of
turning up in a later window". They do turn up in a later window with the fault
in place -- but that window is the new response's first, which is the grace
window. Same argument as T9, and the same thing would make it load-bearing.

**T19 — the not-writing arm not restarting the window.** Every transition from
"nothing owed" to "a response is being written" also changes the response
generation, because `ResponseFloor::response_started` bumps the counter and
sets the flag together and `MeteredResponse` is the only caller. The
generation branch restarts the window four statements earlier, so this arm's
own restart is redundant for every input the type allows. Unkillable in
principle, and the property is really held by T15 and T18, which are caught.

**T21 — `elapsed >= WINDOW` to `elapsed > WINDOW`.** Caught, and noted here
only because its twin T23 was not: the window's *clock* edge is reachable from a
socket test because `elapsed` lands exactly on `WINDOW` whenever the window's
own timer is the waker, while its *byte* edge is not.

### `src/telemetry/access.rs`: sixteen faults and, in the end, no survivors

This is the one module in the pass that needed nothing. Thirteen of its
sixteen faults failed a test at the narrow tier, and the three that did not --
A11, A12 and A15 -- were all caught by the whole suite. Two of them are the
`upstream_id` and `target` fields on the exchange, held by
`metrics_tests::a_request_that_failed_over_names_the_target_that_served_it` and
three of its neighbours; the third is the forwarded byte count, held by
`log_contract::the_request_event_counts_the_body_bytes_that_were_forwarded`,
which is a security test rather than a logging one.

That is the two-tier method earning its keep rather than a finding about the
module. All three would have been written up as survivors by a campaign that
ran only `--lib`, and two of the three would have had tests written for
behaviour that already has four. It is the same arithmetic as #349's 44%
over-report, in a module where every one of the narrow tier's survivors turned
out to be a false one.

The one gap this module did have is not in its own faults at all but in
`lib.rs`'s: A3's claim that `body_expected` is false for a HEAD request was
held by its unit tests, and nothing end to end ever sent a HEAD. That is L17,
and `a_head_request_is_logged_as_forwarded` closes it.

### `src/forwarding.rs`: eleven narrow-tier survivors and two real ones

The same correction, larger. Eleven of the eighteen faults here passed
`--lib`, and the whole suite killed nine of them. Every one of the nine was
held by an **integration** test, because almost nothing in this module can be
observed without a socket: `clients_for_targets` is a map of connection pools,
and what a pool is for is only visible once something dials through it.

- **F3, F5, F6, F13** are the four ways to lose a target's own roots -- ignore
  the client passed to `with_client`, key the inner map by the upstream id
  instead of the target URL, key the outer map by an empty string, or build the
  client with `None` where the roots go. All four are caught by six tests in
  `tests/tls_upstream_tests.rs` at once, which is what good coverage looks
  like: the property is asserted from enough directions that no single way of
  breaking it slips through.
- **F4** gives every target its own client whether or not it named a `ca_file`,
  which is not a wrong answer -- the extra clients carry the platform roots and
  dial correctly -- but a wasted connection pool per target.
  `a_target_without_a_ca_file_builds_no_client_of_its_own` asserts the map's
  shape rather than a response, and it was written for exactly this.
- **F9** stretches the response-header deadline to an hour;
  `a_target_that_accepts_then_stalls_is_not_failed_over` reads the 504. **F12**
  takes the connect deadline off the client, and
  `both_targets_timing_out_on_connect_spend_one_retry` fails in sixty seconds
  rather than hanging -- worth noting, because a deleted deadline is the shape
  of fault that usually turns into #428, and this one does not.
- **F11** removes `.no_proxy()`, and `proxy_environment_variables_are_ignored`
  catches it -- a test that starts the real binary with six proxy variables set,
  because the variables are read inside the process when the client is built.
  Nothing short of a subprocess could hold that claim: `std::env::set_var` is
  `unsafe` from the 2024 edition and this crate forbids `unsafe_code`, so a
  test in-process cannot set the variables at all. The claim is held by the
  only mechanism available for it, and it is held.

Two survived the whole suite.

**F1 — a target's own client loses the configured response-header deadline.**
`Upstream::with_client` is the only way a per-target executor is made, and it
carries `header_timeout` across. Replacing that with the built-in default
passed everything, because every test that builds a per-target client takes
`Timeouts::default()` and so cannot tell the configured value from the default.
What it costs is quiet and one-directional: an operator who tightens
`upstream_ttfb` gets it everywhere except on the targets that carry their own
`ca_file` -- which are the ones reached over a network they do not control.
Closed by `a_targets_own_client_keeps_the_configured_header_deadline`, which
configures a deadline of `Duration::ZERO` so that nothing in it depends on how
fast the machine is: a deadline of zero has already expired when the first poll
returns `Pending`, and a real round trip always does.

**F2 — a target's own executor gets its own retry counter.** Argued, not
closed, and for the same reason as S15: there is no caller. `record_retry` is
called on `state.upstream()` at both of its two call sites, and
`Upstream::retries()` is read from `state.upstream()` at all ten of its. A
per-target executor's counter is never written and never read, so sharing the
`Arc` cannot be observed through any input the type admits. The line is
correct, and it is correct as insurance: `upstream_for` hands out the executor
that does the dialling, which is the natural place for a future
`record_retry` to move to, and on that day the shared `Arc` is what keeps
`retries_total` whole. A test cannot be written for a line whose purpose is to
be right when something else changes.

### The wiring is where the gaps were, and this is the fourth time

Twelve of the twenty-eight `src/lib.rs` faults passed all 550 tests. That is
not a statement about `src/lib.rs`'s test coverage -- `serve_connections` is
executed by most of the integration suite -- but about what those tests
*assert*. A test that forwards a request through the whole stack and checks the
answer executes every line of the wiring and holds none of it: the stack can be
assembled wrongly and still answer a prompt client correctly. Every survivor
below is a line that assembles something, and every fault is a deletion or a
substitution at the assembly site rather than a change inside anything
assembled.

**The floor's chain: L1, L2, L3, L16, L26.** The response throughput floor
(ADR-0023, ADR-0025) is five separate wiring steps, and *each one of them
individually* could be removed with the whole suite still green:

1. `with_rate_floor` on the connection's stream (L1) -- nothing is measured;
2. the `MeteredResponse` around the response body (L2) -- nothing is armed;
3. the floor in the request's extensions (L3) -- `forward` cannot find it;
4. `forward` reading it back out (L26) -- the exchange never gets it;
5. the floor on the `Exchange` (L16) -- the cut is labelled `client_abort`.

The first two kill the feature outright; the last three downgrade its one
externally visible product, which is the `client_too_slow` outcome. #401's
brief says the floor was found to be droppable from `serve` with all 547 tests
green, and that is L1; this pass found four more ways to drop it. The reason is
in `tests/response_rate_tests.rs`: all three of its tests use a prompt client,
and the only assertion any of them makes about the floor is
`counted(&state, Outcome::ClientTooSlow) == 0`. A feature whose end-to-end
tests only ever assert that it did *not* fire cannot distinguish a working one
from an absent one.

All five are closed by one test,
`the_serve_wiring_cuts_a_client_that_trickles`, with
`the_serve_wiring_leaves_a_trickling_client_alone_with_no_floor` as its
control. It took three attempts to write, and the first two failures are worth
recording because both were wrong in the same way the survivors were -- a test
that exercised the line without holding the claim:

- **A locally generated answer cannot be cut by the floor.** The obvious test
  asks for something no route matches and trickles the gateway's own 404. It
  fails: hyper takes a body that fits its write buffer whole, and **drops it**,
  so `MeteredResponse::drop` disarms the floor before the socket has taken a
  byte. That is correct by design -- the gateway stops owing bytes when the
  body is gone, and a small answer to a slow client is `write_idle`'s business
  -- but it means the floor can only be observed end to end on a response
  larger than hyper's write buffer, which means a forwarded one. The test uses
  256 KiB.
- **A paused clock and a real upstream cannot be combined.** See the closing
  section: the test does its round trip in real time and pauses once the
  response head has arrived.

**L4 -- `watching_socket`, which is #387's defect one layer up.** Removing
`.watching_socket(socket.clone())` from the connection's stream passed all 550
tests. The mechanism it installs has two unit tests in `src/idle.rs`, and the
first pass's I10 confirmed they hold it; the line that installs it had nothing.
This is the fourth time in one release that a well-tested mechanism turned out
to have an untested installation -- after `after_buffered_write` (I6), the
per-target executor (L10), and the floor itself (L1). Closed by
`the_serve_wiring_credits_the_socket_against_the_write_deadline`.

**L9 -- the keep-alive wait stops being bounded.** `GatedResponse` is what
tells `ReadIdleGate` that the exchange is over. Dropping the wrapper leaves
`request_started` suspending the gate with nothing to un-suspend it, so
`poll_read` takes the suspended arm for the rest of the connection's life and
an idle keep-alive connection is never cut: one connection, held for ever,
which is precisely what `read_idle` exists to prevent. All 550 tests passed.
The suite's only test in which `read_idle` actually cuts anything is
`forwarding_integration::a_client_that_stalls_mid_upload_is_logged_as_a_timeout_not_an_abort`,
which stalls inside a *request body*, where the gate has been explicitly
un-suspended by the body wrapper -- L7 and L8, the two faults it does catch.
Everything else that names `read_idle` asserts it does **not** fire. Nothing
covered the wait between two requests on one connection. Closed
by `the_serve_wiring_bounds_the_keep_alive_wait`. Its twin one layer down is
the first pass's I30, which is caught only by a test that never finishes
(#428); this one fails an assertion.

**L17 -- a `HEAD` response logged as an abandoned one.** `body_expected` is
`false` for `HEAD` because the HTTP layer drops such a body without reading it,
and `RecordedStream`'s `complete` is what reads that. With the term dropped, a
`HEAD` with a declared length is `client_abort`: the operator sees a client
that left, for a request that was answered exactly as the RFC requires.
`access.rs`'s own `a_body_that_is_never_read_for_head_is_complete` holds the
rule, and nothing held the value reaching the exchange from `forward` -- the
suite has no end-to-end `HEAD` at all. Closed by
`tests/access_log_tests.rs::a_head_request_is_logged_as_forwarded`.

**L23 -- permits released at the response head.** `GuardedStream` keeps a
request's capacity permits until its response *body* ends. Replacing it with
`drop(guard)` passed all 550 tests, because all three tests in
`tests/capacity_tests.rs` hold their permit before the head arrives: each stalls
the upstream, so none has a permit that must survive into a body. With the
fault in place a gateway serving slow streaming responses accounts for none of
them, and `max_in_flight` stops bounding the thing it exists to bound --
concurrent *work*, not concurrent head latency. Closed by
`tests/capacity_tests.rs::a_streaming_response_holds_its_permit_until_the_body_ends`.

**L21 -- caught only by a hang.** Dropping `retried = true` from the fail-over
arm leaves `!retried` true for ever, and `Chosen::failover` always returns a
successor when an upstream has two targets, so a request to two refusing
targets rotates between them without end. The suite does not go green, so the
fault is detected; but it is detected by a run that never finishes rather than
by a failing assertion, which is the signature the first pass recorded for I8,
I17, I23 and I30, and is #428. The driver's 900-second timeout is what ended
it. Noted and not re-run: the claim it breaks -- that a fail-over spends the
one retry ADR-0012 allows -- is also asserted directly by
`tests/failover_tests.rs::both_targets_timing_out_on_connect_spend_one_retry`,
which reads `retries_total` after two failures and is a passing assertion about
the same budget. The test the fault hangs is
`both_targets_refusing_answers_502_upstream_connect`, which waits for an answer
the loop never reaches.

### The wiring survivors this pass argues rather than kills

**L5 and L6 are TLS-only.** L5 hands `with_rate_floor` a fresh
`SocketProgress` instead of the connection's; L6 moves `CountingStream` from
below the TLS handshake to above it, which is the exact inversion ADR-0024
exists to prevent. Both are invisible over plaintext: with no TLS layer
there is nothing between the counter and the socket, so a counter in the wrong
place counts the same bytes, and a client that is cut is cut either way. Telling
them apart needs a TLS connection whose plaintext buffer is full while the
socket drains -- #333's shape, which `src/idle.rs` and `src/throughput.rs` both
have unit tests for and no end-to-end test reaches. Filed as **#435**, with
L28, rather than argued away: these are a missing test, not an unobservable
line.

**L28 is unreachable from an in-process test.** `run` builds the per-target
client table and installs it; it also binds two listeners and blocks, so no
test in the crate calls it. The table itself is held (L10, L11), and the
install is not. The tests that do exercise `run` spawn the binary, and none of
them has a TLS upstream. Also #435.

### `src/selection.rs` — six further faults (`Chosen::failover`, #413)

The first pass's eleven faults were written against `Rotation` and `Cursor`;
`Chosen::failover` arrived afterwards with #413 and ADR-0022, and this is its
first fault pass. It is the riskiest new behaviour in 0.3.0 by the owner's own
scoping note on #401: it decides when a request may be spent on another target,
and ADR-0022 draws a line -- a connect failure fails over, a target that
accepts and then stalls does not -- which is the kind of line a fault pass
tests well.

Five of six were caught by the module's own unit tests, which #413 wrote
alongside the method. The one survivor is a second-order property that nothing
in the gateway reaches -- and establishing that took two runs, which is the
subject of the note after the table.

| # | Claim | Fault | Caught by |
|---|---|---|---|
| S12 | a single-target upstream has no fail-over, so a refused connection is answered as it was before ADR-0022 | `if len < 2` becomes `if len < 1` | `a_single_target_has_nowhere_to_fail_over_to` |
| S13 | the fail-over target is a *different* target from the one that failed | `(self.position + 1) % len` becomes `self.position % len` | `a_failover_moves_to_the_next_target`, `a_failover_never_names_the_target_it_came_from` |
| S14 | the successor wraps, so the last target fails over to the first | `(self.position + 1) % len` becomes `self.position + 1` | `a_failover_moves_to_the_next_target`, `a_failover_never_names_the_target_it_came_from` |
| S15 | the fail-over carries its own position, so a further fail-over moves on again | the new `Chosen` keeps `position: self.position` | **survived** -- see the note below |
| S16 | the chosen position travels with the chosen target | `choose` builds its `Chosen` with `position: 0` | `a_failover_moves_to_the_next_target`, `a_failover_never_names_the_target_it_came_from` |
| S17 | the fail-over names a target out of the chosen upstream's own list, at the successor position | `targets.get(position)` becomes `targets.first()` | `a_failover_moves_to_the_next_target`, `a_failover_never_names_the_target_it_came_from` |

**S15, argued.** The position a fail-over carries is only ever read by a
*second* fail-over from the same `Chosen`, and nothing performs one: ADR-0012
fixes the budget at a single extra attempt and ADR-0022 spends it, so
`src/lib.rs`'s loop calls `failover` at most once per request and the position
it returns is never read again. The field is set correctly because the type has
no way to express "a position that must not be used", not because anything
observes it. It becomes load-bearing the moment a second attempt is allowed,
which is 0.4.0's health machine (#405), and it is cheap insurance until then.
Unkillable for want of a caller rather than in principle.

**And S15 is why a caught verdict naming one unrelated test is suspect.** Its
first whole-suite run came back **caught**, naming
`tls_upstream_tests::a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`.
That test configures a single target, and a single-target upstream never calls
`failover` at all -- S12 is the fault that says so. A fault that cannot reach a
test cannot be killed by it, so the verdict was re-measured, and chasing it
found a bug in **this pass's own tests**.

`TlsUpstream`'s label names a temporary directory holding that fixture's CA
file, and its `Drop` removes the directory. Every label in
`tests/tls_upstream_tests.rs` is distinct for that reason. The test this pass
added for F1 reused `"trusted"`, which the test above already had, so the two
fixtures shared one directory and whichever finished first deleted the other's
roots: the gateway could not then trust its upstream and answered `502` where
the test asserts `200`. Either test passes alone, which is what made it look
like a flake under load; it was filed as one (**#437**) and that issue is now
closed with the real diagnosis. The fix is one word, in this change, and with it
applied S15 was re-measured properly: the whole suite, with the fault in place,
568 tests, nothing red.

The cost was not the one failing test. A mutation run reports **caught** when
*any* test fails, so for several hours the collision converted survivors into
kills -- S15 and, later, all five of the `cargo mutants` sweep's survivors,
every one of them naming only that test. Each was re-measured for one reason:
the witness made no sense. The rule this pass adds to the Method section is
therefore: a caught verdict whose witness list is a single test that has no
path to the mutated line is not a result, it is a re-run. It found this pass's
own bug, which is the strongest argument for it available.

**What this does not cover.** Whether the handler fails over at the right
moment is `src/lib.rs`'s decision, not this method's -- `failover` answers only
*where to*, as its own documentation says. Those faults are L19 to L25 and
L27 below.

### Each new test, against the fault it exists for

A test written to kill a mutant is worth nothing until the mutant has been put
back and seen to kill it. Each row below was verified that way: the fault
re-applied to the tree with the new test in it, the run repeated, and the
failure read to check it names this test and fails for the stated reason rather
than by compiling differently or timing out.

| Fault | The test written for it | Re-applied, with the test in the tree |
|---|---|---|
| T1 | `wrapping_a_response_is_what_arms_the_floor` | fails, with 1 other |
| T2 | `dropping_a_response_is_what_disarms_the_floor` | fails alone |
| T8 | `a_window_is_met_at_exactly_the_required_count` | fails, with 1 other |
| T10 | `a_response_written_without_a_flush_is_still_measured` | **survives it** -- argued, not a gap |
| T13 | `a_counter_at_the_wrap_still_credits_its_window` | fails alone |
| T17 | `an_idle_connection_does_not_shorten_the_next_response` | fails alone |
| T20 | `time_the_gateway_spent_waiting_is_not_charged_to_the_client` | fails alone |
| T23 | `a_window_is_met_at_exactly_the_required_count` | fails, with 1 other |
| T30 | `a_window_ends_on_time_after_a_spurious_wake` | fails alone |
| X1 | `a_write_that_failed_is_not_relabelled_as_a_slow_client` | fails, with 1 other |
| X3 | `a_response_written_without_a_flush_is_still_measured` | fails, with 4 others |
| L1 | `the_serve_wiring_cuts_a_client_that_trickles` | fails alone |
| L2 | `the_serve_wiring_cuts_a_client_that_trickles` | fails alone |
| L3 | `the_serve_wiring_cuts_a_client_that_trickles` | fails alone |
| L4 | `the_serve_wiring_credits_the_socket_against_the_write_deadline` | fails alone |
| L9 | `the_serve_wiring_bounds_the_keep_alive_wait` | fails alone |
| L16 | `the_serve_wiring_cuts_a_client_that_trickles` | fails alone |
| L17 | `a_head_request_is_logged_as_forwarded` | fails alone |
| L23 | `a_streaming_response_holds_its_permit_until_the_body_ends` | fails alone |
| L26 | `the_serve_wiring_cuts_a_client_that_trickles` | fails alone |
| F1 | `a_targets_own_client_keeps_the_configured_header_deadline` | fails alone |

One row did not fail, and finding that out is what this table is for. T10 is
the grace-window initialiser in `RateMeter::new`; the two tests written for the
gap it pointed at both pass with it applied, because `observe` overwrites that
field on the first look at every armed response. The gap was real and is now
covered; the fault that found it is unkillable. Had the table not been built,
the register would have claimed a kill that does not exist.

Two further tests here are deliberately not kills.
`the_serve_wiring_leaves_a_trickling_client_alone_with_no_floor` is the control
for the test above it: it shows that the cut comes from the floor and not from
anything else in the stack, and ADR-0023's "off by default, and off means
absent" is the claim it holds. `a_steady_client_below_the_floor_is_cut`
duplicates `a_window_is_met_at_exactly_the_required_count`'s kill of T8, and is
kept because the two reach it from opposite ends -- one through a socket at a
fifth of the floor, the other by driving the meter at the exact boundary -- and
because a reader looking for "what happens to a client that is merely slow"
should find a test named for it.

### The `cargo mutants` sweep over `src/selection.rs` and `src/idle.rs`

The first pass's thirty faults over `src/idle.rs` and eleven over
`src/selection.rs` were written against *claims*: each one asks whether some
sentence in the source or an ADR is held by a test. A generated sweep asks a
different and smaller question -- whether each individual operator, comparison,
return value and call can be changed without anything noticing -- and it asks
it everywhere, including in the places a reader would not think to look. #401
asks for both because the two find different things, and the sweep is the half
no reasoning can substitute for.

What it was run as, both tiers, from the worktree root with `TMP` and `TEMP` on
the drive with room:

```
cargo mutants --file src/selection.rs --file src/idle.rs --all-features \
  --cargo-test-arg=--lib -j 2 --jobserver-tasks 8 \
  --timeout 120 --build-timeout 900 --output <out>
cargo mutants --file src/selection.rs --file src/idle.rs --all-features \
  --iterate -j 1 --jobserver-tasks 8 \
  --timeout 900 --build-timeout 900 --output <out>
```

The second tier is the same run with `--iterate`, which re-tests only what the
first tier left alive, against the whole suite rather than `--lib`. That is the
hand pass's two tiers in the tool's own terms, and for the same reason: a
`--lib` survivor is not a survivor. `-j 1` on the second tier because the suite
has load-sensitive tests in it, and a baseline that fails under concurrency
costs the whole run (section 10, and #437).

**It did not finish, and that is the first thing to say.** The harness running
the session stopped it when the machine ran critically low on memory, 89
mutants into 178. That is not a failure of the run and nothing in its log is
wrong; it is 89 real outcomes and 89 untested mutants. All 89 are in
`src/idle.rs`; `src/selection.rs`'s 22 were never reached, and the second tier
never started. The temporary trees were removed afterwards, which put the drive
back from 98 GB free to 110.

| | tier 1, `--lib` |
|---|---|
| tested | 89 of 178 |
| caught | 19 |
| **missed** | **13** |
| timeout | 9 |
| unviable | 48 |

The 48 unviable are not a finding. They are the generator offering edits that
do not compile -- 36 of them are variations on
`replace GatedBody::poll_frame with Poll::from_iter([None])` and its siblings,
one per shape the return type might have taken. A hand-written pass never
produces those, and reading past them is most of what reading a sweep is.

### What the sweep found that the hand pass did not

The 13 survivors are two findings, not thirteen.

**Eight of them are one unreachable constant.** `due(start, idle)` saturates
instead of overflowing, and its fallback is a `FAR` of
`60 * 60 * 24 * 365 * 30` seconds. Every `*` in it can become `+` or `/` with
the suite green. This is #401's own example of unkillable in principle, arrived
at mechanically: the fallback is only reached when `start + idle` overflows an
`Instant`, which needs an `idle` of centuries, and the branch exists so that
such a value produces a far-future deadline rather than a panic. Thirty years
and nine minutes are both "far enough". No test can reach the line, and no
assertion could distinguish the results if one did. Argued, not filed.

**Five of them are the two body wrappers' pure delegations**, and these are a
real gap. `GatedBody` and `GatedResponse` each forward `is_end_stream` and
`size_hint` to the body they wrap, and nothing asserted either, on either. They
are not cosmetic: `is_end_stream` forced to `true` tells the HTTP layer there
is nothing more to read, and `size_hint` replaced by its default turns an exact
length into an unknown one, which is what decides whether the upstream is told
a `Content-Length` or sent a chunked body. Closed by
`the_gate_wrappers_report_the_body_they_wrap`, a unit test that checks both
wrappers against a body of known shape, because the sweep's point here is that
the two wrappers are the same code written twice and a test on one says nothing
about the other.

**The nine timeouts are #428, and they name a seventh test for it.** Every one
is a deadline mechanism disabled -- `ReadIdleGate::is_suspended` forced,
`IdleTimer::expired` forced, `GatedResponse`'s `Drop` removed -- and every log
ends the same way: the lib suite reaches its end with everything else green and
then stops, with three tests parked. Two of the three are in #428's list of
six. The third,
`a_body_nobody_has_asked_for_does_not_run_the_read_deadline`, is not, and the
reason it was missed is that it is **both shapes in one test**: its first half
wraps a read in `tokio::time::timeout` and asserts it is still waiting, and its
second half, after `gate.body_awaited(true)`, awaits a read bare. A test whose
name reads like a "must keep waiting" one hangs for the same reason as the six.
This is posted on #428, with the four line numbers, as a regression check for
whenever it is fixed.

### What the sweep has not settled, and why

By this register's own method a `--lib` survivor is not a survivor: the whole
suite has to agree. For the eight `FAR` mutants that does not matter, since no
suite can reach the line. For the five delegation mutants it does, and **it is
still outstanding.**

The first attempt at it is the story the `src/selection.rs` section tells.
Re-applied one at a time against the whole suite, they came back: survives;
caught by one test, then survives on a re-run with nothing changed; caught by
that same one test twice; caught by it; caught by it and by one more. The one
test was always
`a_request_reaches_a_tls_upstream_trusted_through_its_ca_file`, which none of
the five can reach, and chasing that is what found the CA-file label this
pass's own new test had collided with. The collision is fixed, but the
re-measurement after the fix was cut short: the session's harness stopped it
when the machine ran critically low on memory, having completed only the
`Chosen::failover` re-run that confirms S15 survives.

So the five are reported as narrow-tier survivors and closed by a unit test.
That is the right answer regardless: a `--lib` test holds the claim directly
rather than through four layers of HTTP, it is immune to anything happening in
the integration fixtures, and it documents a delegation that two separate
wrappers had got right only because nobody had touched them. What is left for
the next pass is the question "would an integration test have caught these
anyway", which is worth an answer and is not worth a guess -- together with the
89 mutants this run never reached.

Each of the five was re-applied with the new test in the tree, as every other
kill in this section was, and the narrow tier settles them cleanly because it
never runs the flaky file:

| Mutation | `cargo test --lib`, with the test in |
|---|---|
| `src/idle.rs:164` `is_end_stream -> true` | 280 passed, 1 failed: `the_gate_wrappers_report_the_body_they_wrap` |
| `src/idle.rs:164` `is_end_stream -> false` | the same, and only that test |
| `src/idle.rs:168` `size_hint -> Default::default()` | the same |
| `src/idle.rs:208` `is_end_stream -> false` | the same |
| `src/idle.rs:212` `size_hint -> Default::default()` | the same |

One test, five mutants, no other test disturbed.

### The `mutants.out` in the repository root is not this sweep

Anyone picking this work up will find `mutants.out/` at the top of the working
copy and should not read it as #401's sweep. It is not, and three things say so
without having to trust anybody's account:

- `mutants.out/lock.json` gives `start_time: 2026-12-10T03:15:35Z`, five days
  before this section and **three days before** the hand pass above began. It
  cannot have been contaminated by the hand pass, which is the failure mode the
  testing strategy's fifth face describes -- that one is a sweep started *while*
  a fault is applied, and the timestamps rule it out here.
- every one of its 123 mutants is in `src/config/validation.rs`. This sweep's
  scope is `--file src/selection.rs --file src/idle.rs`. There is no overlap at
  all.
- its logs record
  `cargo test --verbose --package=connduit@0.2.1 --lib --test config_tests`.
  That is the 0.2.1 package, and that is the exact scope this file's Method
  section names as the cause of #349's 44% over-report: four of that campaign's
  nine survivors were killed by integration tests the scope excluded.

So it is the #349 `validation.rs` campaign, already recorded against that
issue, run on a tree two minor versions back with a scope known to
over-report. Its nine `missed` and three `timeout` entries are **not** twelve
open gaps in 0.3.0: at least four of the nine are the known false survivors, and
nothing has re-run it at full scope. Re-running it is worth doing and is not
#401 -- #401's sweep scope was settled by the owner on the issue, and
`validation.rs` is not in it. Filed as **#436**, with the twelve entries
copied out, rather than folded in here.

The directory is gitignored, so none of it was ever at risk of being committed.

### What this pass does not cover

**The real-socket case, again.** The first pass said it and it is still true:
paused time cannot reproduce a backpressured real socket, and pacing one needs
wall-clock sleeping, which `AGENTS.md` section 8 forbids. What is new here is
that the floor's window is a **fixed ten seconds**, so an end-to-end cut costs
twenty seconds of wall clock per test whatever the sleeping rule says. That is
the single constraint that shapes every wiring test in this pass: the only way to
drive `serve_connections` end to end was a listener handing out a
`DuplexStream`, because an in-memory connection can run under a paused clock
and a `TcpStream` cannot.

**A real upstream under a paused clock -- which cannot be done.** Two tests here
need a forwarded response rather than a locally generated one, for two
independent reasons: the chain they cover runs from the request extension
through `forward` to the exchange, and a response small enough to be generated
locally is one hyper buffers whole and drops, which disarms the floor before
the socket has taken a byte. `reqwest` has no in-memory transport, so the
upstream has to be a real socket -- and a paused clock cannot be combined with
one. With no runnable task the runtime polls the I/O driver once with a zero
timeout and then advances the clock to the next timer, so a loopback round trip
of a hundred microseconds loses the race against `upstream_connect` every time,
however far out it is set: auto-advance jumps *to* the timer. The tests
therefore do their round trip in real time and call `tokio::time::pause()` once
the response head's first byte has reached the client, at which point the
earliest timer left is the floor's own window. That boundary is the one fragile
assumption in this change. It is narrow -- it holds as long as no upstream
deadline is pending after the response head, which is what `upstream_ttfb`
means -- and it is one-sided: a jump landing during the upstream's body read
can only close a window early, which makes the floor cut *sooner*, the
direction the assertion already expects. The control test, with the floor off,
has no such timer at all.

**Cross-thread ordering.** Unchanged from the first pass: the paused-clock
tests here are single-threaded, so a fault that is a race rather than a
sequence is not in this set.

**The equivalence of two counters.** One survivor (L5) is "the floor and the
write deadline read the same counter". Telling the shipped wiring from one that
hands the floor a counter nothing feeds needs a response that spans two windows
while the client keeps up -- an upstream streaming across twenty seconds of
virtual time. The claim is held at the unit level, by `with_rate_floor` taking
the counter as an argument rather than reading it back out of the stream
(ADR-0025 says why in those words) and by X5 and X6, which are caught. It is
not held at the wiring.

### Remaining after this pass

- **The faults caught only by a hang.** The first pass had four (I8, I17, I23,
  I30); this pass adds L21, which spins the fail-over loop for ever and is
  detected by a run that never finishes rather than by a failing assertion.
  All five are worth re-running once #428 is done, as the check that the fix
  works.
- **#428 itself.** Every new "must be cut" test in this change is wrapped in
  `tokio::time::timeout`, so it fails rather than hangs; the six existing ones
  are unchanged and are still #428.
- **L5, L6 and L28** are filed as **#435**: two of them need an end-to-end TLS
  connection through `serve_connections`, and the third needs a binary-level
  test with a TLS upstream behind a per-target `ca`. None of the three is a
  defect; all three are a line of wiring that nothing in the suite can reach.
- **The `src/idle.rs` faults the first pass could not kill** (I9, I11, I14,
  I27) are unchanged. I9's argument is now reinforced rather than weakened:
  this pass found its exact twin in `RateMeter::new` (T9) and the same
  structural reason holds.
- **`src/config/validation.rs`** has a sweep of its own waiting, filed as
  **#436**. It is not in #401's scope and the run that raised it is not this
  pass's; the sweep section says why in detail.
- **The sweep's other 89 mutants.** It was stopped at 89 of 178 when the
  machine ran out of memory. `src/selection.rs`'s 22 were never reached and
  the second tier never started, so what is recorded is tier 1 over
  `src/idle.rs` alone. Finishing it is a re-run of the same two commands, and
  with `--iterate` it will skip what is already caught.
- **The five delegation survivors want a full-tier confirmation.** The unit
  test closes them either way; what is missing is the answer to "would an
  integration test have caught them anyway". The run that would have answered
  it was stopped by the same memory pressure that stopped the sweep, after
  confirming only S15.
- **L27 has not been re-measured** and should be before it is believed. Its
  only witness is the suite's one load-sensitive test, against a fault that
  cannot affect what that test measures -- the same shape as S15, which was a
  flake. The machine was committed to the sweep when this was noticed.
- **Nothing is owed for #437.** It was filed as a flake in
  `tests/tls_upstream_tests.rs` and closed once the cause turned out to be a
  CA-file label this pass's own new test shared with an existing one. The fix
  is in this change. What it leaves behind is a reading note rather than a
  task: the first suspect for "flaky under load" in a file of fixtures is a
  fixture two tests share, not the load.
- **The witness names for this pass's narrow-tier kills are thinner than the
  first pass's**, and the reason is a process failure rather than a technical
  one. The machine was reset between the pass and the write-up, taking the
  scratch directory with it. The fault definitions and the drafted tests were
  recovered from the session transcripts; the per-fault result files were
  generated rather than written by hand and could not be. Where a row reads
  **caught** with no test named, the verdict is carried from the original run
  and the witness was not recovered. No verdict was invented to fill a gap:
  every row with a name has it from a run whose output is in the result files
  this section was generated from. The lesson for the next pass is to write
  the result file somewhere durable as it goes.
