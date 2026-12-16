# Work Breakdown — CONNDUIT v0.4.0

**Status:** Planning. No implementation issue in this document may start before the decision it depends on is recorded. **As of 2026-12-16 every decision D15-D25 is recorded** (ADR-0027 through ADR-0030), so that condition no longer blocks anything; what remains is §0.1's tag gate, and it binds only behaviour.
**Scope:** v0.4.0 only. Later releases are listed in [ADR-0021](../../architecture/adr/0021-milestone-structure-to-1.0.md) and are out of scope here.
**Theme:** Adaptive resilience — a per-target health state machine, passive signals before active probes, and a DNS policy.
**Milestone structure:** [ADR-0021](../../architecture/adr/0021-milestone-structure-to-1.0.md), the `0.4.0` row.
**Specification:** `versions/connduit-v0.1.0-engineering-pack/DESIGN.md` (normative). The relevant silences are named in section 0.

---

## 0. The two constraints that shape this plan

### 0.1 This release cannot start on `main` until v0.3.0 is tagged

`docs/operations/RELEASE_CHECKLIST.md:77` records that the release workflow
"refuses to build if they fail **or if the tag is not on `main`**", and §3 names
the "tag is reachable from `main`" check in the `gate` job among the items that
were new in v0.2.0. So v0.3.0's tag must
sit on `main`, which means any v0.4.0 behaviour merged to `main` before that tag
exists would ship inside it, labelled 0.3.0.

A release branch is not an escape: a tag on one is not reachable from `main`, so
the workflow would refuse it.

**Therefore:** planning documents, ADRs and issue grooming for this release may
land on `main` now — a planning document inside the v0.3.0 tag is harmless and
arguably accurate, since the planning did happen during 0.3.0. **Behaviour may
not.** It is blocked on the v0.3.0 tag, which only the maintainer can create
(`AGENTS.md` §13 bars an agent from tagging). This is recorded once here rather
than repeated on every issue.

**Corrected 2026-12-16:** this paragraph originally read "**Code may not.**
Every implementation issue in sections 3 to 5 is blocked on the v0.3.0 tag."
~~That conclusion is wider than the premise above it supports.~~ The premise is
that v0.4.0 **behaviour** merged before the tag would ship inside it, labelled
0.3.0. A test-only or CI-only change ships no behaviour -- tests are not in the
binary at all -- so the tag-reachability constraint does not reach it. §5 says
as much about #420 already ("a flaky-suite fix, not a behaviour change"), which
made this document contradict itself.

| Blocked on the tag | Not blocked |
|---|---|
| §§3-4 in full, plus **#330** and **#431** from §5 -- all of it changes what an operator sees | **#420, #428, #435, #436, #438, #450** -- tests and CI only |

Two caveats on the right-hand column, so it is not read as a free pass:

1. The release gates (`RELEASE_CHECKLIST.md` §2) run the suite **on the tag
   commit**, so test churn landing just before a tag adds risk to that tag.
   #450 is a flaky test by definition. This is a judgement about timing, not a
   prohibition.
2. **#438 is arguably better fixed before the tag than after.** A CI job
   resolving dependencies without `--locked`, against a lockfile stale for a
   whole release, is a release-integrity problem, and v0.3.0 is the release it
   was stale through.

### 0.2 The design specifies the feature and almost none of its parameters

Root `DESIGN.md:87-92` still binds, via `CLAUDE.md`:

> "Beyond the v0.2.0 pack — HTTP/2, authentication, general retries, multiple
> targets, health checks, reload, metrics export — is not specified. Do not
> infer it."

Health checks are named in that list. The design mentions the *consequences* of
health state in three places without defining the state itself:

| Where | What it says | What it leaves open |
|---|---|---|
| `DESIGN.md:781-782` | A no-eligible-target response may carry `Retry-After` | No value, and no definition of "eligible" |
| `DESIGN.md:581-586` | Four DNS problems, including "changed records under pooled connections" | No behaviour for any of them |
| `DESIGN.md:571` | Upstream pool idle default of 4 seconds, configurable | Never implemented; see D23 |
| `DESIGN.md:700-704` | A stable-ID change resets that target's state; the target URL is in the reload fingerprint | What "state" means once health exists |

