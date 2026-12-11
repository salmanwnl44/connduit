# Performance baseline: v0.3.0 against the v0.2.1 tag

**Status:** Evidence
**Issue:** [#402](https://github.com/salmanwnl44/connduit/issues/402) (M06-03)
**Harness:** [`scripts/perf`](../../scripts/perf) — `node scripts/perf/baseline.mjs`
**Date:** 2026-12-11

This document records one measurement and the method behind it. It is not a
performance claim about connduit, and nothing in `README.md` or `CHANGELOG.md`
quotes a number from it: `AGENTS.md` requires a benchmark before a performance
claim, and this benchmark does not support one.

---

## 1. The result first

| Question | Answer |
|---|---|
| Did v0.3.0's request-path work cost throughput against v0.2.1? | **No measurable difference at this machine's noise floor**, in either direction, at one route or at 201 |
| Did it cost memory? | No. At 201 routes it **saves** about 40% of resident memory under load, reproduced in three independent experiments |
| Is M01's per-request route-table copy gone? | **Yes, with evidence.** See section 5 |
| Does the multi-target path cost anything? | Nothing established. Rotation leans about 10% slower on seven of eight repetitions, which is worth one clean re-measurement and is not a regression against anything v0.2.1 could do. See section 6 |
| Any regression? | **None found against `v0.2.1`.** The only figure leaning the wrong way is rotation's own cost, on a capability `v0.2.1` does not have |

The honest headline is the second row of that table and the first word of the
first: on this machine, throughput differences below roughly ±50% in a
five-second window cannot be distinguished from the machine itself. The memory
figure survived anyway, because memory is not a timing measurement.

---

## 2. What was measured, exactly

| | |
|---|---|
| Baseline | `v0.2.1`, commit `cc4970517b4c` |
| Current | `4e4ee44b90e6` — `main` at the time of the run, after #371, #377, #378, #387, #373, #384, #385, #417 and #382 |
| Preview | `fb892bfb1cdd` — a **local, unmerged** merge of #412 and #411 (and, through #412's branch, #408's rotation) onto `4e4ee44b90e6`. See the warning in section 6 |
| Build | `cargo build --release --locked` (`lto = "thin"`, `codegen-units = 1`) for each revision, each in its own git worktree and target directory |
| Machine | Windows 11 26300, 13th Gen Intel Core i7-13650HX, 20 logical cores, 23.6 GiB, AC power, Balanced power plan |
| Toolchain | rustc 1.100.0 |
| Load generator | `oha` 1.17.0, four worker threads, **on the same machine** as the gateway and the backend |
| Backend | A Node HTTP server returning a 61-byte JSON body over keep-alive |
| Request | `GET /hot/ping/benchmark/route`, no body, 50 connections, HTTP/1.1 plaintext, loopback |

`main` moves several times a day in this repository. The current side is named
by commit on purpose: "current `main`" would be false within the hour — and it
already is. While this measurement ran, merge train #422 landed #408
(round-robin rotation), #419, #383 and #386, so `main` is now `f84992f` and
the measured current side, `4e4ee44b90e6`, is three merges behind it.

That matters in one place and not elsewhere. The `single` and `routes200`
comparisons are about M01's snapshot handle, which is in `4e4ee44` and
unchanged by #422. The rotation figures in section 6 were taken with rotation
coming from the preview merge rather than from `main`; #408 is the same commit
in both, but **the numbers describe `4e4ee44` plus the preview, not
`f84992f`**. Section 6's 7-of-8 lean is the one thing in this document worth
re-measuring against `f84992f` on a quiet machine before the release.

### What else the machine was doing

This matters more than any figure below. The repository's merge queue and a
second agent session were building and testing on the same machine for most of
the day. The harness samples what the operating system says every core is
doing, before the run and again in the gap before every repetition, and puts
both in its report:

| Run | Started (UTC) | Revisions | Background CPU, all cores | Verdict |
|---|---|---|---|---|
| A | 09:58 | `v0.2.1`, `cebf5ae` | 95.8% at the start, falling to 10.4% | Reported as a noise reading, not as a measurement |
| B | 10:06 | `v0.2.1`, `cebf5ae` | 19.4% at the start, pinned at 100% for the whole `routes200` block | Usable, and the only run that resolved a throughput difference |
| C | 10:42 | `v0.2.1`, `4e4ee44`, preview | 19.6% at the start, 66–95% median per scenario | Usable, and only because the comparison is paired |
| D | 11:09 | `4e4ee44`, preview | 52.0% at the start, 44–96% per scenario; started with `--allow-busy` | Usable for the paired rotation question only |

Runs A and B measured `cebf5ae`, the commit `main` sat at before #377, #382,
#384, #385 and #417 landed; run C re-measured the current side at `4e4ee44`
after they did. The three agree on the memory finding, which is why all three
are quoted for it.

Windows Defender real-time protection and the Windows Search indexer were
enabled throughout; no browser or IDE build of mine was running. A single
earlier probe, taken when the machine happened to be quiet, measured the
backend alone at 44,518 req/s; the same probe half an hour later measured
8,545 req/s. Nothing about the gateway changed in between. That factor of five
is the thing this document is organised around.

---

## 3. Method, and why it is shaped this way

The naive shape — measure A, then measure B, compare — does not work here. The
first attempt produced a control measurement (straight to the backend, no
gateway) with a 44% spread, and in one repetition the gateway appeared faster
than the backend it was proxying to. So:

1. **Every revision's gateway runs resident at the same time**, each on a port
   the operating system assigns, and the measurement windows alternate between
   them seconds apart instead of minutes apart. An idle gateway costs no CPU.
2. **Each repetition is preceded by a control window** straight to the backend.
   It bounds the measurement from above — the backend is the ceiling here, not
   the gateway — and its spread is the machine's noise floor, reported next to
   every table.
3. **The comparison is paired.** Each repetition yields its own difference
   between two revisions. The report gives the median of those differences, the
   range of them, how many repetitions fell on each side of zero, and whether
   all of them agreed on the direction. Whatever the machine was doing during a
   repetition is in both halves of that repetition's pair.
4. **A difference that straddles zero is reported as no difference.** Not as a
   small difference, not as a trend.
5. **The harness refuses to start when the machine is already busy** (over 30%
   background CPU by default). Run A would not have been allowed to start under
   the rule that run A caused to exist.
6. **Memory is measured in its own window**, after the throughput windows, at a
   higher connection count, sampling resident memory every 250 ms. Sampling
   spawns a process each time, which has no business inside a throughput
   window.

Eight repetitions of a five-second window per revision per scenario, three
memory repetitions of eight seconds at 200 connections.

### Scenarios

| Scenario | Configuration | Why |
|---|---|---|
| `single` | One upstream, one target, one route | The only honest comparison against v0.2.1, which cannot express anything else |
| `routes200` | 201 routes, traffic on one of them | Whether per-request work scales with the size of the route table |
| `targets2same` | One upstream, two targets, **one backend process** behind both | What rotation costs the gateway |
| `targets2` | One upstream, two targets, two backend processes | The realistic shape — and a trap, see section 6 |

**The `routes200` design is the load-bearing one.** The hot route is an
`exact` route whose path is the longest in the table. `RouteTable::new` sorts
by descending path length and `route_for` scans for an exact match first, so
the hot route is found at the first comparison however many routes follow it.
Lookup cost is therefore held constant and **table size is the only variable**.
Without that, a slower result at 201 routes would just mean "matching 201
routes takes longer than matching one", which nobody needed a benchmark to
learn.

---

## 4. Single target: the noise floor

One upstream, one target, one route — the shape v0.2.1 can express.

| Revision | req/s (median, range) | Share of control | p50 ms | p99 ms | RSS under load |
|---|---|---|---|---|---|
| `v0.2.1` cc497051 | 18,861 (9,741–35,692) | 80% | 2.10 | 12.76 | 33.4 MiB |
| `4e4ee44` | 17,181 (9,226–40,784) | 86% | 2.09 | 11.86 | 32.1 MiB |

Paired, `4e4ee44` against `v0.2.1`, eight repetitions:

- **Throughput:** median 5.7% higher, per-repetition differences from **-53.7%
  to +246.4%**, five repetitions higher and three lower. No measurable
  difference.
- **p50:** median 4.3% higher, differences from -50.0% to +71.8%. No measurable
  difference.
- **p99:** median 4.5% lower, differences from -91.0% to +183.0%. No measurable
  difference.
- **Resident memory:** median 3.9% lower, differences from -4.9% to -1.1%, all
  three repetitions agreed. Real but tiny, and not reproduced in run B, which
  put it at 1.9% lower with the repetitions disagreeing.

Run B, on a quieter machine, is the better calibration of the same question:
median **+0.3%** throughput, per-repetition differences from **-69.4% to
+58.5%**, four repetitions each way.

**Read that range before reading anything else in this document.** A
five-second window at 50 connections on this machine cannot resolve a
throughput difference smaller than about half the value being measured.
Anybody who later benchmarks this project on a developer machine and sees a
20% "improvement" from a single pair of runs has measured the machine.

---

## 5. 201 routes: M01 is settled, by memory rather than by time

M01's exit criterion was that "a benchmark or allocation count shows the
per-request route-table copy is gone". Before M01, `AppState` held
`routes: RouteTable` (an owned `Vec<Route>`, each `Route` owning three
`String`s and a `Vec<Method>`) and an owned `HashMap` of upstream overrides;
axum clones the state twice per request, so **every request deep-copied the
whole route table twice**. After M01 both fields are behind an `Arc` and a
clone is two atomic increments.

A per-request copy of a 201-entry table has two signatures: time, and
transient memory. The second one came through the noise cleanly.

### Resident memory under load, 200 connections, 201 routes

| Revision | Run A | Run B | Run C | Paired difference (3 repetitions each run) |
|---|---|---|---|---|
| `v0.2.1` cc497051 | 54.7 MiB | 53.4 MiB | 53.3 MiB | — |
| current (`cebf5ae` in A and B, `4e4ee44` in C) | 32.1 MiB | 32.7 MiB | 32.3 MiB | **-39.4%, -38.7%, -39.7%** |
| preview fb892bf | — | — | 32.0 MiB | **-40.0%** |

Every repetition of every run agreed on the direction, and the per-repetition
range is narrow (-40.3% to -35.6% across all three runs). For comparison, in
the `single` scenario the same measurement shows 33.4 MiB against 32.1 MiB —
no meaningful difference. **The gap appears when, and only when, the route
table is large**, which is the signature of the per-request copy, and it is
gone.

Idle resident memory, before any load, is around 19–27 MiB for both revisions
in both scenarios: the 21 MiB difference exists only while requests are in
flight. That is what a transient per-request allocation looks like from
outside the process.

### Throughput at 201 routes: suggestive, not established

| Run | Background CPU during the block | Paired throughput, current against `v0.2.1` |
|---|---|---|
| B | pinned at 100%, constant | **+32.2%**, range +9.2% to +55.0%, **8 of 8 repetitions agreed** |
| C | 66% median, 29–100%, variable | +5.1%, range -71.4% to +65.6%, 5 of 8 higher |
| A | 95.8% at the start, variable | -10.2%, range -47.8% to +62.9%, 5 of 8 lower |

Run B is the only one of the three that resolved it, and it did so
unanimously, with p50 latency agreeing (median -29.7%, all eight repetitions,
range -56.8% to -7.9%). Note which run that was: the one where the background
load was high but **steady**. The enemy of this measurement is variance in the
interference, not its level.

Two of three experiments could not resolve the throughput difference, so this
document does not claim one. The claim it does make is narrower and sufficient
for M01: **the per-request copy is measurably gone**, on the memory evidence,
which reproduced three times out of three.

### The other half of the question this issue asked

#402 exists partly because M01 removes a per-request copy while M03-01 adds an
atomic increment on the same path, and "the net effect is a measurement, not an
argument". The two did not land together, so they were measured separately:

- **M01's removed copy** is in every "current" revision above. Visible in
  memory at 201 routes, invisible in throughput at one route.
- **M03-01's added atomic** is *not* in `4e4ee44`: #408 merged afterwards, in
  merge train #422. It is in the preview, through #412's branch. Its cost is
  therefore the preview-against-`4e4ee44` single-target comparison in section
  6: a four-to-four split, median 4.1% lower, range -42.6% to +60.5%. Nothing
  measurable.

Neither the removal nor the addition is visible in single-route throughput at
this noise floor. The net effect, as far as this machine can see, is that the
request path costs the same as it did at 0.2.1 and allocates far less of it
when the route table is large.

---

## 6. Multiple targets: the cost of a new capability

`v0.2.1` rejects a configuration with two targets, so there is no baseline to
regress against. The comparison that means anything is **single-target against
two-target on the same revision**, which isolates what the target list, the
rotation and the per-target client cost.

> **The preview revision is unmerged code.** `fb892bfb1cdd` is a local merge of
> #412 (clients keyed per target) and #411 (the chosen target in the access
> log) onto `4e4ee44b90e6`, made with `git merge-tree` and never pushed. It was
> not reviewed-and-merged at measurement time, and a reader cannot tell a
> preview SHA from a merged one unless somebody says so, so: this one is a
> preview. Through #412 it also carries #408's rotation, which **has** since
> merged to `main` in #422; #412 and #411 had not at the time of writing. #413
> (cross-target fail-over) and #414 (the throughput floor) conflicted with the
> preview merge and are **not** included. **If any of those commits change
> before release, these figures must be retaken.**

