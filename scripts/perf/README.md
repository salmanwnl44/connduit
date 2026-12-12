# The throughput and memory harness

Two arms of one comparison, one machine, one backend, one run: requests per
second, p50 and p99 latency, and resident memory at a steady connection count,
each reported with the spread across repetitions. An arm is one resident
gateway — a binary and the configuration it was started with — and the two
arms are either two revisions of connduit or two configurations of one
revision, whichever `--pair-axis` says.

It exists because a release that changes the request path has to answer "did
that cost anything?" with evidence rather than with an argument, and because
the answer is only worth having if it comes with the uncertainty around it.
The first use was #402: v0.3.0 against the `v0.2.1` tag. The second was #425:
one target against two, on one revision, with the target count as the paired
axis. The findings are in
[`docs/engineering/PERFORMANCE_BASELINE.md`](../../docs/engineering/PERFORMANCE_BASELINE.md).

## Run it

```sh
cargo install oha                 # once; the load generator
node scripts/perf/baseline.mjs    # v0.2.1 against HEAD, three runs
```

Node 20 or later, a Rust toolchain, and [`oha`](https://github.com/hatoo/oha).
It binds no fixed port: every listener's port is asked of the operating system
at startup and named in the report. (The first version of this harness used
fixed ports in the 18080 range and its resident gateways blocked
`tests/security/log_contract.rs`, which hardcodes `127.0.0.1:18081`. A
measurement harness must not be able to break the test suite.) A full default
run is about twelve minutes, most of it two release builds; the builds are
cached per commit, so a second run is about six.

Useful options — `node scripts/perf/baseline.mjs --help` lists them all:

```sh
# a quick look
node scripts/perf/baseline.mjs --reps 3 --window 3 --mem-duration 4

# the uncommitted working tree against the baseline
node scripts/perf/baseline.mjs --rev v0.2.1 --rev worktree

# any two revisions, including local branches
node scripts/perf/baseline.mjs --rev v0.2.0 --rev v0.2.1 --scenario single

# what rotating over two targets costs, on one revision, paired (#425)
node scripts/perf/baseline.mjs --pair-axis scenario --rev <commit>
```

Results land in `report.md` and `report.json` under `--out` (by default
`<tmp>/connduit-perf/results`), together with each gateway's log and the
generated configurations. Nothing is written into the repository.

## What it measures

| Scenario | Configuration | What it is for |
|---|---|---|
| `single` | one upstream, one target, one route | The honest baseline comparison: it is the only shape `v0.2.1` can express |
| `routes200` | 201 routes, traffic on one of them | Whether per-request work scales with the size of the route table |
| `targets2same` | one upstream, two targets, **one** backend process behind both | What the target list, the rotation and the per-target client cost the gateway, with the backend's capacity held constant |
| `targets2` | one upstream, two targets, two backend processes | The realistic deployment shape — and a trap: rotation spreads the load over a second backend, and the backend is this harness's ceiling |

A scenario a revision's `connduit validate` rejects is skipped for that
revision and the skip is printed, so `targets2same` and `targets2` report only
on revisions that have the feature.

`routes200` is the load-bearing one for #370. The hot route is `exact` and has
the longest path in the table, so the route lookup finds it first however many
routes follow it: matching cost is held constant while table size is not. A
revision that copies the route table per request loses throughput as the table
grows; one that shares it by handle does not.

Per comparison, every arm's gateway is started and left resident, each on
its own OS-assigned port, and then for each repetition: a short control
measurement straight to the backend with no gateway, then one window per arm,
in an order that alternates between repetitions. Memory comes last and one arm
at a time. An idle gateway costs no CPU, and keeping them all up is what lets
the windows alternate seconds apart instead of minutes apart — which is the
whole reason the comparison survives a busy machine.

## What it pairs: `--pair-axis`

Pairing is the whole method, so what the pair is matters. An arm is one
resident gateway: a binary and the configuration it was started with. The axis
says which of those two the arms differ in; everything after that choice — the
resident gateways, the alternating windows, the shared control, the
per-repetition differences and the direction agreement — is the same code.

| `--pair-axis` | A comparison is | Its arms are | Default |
|---|---|---|---|
| `rev` (the default) | one scenario | one gateway per `--rev` | `v0.2.1` and `HEAD`, over all four scenarios |
| `scenario` | one revision | one gateway per `--scenario` | `HEAD`, `single` against `targets2same` |

```sh
# #402's shape: two revisions, scenario by scenario
node scripts/perf/baseline.mjs --rev v0.2.1 --rev HEAD

# #425's shape: one revision, one target against two to the same backend
node scripts/perf/baseline.mjs --pair-axis scenario --rev <commit>
```

`--pair-axis scenario` exists because of #425. `v0.2.1` cannot express two
targets, so `targets2same` has no revision to be paired against, and reading
it against the same revision's `single` figures from a different scenario means
reading two numbers taken minutes apart with the machine in two different
states — which is the failure mode the rest of this harness is built to avoid.
With the configuration as the axis, both gateways are the same binary, both are
resident, their windows alternate seconds apart, and every repetition yields
its own one-target-against-two difference. The first `--scenario` is the
reference the others are measured against, so the order matters.

The trap documented in the scenario table is still a trap on this axis:
`targets2` as an arm moves the backend, not just the gateway, and the report
says so under any comparison that includes it. Use `targets2same`.

## The honesty rules it follows

- **Repetitions, not a figure.** Every number is the median of the
  repetitions with the range and the spread beside it.
- **The comparison is paired.** Each repetition yields its own difference
  between the arms, measured seconds apart; the report gives the median of
  those differences, the range of them, how many repetitions fell on each side,
  and whether every repetition agreed on the direction. Differences that
  straddle zero are reported as no measurable difference, not as a small
  difference.
- **The order alternates.** Arm order flips between repetitions, so a
  machine that drifts does not drift into one arm's column.
- **It refuses to start on a busy machine.** Background CPU is sampled from
  the operating system before the run, and again in the gap before every
  repetition, and both go in the report. Over `--max-background` (30% by
  default) the harness stops and says so; `--allow-busy` overrides it and is
  recorded in the report.
- **One backend, started once**, shared by every arm and warmed before
  anything is recorded. A cold Node server is several times slower than a warm
  one, and the first measurement would otherwise pay for it.
- **The control is the canary.** Requests straight to the backend bound the
  measurement from above; if the control moves between runs, the machine moved.
- **Memory is measured in its own window**, after the throughput window, so
  that spawning `tasklist` thirty times does not land in the throughput figure.
- **The environment is in the report**: machine, core count, OS, toolchain,
  profile, `oha` version, run shape, and a free-text `--note` for what else was
  running.
- **Uncommitted changes are called out.** `--rev worktree` measures the working
  tree and the report says the numbers describe no commit.
- **Fewer than three runs is flagged** in the report as not a spread.

Resident memory on Windows comes from `tasklist`, as in
`examples/delivery-platform/lab.mjs`; on Linux from `/proc/<pid>/status`,
elsewhere from `ps`. Where it cannot be read the report says `unknown` rather
than a number.

## What it is not

- **Not a test and not a CI job.** It has no pass/fail and nothing gates on it.
  A timing threshold on a shared runner would flake, and a flaky required check
  is worse than no check at all: see `docs/engineering/QUALITY_GATES.md`, where
  benchmarks are advisory until there is a baseline. Run it by hand, before a
  release or after a change to the request path, and record what it said.
- **Not a production number.** The load generator, the gateway and the backend
  share one machine's cores over loopback. The figures compare two arms of one
  comparison with each other and nothing else.
- **Not a profiler.** It says whether something cost throughput, not where.
- **Not `cargo bench`.** A bench target can only build the tree it lives in,
  and the question here is about two different commits of the binary end to
  end, with a real socket, a real backend and a real connection pool. When the
  first in-process micro-benchmark arrives it belongs in `benches/`, next to
  the code it times, and is a different instrument from this one.

## Related harnesses

`examples/delivery-platform` answers whether the gateway *behaves* under load
and past its limits, with checks that pass or fail; its own README says to use
`oha` for any number meant to describe the gateway. This harness is that
sentence, written down and repeatable.