So this release carries **more open decisions than any since 0.3.0's D06-D14**,
and the same rule applies: nothing marked **[DECISION]** may be implemented
until it is answered and recorded in an ADR. The next free ADR number is
**0027**.

### 0.3 Where the code already expects this release

`src/selection.rs:7-18` documents the hook point in its own module docs:

> "Selection has no notion of health. A target that is down keeps its share of
> the rotation until 0.4.0 adds health checking, so with `N` targets and one
> down roughly `1/N` of requests fail."

That comment is this release's acceptance criterion in prose, and it must be
rewritten — not deleted — by M02.

---

## 1. Modules

| Module | Name | Exit gate |
|---|---|---|
| M00 | Decisions and ADRs | Every `[DECISION]` in section 2 is answered and recorded in an ADR; no implementation issue is open against an unanswered decision. |
| M01 | Passive health signals | A target that refused a connection is remembered for a bounded window; a request routed to it during that window does not wait for the same failure again; one request is admitted as a probe. Off or on by a recorded default. |
| M02 | Health-aware selection | Rotation skips an unhealthy target while any healthy target remains; `src/selection.rs`'s "no notion of health" note is rewritten to describe what it now does; with `N` targets and one down, zero requests fail rather than `1/N`. |
| M03 | No eligible target | Every target unhealthy answers `503` with a recorded outcome and a `Retry-After` whose derivation is written down. Reachable in a test only because M01 and M02 exist. |
| M04 | DNS and pool policy | The gap between `DESIGN.md:571` and the code is closed in one direction or the other, with a changelog note if behaviour changes and a superseding note if it does not. |
| M05 | Carried-forward work | Every item in section 5 is closed or re-milestoned with a reason. Nothing from the 0.3.x backlog is lost. |
| M06 | Verification and release | The v0.4.0 gates in section 6 pass with recorded evidence, in the shape §6 of the v0.3.0 breakdown settled on: a table of measurements, not a list of ticks. |

---

## 2. M00 — Decisions and ADRs

Carried over and still open from earlier releases:

| ID | Decision | Blocks | Status |
|---|---|---|---|
| D02a | Named-pipe ACL on Windows under `unsafe_code = "forbid"` | 0.5.0 reload | **Open** — not this release |

New for v0.4.0. The grouping matters: **D15-D18 are one decision wearing four
hats** and should land in a single ADR, because answering any one of them
constrains the others.