### The trap in the obvious experiment

Configuring two targets as two separate backend **processes** and comparing a
rotating revision against a non-rotating one measured the preview 93% faster in
run C and 71% faster in run D, unanimously across all eight repetitions both
times, with p50 46% and 42% lower. Those numbers are worthless as statements
about the gateway. The backend is the ceiling in this harness — the control
runs only about 1.2–1.3× the gateway's rate — and a revision that rotates
spreads the load over two backend processes while a revision that does not
sends everything to the first. The measurement moved the ceiling, not the
gateway.

The harness therefore has a second scenario, `targets2same`: two target URLs,
**one** backend process listening on both ports. The backend's capacity is held
constant and what remains is the gateway's own cost. Both scenarios ship, and
the trap is documented in the harness so the next reader does not fall into it.

### What rotation actually costs: one backend behind two targets

`targets2same`, eight paired repetitions, background CPU 44–96% throughout.
The rotating revision is the preview; `4e4ee44` carries the target list but
sends every request to the first target. The harness confirms the mechanism
from outside by reading `x-backend` on six sequential requests:

| Revision | Backends that answered | req/s (median) | Share of control | p50 ms | p99 ms | RSS under load |
|---|---|---|---|---|---|---|
| `4e4ee44` | `a, a, a, a, a, a` | 20,846 | 83% | 2.11 | 5.15 | 31.5 MiB |
| preview `fb892bf` | `a, b, a, b, a, b` | 22,252 | 79% | 2.09 | 4.81 | 32.4 MiB |