| ID | Decision | Blocks | Status |
|---|---|---|---|
| **D15** | **[DECISION]** Which signals mark a target unhealthy? A refused or timed-out *connect* is the uncontroversial one (#324 measured it). Open: do upstream `5xx` responses count, does a TTFB timeout count, and does a TLS handshake failure count? Each is a case where the target answered, so attributing it to the target rather than the request is a claim, not an observation | M01, M02 | **Answered** -- ADR-0027. **`Connect`, `ConnectTimeout` and `Timeout` (TTFB) count; `Tls` and upstream `5xx` do not.** The TTFB case is counted because ADR-0022 explicitly deferred it here and counting replays nothing, which is the asymmetry the whole decision rests on. All three surveyed proxies require an opt-in before a status code counts |
| **D16** | **[DECISION]** The state machine's shape: two states (healthy / unhealthy), or three with a half-open probe state? #324 proposes "answer 502 at once, letting one request through as a probe", which is three states in substance — the probe needs somewhere to live and something to prevent a second probe racing it | M01 | **Answered** -- ADR-0027. **Two numbers and a clock, no third stored state.** A consecutive-failure count and a monotonic `open_until`; the probe is a compare-and-swap on the deadline, which closes the race nginx leaves open per worker |
| **D17** | **[DECISION]** Thresholds and timings: how many failures in what window open the breaker, and how long does it stay open? A count ignores load; a rate needs a denominator and a window. #324 measured a 2 s refused connect on Windows loopback and a 19 ms recovery, so the open window must be short enough that recovery is not delayed by much more than the backend's own | M01 | **Answered** -- ADR-0027. **One consecutive failure, two-second window.** Threshold one is nginx's default and is right here because ADR-0022 already fails the current request over, so exactly one request pays the cost. The window deviates from nginx's 10 s deliberately: with no active probes it bounds how stale a verdict may be, against a measured 19 ms recovery |
| **D18** | **[DECISION]** Is any of this configurable in 0.4.0, and is it on by default? The throughput floor shipped **off by default** (ADR-0023, `min_response_rate = 0`) because it can cut a correct client. A breaker cannot cut a correct client — it changes which target serves it — so the argument for off-by-default is weaker. But it does change behaviour for every existing deployment, which is the argument that moved D23 | M01, M04 | **Answered** -- ADR-0027. **On always, no knob in 0.4.0.** The existing-deployment objection does not apply: multiple targets is v0.3.0 content and v0.3.0 is not released, and a single-target upstream is exempt from leaving rotation, so no deployment that exists today changes its routing. No knob also keeps M01 clear of D25 entirely |
| **D19** | **[DECISION]** The `Retry-After` value for the `503` (#405). `DESIGN.md:781-782` permits the header and names no value. It must be at least D17's open window, or the client retries into the same `503`; the issue already argues for deriving it rather than picking a constant | M03 | **Answered** -- ADR-0028. **The window itself, `2`, rendered from the window constant rather than a literal.** Every deadline is at most one window ahead, so the window is an unconditional upper bound on any remaining time and needs no clock read. **This row understated the design:** `DESIGN.md:797` does not merely permit the header, it requires it "when a meaningful retry delay is known", and ADR-0027 is what makes the delay known -- so the header is now mandatory here. The tighter remaining-time form is rejected *for this release only*, with a written trigger: at a 2 s window and integer `delay-seconds` it can only ever return `1` or `2` |
| **D20** | **[DECISION]** Is "no eligible target" its own `Outcome`, or does it reuse one? #405 argues it is not `CapacityExceeded` — nothing is full, everything is unhealthy. **Note the issue's count is stale:** it says a 17th variant; there are **18** today (`src/telemetry/counters.rs`, verified 2026-12-16), so `NoTarget` would be the **19th**. `Outcome::index` is the discriminant, so a new variant appends rather than groups | M03 | **Answered** -- ADR-0028. **Its own variant, `NoEligibleTarget`, appended as the 19th**, named for `DESIGN.md:781`'s own words rather than the issue's shorter `NoTarget` -- validation rejects an empty target list (`src/config/validation.rs:630`), so the targets exist and are merely ineligible. The decisive argument is operational, not semantic: saturation and all-targets-down demand **opposite** operator responses, and one counter cannot tell them apart. Consistent with ADR-0027 §5, which refused a variant for the lone-target case because that *is* the connect-refused condition |
| **D21** | **[DECISION]** How does health state interact with the connect fail-over that already ships? D06 answered that a connect failure fails over once under ADR-0022's limits, via `is_retryable_stale` (`src/lib.rs:1073`). Once a breaker exists, a failing target should be skipped *before* selection rather than failed over *after* it — so does the fail-over path stay as the second line of defence, or does M02 subsume it? Both is defensible; neither is not | M01, M02 | **Answered** -- ADR-0027. **Both stay.** Counting stops future requests choosing a failing target; fail-over rescues the current one, including the probe. **The citation in this row was wrong twice over:** the predicate is `is_connect_failure`, not `is_retryable_stale` (which is the unrelated stale-pooled-connection check), and `src/lib.rs:1073` is now `host_is_acceptable`. D06 in the v0.3.0 breakdown carries the same error |
| **D22** | **[DECISION]** Does health state survive a reload? `DESIGN.md:700-701` says a stable-ID change resets that target's state and `DESIGN.md:704` puts the target URL in the reload fingerprint — written before health state existed, so "state" meant pooling. 0.5.0 owns the state registry; this release must decide only whether it **records** health as reload-carried state or explicitly defers it, so 0.5.0 inherits a decision rather than a surprise | M01, 0.5.0 | **Answered** -- ADR-0027. **Deferred by name.** Health state is per-process and per-generation; there is no reload in 0.4.0. If 0.5.0's registry does nothing, a reload clears health and the first request to a still-dead target pays one connect cost -- safe, because it errs toward attempting the real connection |
| **D23** | **[DECISION]** The pool idle default (#369). `DESIGN.md:571` says 4 s per upstream, configurable; `build_client_with_roots` (`src/forwarding.rs:269`, the issue cites the pre-0.3.0 line 243) sets `redirect`, `no_proxy` and `connect_timeout` and leaves pooling at reqwest's default of **90 s** — verified 2026-12-16. Implementing 4 s is a behaviour change for every deployment and costs a TLS handshake per re-dial, which the design predates. Either implement it with a changelog note, or supersede `DESIGN.md:571` by ADR | M04 | **Answered** -- ADR-0029. **Keep 90 s; `DESIGN.md:571`'s 4 s is superseded, `:572`'s configurability is not.** The reframing that decided it: §8.3 gives **two** mitigations for one problem and connduit shipped the deterministic one (the retry), so a shorter idle reduces how often that retry fires rather than reducing errors. Cost is certain and universal, benefit conditional on a backend idle connduit cannot see -- and NGINX moved the *other* way in 1.29.7 (March 2026), naming handshake count and TTFB. Also decided: `pool_max_idle_per_host` is **`usize::MAX`** today and must be bounded (feeds #418) |
| **D24** | **[DECISION]** Do changed DNS records retire established connections explicitly, or is the pool idle the whole answer? `DESIGN.md:581-586` defines no behaviour. D23 cannot be answered alone — a short idle may *be* the DNS answer — which is why #369 is milestoned with DNS policy rather than fixed on its own | M04 | **Answered** -- ADR-0029. **Not retired in 0.4.0, and the pool idle is explicitly *not* the answer** -- the idle timer never fires on a connection in continuous use, so staleness is **unbounded**, not 90 s, and is weakest exactly under load. TCP keepalive (on, 15 s) does not help: it detects a dead peer, and after a DNS change the old address is usually still answering. The mechanism NGINX and Envoy use, a maximum connection lifetime, **reqwest 0.12.28 does not expose** -- its HTTP/1.1 pool has only `pool_idle_timeout` and `pool_max_idle_per_host` -- so this is a capability gap, not a preference. Retirement is **#453**, filed separately per #445's own instruction, with four options priced. §8.4's other items are named in/out, and one of them (**resolution failures**) turned out to be **already defined** at `DESIGN.md:778-779` |
| **D25** | **[DECISION]** Validation has **no warning channel**: `validate_config` returns `Result<ValidatedConfig, Vec<ValidationError>>` (`src/config/validation.rs:239`) and there is no `warn!` anywhere under `src/config/` — verified 2026-12-16, which answers the open question #431 asks. So #431 needs one. The issue's own constraint governs: propose the smallest thing that works, not a framework. Whatever shape it takes, M01's "off or on by default" message may want the same channel, so decide it once | M05 (#431), possibly M01 | **Answered** -- ADR-0030. **Warnings are returned beside the config**, carrying the same `field`/`message`/`line` an error carries. What decided it is in the code: `ValidationError.line` starts as `None` and is filled a layer up by `attach_locations`, where the source text is still in scope -- so a `warn!` **inside** the validator cannot produce a located warning, and would print "write_idle is low" beside errors that say "(line 42)". **This row's own premise expired:** ADR-0027 D18 removed M01 as a second consumer the same day ("No knob also keeps M01 clear of D25 entirely"), so one consumer remains and the smallest-thing constraint binds harder. Three public signatures change -- a breaking library change needing a `CHANGELOG.md` entry |

Each bundle is tracked by an issue, and the grouping above is the grouping
filed: **D15-D18, recording D21 and D22 → #443**; **D19, D20 → #444**;
**D23, D24 → #445**; **D25 → #446**. D02a has no issue and no milestone, which
is deliberate — it is 0.5.0's to answer.

**Status, 2026-12-16:** #443 is **answered** by
[ADR-0027](../../architecture/adr/0027-target-health-is-counted-passively.md),
which settles D15-D18 and records D21 and D22. #324 is therefore unblocked as
soon as the v0.3.0 tag exists. #444, #445 and #446 remain open.

**Status, 2026-12-16 (later the same day):** #444 is **answered** by
[ADR-0028](../../architecture/adr/0028-no-eligible-target-is-its-own-outcome.md),
which settles D19 and D20. M00 now has **#445 and #446** left, and neither
blocks the other. #405 is unblocked once #447 is done and the tag exists.

**Status, 2026-12-16 (third entry):** #445 is **answered** by
[ADR-0029](../../architecture/adr/0029-the-pool-keeps-reqwests-idle-and-dns-staleness-is-unbounded.md),
which settles D23 and D24. M00 now has **#446 alone**. Two consequences land
outside M04: `pool_max_idle_per_host` needs a bound against #418's descriptor
budget, and DNS retirement is filed as its own issue because reqwest exposes no
connection-lifetime control to bound it with.

**Status, 2026-12-16 (fourth entry):** #446 is **answered** by
[ADR-0030](../../architecture/adr/0030-validation-warnings-travel-as-data.md),
which settles D25. **M00 is complete: every decision D15-D25 is recorded** --
D02a remains the table's one open row and is marked "not this release", being
0.5.0 reload work with no issue and no milestone.
Every remaining v0.4.0 issue is implementation, and all of it stays gated on the
v0.3.0 tag -- see §0.1.

### Decisions this release does **not** make

- **Active probes.** ADR-0021's row reads "passive signals first then active
  probes". Passive is this release; an active prober needs a scheduler, a
  request budget and a story about probing a target no client is using, and
  none of that is needed to fix what #324 measured.
- **Weights, least-in-flight, outlier ejection.** ADR-0021 puts these in 0.7.0
  and says 0.4.0 is where they are *designed*, not built.
- **Per-route health.** Health is a property of a target, and a target is
  reached through an upstream, not a route.

---

## 3. Implementation issues

Dependency blocking is recorded two ways, and both are live: **in the issue
body** under a `## Blocked by` heading, which is the convention #405 already
follows, and as a **GitHub issue dependency**, so the block is enforced by the
tracker rather than only described. Nothing here may begin before the v0.3.0
tag (§0.1).

| Module | Issue | Task | Blocked by |
|---|---|---|---|
| M01 | #324 | Remember a recent connect failure per target and fail fast during a bounded window, admitting one probe | **#443** — and the issue says so itself: "Needs a design note or ADR before code" |
| M02 | #447 | Rotation skips an unhealthy target; rewrite `src/selection.rs:7-18` rather than deleting it | **#324** |
| M03 | #405 | `503` with an outcome and a derived `Retry-After` | **#447, #444** |
| M04 | #369 | Close the `DESIGN.md:571` gap; decide DNS-change behaviour | **#445** |

One further issue may be filed, and only conditionally: if D24 chooses explicit
connection retirement on a DNS change, that becomes its own issue, so the
pool-idle ruling is not held hostage to it. If D24 chooses to rely on the pool
idle, there is nothing more to file.

---

## 4. The dependency graph

```
v0.3.0 tag (maintainer only; gates all code, no issue)
   │
   ├─ #443  D15-D18 health machine ADR ──> #324 ──> #447 ──┐
   │        (also records D21, D22)       M01     M02      ├─> #405  M03
   ├─ #444  D19,D20  503 outcome + Retry-After ────────────┘
   │
   ├─ #445  D23,D24  pool idle + DNS ──> #369  M04
   │
   └─ #446  D25  warning channel ─────> #431
```

**#443 was the only unblocked decision** and everything in M01 to M03 is
downstream of it, which made it the critical path. It is answered by ADR-0027.
#444, #445 and #446 are independent of it and of each other, and are now what
remains of M00.

Everything in section 5 except #431 is independent of M00 entirely and can run
concurrently with it. That is where this release's parallelism lives: the
decision work touches `docs/` and the test-and-tooling work touches `tests/`
and `.github/`, so they do not collide.

---

## 5. Carried-forward work

These arrived from 0.3.x. None is blocked on a decision except #431.

| Issue | What | Note |
|---|---|---|
| #330 | Malformed chunked response gets no answer; `Host` with an out-of-range port is accepted | Moved here from 0.3.0 M05 on 2026-12-16 with the reason on the issue. Item 3 is **header parsing**, so `AGENTS.md` rule 20 requires human sign-off before it is touched |
| #420 | Tests hardcode ports 18080-18082 | Independent; a flaky-suite fix, not a behaviour change |
| #428 | A broken deadline hangs the suite instead of failing it | Four generated faults and a seventh hanging test were recorded on the issue; not yet fixed. Interacts with `AGENTS.md:230` (no `sleep` in tests) |
| #431 | Warn when `write_idle` is low enough to take the floor's attribution | Blocked by **#446**. The question that issue asks — does a warning channel exist? — is answered in D25: it does not |
| #435 | Three `serve`/`run` wiring claims no test can reach | From #401's mutation pass |
| #436 | Re-run the `validation.rs` mutation sweep at full scope | The 0.3.0 sweep ran at `--lib --test config_tests`, the exact scope `MUTATION_PASSES.md` blames for #349's 44% over-report, so its survivors are probably already killed |
| #438 | The `fuzz` job is the only CI job resolving without `--locked`, and `fuzz/Cargo.lock` was stale for a whole release | Fix order is specified on the issue: regenerate the lock **via cargo**, then add `--locked`, then add it to the checklist's §1 version row |

---

## 6. Release gates for v0.4.0

Stated as measurements, following the shape §6 of the v0.3.0 breakdown settled
on after its checkbox list proved to record only that someone had ticked it.
Each row needs evidence recorded against the released revision.

| # | Gate | Evidence required |
|---|---|---|
| 1 | With `N` targets and one refusing connections, **zero** requests fail | The counter for the failing outcome, before and after, against #324's measured baseline of 6 requests each taking ~2060 ms |
| 2 | A failing target does not cost each request its own connect wait | p99 during an induced outage, compared with #324's ~2060 ms |
| 3 | Recovery is not delayed materially beyond the backend's own | Time to first `200` after the backend returns, against #324's measured 19 ms |
| 4 | Every target unhealthy answers `503` with its outcome and a `Retry-After` | A test that drives all targets unhealthy — reachable only because M01 and M02 exist |
| 5 | The `Retry-After` value is at least the breaker's open window | ~~The derivation written down, not a constant~~ **Amended 2026-12-16 (ADR-0028):** the value **is** the window, so in 0.4.0 it renders to the constant `2`. What the gate measures is that it is *rendered from the window constant* rather than written as a literal -- changing the constant in a test build must change the header. "Not a constant" was written before the decision and would now fail a correct implementation |
| 6 | Pool idle matches `DESIGN.md:571` or an ADR supersedes it | Either a changelog behaviour note or the superseding ADR |
| 7 | No `#[ignore]` in `src/` or `tests/` | `grep -rn "#\[ignore\]" src/ tests/` |
| 8 | The suite fails rather than hangs on a broken deadline | #428 closed, or its hazard re-recorded with a reason |
| 9 | Throughput and RSS have not regressed | `scripts/perf/baseline.mjs` against the v0.3.0 tag, run on an idle machine — the #425 lesson |
| 10 | The changelog is accurate and ordered | Keep a Changelog section order, which the 0.3.0 release had to repair |

Gate 9 has a precondition this release inherits: the v0.3.0 re-run found the
throughput floor was **not armed** by the harness (`scripts/perf/baseline.mjs`
sets only `read_idle` and `write_idle`, no `min_response_rate`), so a floor
regression would not have been caught. If the breaker is configurable (D18),
the harness needs the same attention or gate 9 repeats the omission.

---

## 7. What this release deliberately does not do

Recorded so that a later reader does not mistake a scoped-out item for an
oversight, which is the failure mode section 5 of the 0.3.0 breakdown existed
to prevent.

- **Active health probes** — ADR-0021 sequences them after passive signals.
- **Retry budgets and outlier ejection** — 0.7.0.
- **Reload** — 0.5.0. D22 records health's reload story without building it.
- **Metrics export** — still not specified beyond the v0.2.0 pack.
- **HTTP/2** — unchanged from every release so far.