Paired, preview against `4e4ee44`:

- **Throughput:** median 9.1% lower, per-repetition differences from -22.0% to
  +17.4%, **seven of eight repetitions lower**. The eighth disagrees, so this
  is not established — but it is the one figure in this document that leans
  consistently in the worse direction, and it is the one to re-measure on a
  quiet machine before 0.3.0 ships.
- **p50:** median 10.3% higher, differences from -16.0% to +24.4%, seven of
  eight higher. Same reading: a lean, not a result.
- **p99:** median 3.4% higher, differences from -20.6% to +49.0%, four each
  way. Nothing.
- **Resident memory:** median 2.1% higher, 32.4 MiB against 31.5 MiB, the
  repetitions disagreeing. Consistent with #397's finding of about 33 KiB per
  extra client and no extra descriptors.

Single-target throughput on the same two revisions, measured in the same run,
is a 4-to-4 split (median 4.1% lower, range -42.6% to +60.5%): **per-target
client keying costs nothing measurable when there is one target**.

So the price of the capability, as far as this machine can see it: **nothing
established, with a 7-of-8 lean towards rotation costing something of the
order of 10%.** That lean deserves one clean measurement before release; it
does not deserve a claim today, and it is not a regression against anything,
because `v0.2.1` cannot express two targets at all.

### The same scenario with two backend processes, for contrast

`targets2`, the realistic deployment shape, measured 71.2% **higher**
throughput on the rotating revision in run D, unanimously across eight
repetitions, with p50 42.3% lower; run C put the same comparison at 93.1%
higher, also unanimous. Both figures are in their `report.json` and neither is
a gateway improvement: rotation put half the requests on a second backend
process, and the backend is this harness's ceiling. They are recorded here so
that nobody later quotes one as an improvement — and as a reminder that a
unanimous paired result is only as good as the thing being held constant.

---

## 7. What this measurement does not cover

- **TLS**, on either side. The listener is plaintext and the upstream is
  `http`. The TLS paths are untouched by this measurement.
- **Request bodies, response streaming, chunked transfer, pipelining,
  upgrades, slow clients, and anything past a small-body GET over keep-alive.**
- **Production throughput.** The load generator, the gateway and the backend
  shared 20 cores over loopback, with no network between them, while other
  work used most of the machine. Treat every absolute figure as a floor that
  describes this laptop, and only the paired differences as being about the
  code.
- **Any other machine, kernel, or allocator.** Windows only, one box, one day.
- **Peak memory over a process lifetime.** The memory figures are resident
  memory sampled every 250 ms inside an eight-second window at 200
  connections, which is a steady state and not a worst case.
- **Allocation counts.** A counting global allocator would answer M01 directly
  and in nanoseconds, but `unsafe_code = "forbid"` puts `GlobalAlloc` out of
  reach of this crate, so the question was answered from outside the process
  instead. If an allocation count is ever wanted, it needs its own crate and
  an ADR.
- **File descriptors per target.** Measured already, on #397: zero extra
  descriptors per idle client, and about 33 KiB of memory each.

---

## 8. Reproducing it

```sh
cargo install oha
node scripts/perf/baseline.mjs --rev v0.2.1 --rev <commit> --reps 8
```

The harness builds each revision in its own worktree, caches those builds per
commit, binds no fixed port, and writes `report.md` and `report.json` with
every repetition in it. `scripts/perf/README.md` covers the options and the
rules it follows. It is deliberately **not** a CI job: a timing threshold on a
shared runner would flake, and this repository has 19 required checks that may
not flake. `docs/engineering/QUALITY_GATES.md` already classes benchmarks as
advisory until there is a baseline — this document is that baseline, and it is
advisory.

Run it by hand before a release, or after a change to the request path, and
record what it said. If it is run on a machine that can be made quiet, the
numbers will be better than these; the method will not need to change.
