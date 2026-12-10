# Decision authority for AI agents

Which decisions an agent makes alone, which it makes and flags, and which it
must stop and ask about.

This document exists because `AGENTS.md` section 14 was over-inclusive. It told
an agent to stop and ask when "a change affects the public API, config schema,
or wire behavior" — which describes almost every change this gateway will ever
receive. A trigger that fires on everything carries no information, so it
produced two bad outcomes at once: a queue of questions whose answers were
already written down somewhere in the repository, and no way to tell those
apart from the few questions that genuinely needed a human.

The replacement rests on something `AGENTS.md` already says. Section 2 ranks
the documents; section 3 says that where `DESIGN.md` is silent, do not invent
behaviour. Together those mean:

> **If a higher-precedence document determines the answer, there is no decision
> to escalate. Reading it is the work.**

Escalation is for the cases the documents cannot settle.

---

## The three tiers

### Tier 1 — Determined. Decide and proceed.

The answer follows from `SECURITY.md`, `DESIGN.md`, an accepted ADR, or a
specification those documents adopt. The agent's job is to find the governing
text, apply it, and cite it in the pull request so a reviewer can check the
reading rather than re-derive the conclusion.

**No ask. Citing the source is mandatory.**

Worked examples from this repository:

| Decision | What determined it |
|---|---|
| Ignore empty `Transfer-Encoding` list elements (#364) | RFC 9110 §5.6.1.2: "A recipient **MUST** parse and ignore a reasonable number of empty list elements" |
| Strip spoofable address headers from untrusted peers (#366) | `SECURITY.md`'s trust model: a peer outside `trusted_proxies` supplies no authoritative metadata |
| Remove unreachable public items (#358) | ADR-0021: the public API becomes a compatibility commitment **at** 1.0, not before |
| Correct `RUNBOOK.md:151` | Measurement contradicted it. A document that disagrees with observed behaviour is wrong by definition |

A Tier 1 decision can still be wrong, because the *reading* can be wrong. That
is what the citation is for. It is not wrong for having been made without
asking.

### Tier 2 — Undetermined but reversible. Decide, proceed, flag.

No document settles it, a defensible default exists, and reversing it before
1.0 costs one pull request.

The agent decides, then in the pull request states the assumption, why it was
chosen, and **what would change the answer**. That last part is what makes this
tier safe: a reviewer who disagrees sees immediately what to push back on.

**No ask. The flag is mandatory and goes in the pull request body, not only in
a commit message.**

Worked examples:

| Decision | Default taken | What would change it |
|---|---|---|
| A distinct `client_timeout` outcome (#322) | Add the outcome, leave the `400` alone | Wanting the status to match `DESIGN.md:761`'s `408` — but that is Tier 3, below |
| Clear `write_idle` on flush (#333) | Option C, once both of its assumptions were verified in the dependency's source | Flush semantics turning out not to carry the signal, which was checked rather than assumed |
| Append `Outcome::ClientTimeout` rather than grouping it beside `ClientAbort` | Appending, because `index()` is the discriminant and `ALL` fixes the snapshot order | Deciding the `/stats` field order is not a compatibility surface |
| Leave `Via` in place when stripping forwarding metadata (#366) | Leave it: RFC 9110 defines the append behaviour and a client may legitimately be a proxy | Deciding an unverified `Via` is worth dropping anyway |

### Tier 3 — Ask first. Blocking.

Four narrow categories. Outside them, do not block.

**a. The documents conflict materially.** Section 2 already requires this:
"stop and report the conflict. Do not choose silently." Example: `DESIGN.md:761`
maps a client header timeout to `408`, and `grep` for `408` across `src/`
returns nothing — the gateway cannot emit it at all. Which document gives way
is not an implementation choice.

**b. A non-negotiable would have to move.** Relaxing `unsafe_code = "forbid"`
or `missing_docs`, adding a dependency, crossing an architectural boundary, or
exceeding a change budget. Example: the Windows pipe ACL work (#374) needs
either an `unsafe` block or a new crate, and both are section 5 territory.

**c. It is a product or risk preference with no technical answer.** Reading
more does not help, because the question is what the project wants. Examples:
does the embedder story include serving `LimitedListener` through
`axum::serve` (#350)? Should vendor-specific address headers such as
`CF-Connecting-IP` be stripped (#383)? How much latitude does a slow client
get (D12)?

**d. It is irreversible or leaves the repository.** Publishing an advisory,
cutting a release, rewriting shared history, deleting anything, or sending
repository content anywhere.

**e. The options differ in failure mode, not in behaviour.** This one is worth
stating separately because it was learned the hard way. For #330 item 2 every
way to answer `502` was defensible on behaviour and they differed in *how they
could break*: a no-op waker risked a hung response, awaiting the first chunk
risked a latency regression on streaming responses, and a zero-duration timeout
rested on a dependency's cancel-safety. When the choice is between failure
modes rather than between behaviours, ask — even when one option looks clearly
better, because the cost of being wrong is not one pull request.

---

## When the tier is unclear

Default to **Tier 2**, not Tier 3. Decide, proceed, and flag it prominently.

The exception: if any Tier 3 trigger is arguably present, treat it as Tier 3.
"Arguably" is deliberate — the triggers are narrow enough that a genuine near
miss is worth a question.

## Never let a question block unrelated work

A Tier 3 question stops only what depends on its answer. Everything else in the
task continues. When the question is asked, the message says what has already
been finished without it.

This is not a licence to half-finish: the parts that do not depend on the
answer are finished completely, and the agent says explicitly what it left out
and why.

---

## Standing authorisations

These need no ask, and no flag beyond the ordinary pull request description.
They are listed because section 14 previously appeared to forbid them.

- Correcting a document that measurement contradicts.
- Removing public API that nothing can reach, before 1.0, under ADR-0021.
- Adding a log outcome or counter label that changes no status code.
- Fixing a defect where a specification the design adopts says **MUST** and the
  tree disagrees.
- Resolving a merge conflict by keeping independent additions from both sides.
- Bringing a branch up to date with `main`. Under `SECURITY.md` 4.11 this does
  not reset a cooling-off period, which is anchored on the pull request's
  opening.
- Re-running a job that failed for a reason unrelated to the change — once —
  then filing the cause rather than leaving it to recur.
- Filing issues, writing an ADR for a decision already taken, and updating a
  work breakdown to match reality.
- Adding a test, including one that proves an existing defect, and marking it
  `#[ignore]` with the issue number if the fix is not in scope.

## Merging

An agent may merge a pull request only when **every** one of these holds:

1. **It changes nothing a client or operator can observe.** In practice that
   means one of four things: documentation, tests, a mechanical refactor with
   no behaviour change, or the removal of code nothing can reach.
2. **Every required check is green** — all of them, not the ones that look
   relevant — and the branch is up to date with `main`.
3. **Any cooling-off under `SECURITY.md` 4.11 has elapsed**, measured from the
   pull request's opening. Documentation, examples and test-only changes do not
   wait. Anything touching `src/` does, including a change that only adds a doc
   comment to a source file.
4. **A self-review has been posted as a comment review**, never an approval.
   Section 13 prohibits self-approving without exception.
5. **The pull request body names which of the four categories in (1) it falls
   in**, so the claim is checkable by whoever reads it later rather than
   asserted once and forgotten.

A human merges everything else, and every release.

### The tie-break

**If there is doubt about whether a change is observable, it is a behaviour
change.** This category exists to clear mechanical work off a human's queue,
not to give an agent room to reason its way into merging something that
reaches a client.

Things that are observable, and therefore are never in it: a status code, a
header, a log outcome or counter label, a configuration default, a timeout, an
error message, anything on the wire, and anything that changes when or whether
a connection closes.

### Why the line is drawn here

Human sign-off protects against a change that reaches someone. A doc comment
and an unreachable-code removal reach nobody, and holding them behind the same
gate as a wire change spends the scarcest resource -- review attention -- on
the work that needs it least, while the queue it creates pushes the behaviour
changes further back.

### Two pull requests an agent must not merge even so

The documents that define an agent's own authority -- this one and
`AGENTS.md` -- are documentation, so they satisfy (1). Merging them under the
authority they themselves create is circular, and an agent should leave them to
a human regardless of category.

---

## Never, regardless of tier

Section 13's prohibitions are unchanged and this document does not soften any
of them. The ones that bear on decision-making:

- Self-approving a pull request, or cutting a release.
- Merging anything observable; see **Merging** above for the one exception.
- Weakening or deleting a test to get a green build.
- Adding a module- or crate-level `#[allow(...)]` to silence a lint.
- Inventing specification, measurements, or test output.

---

## What an agent owes when it asks

Unchanged from section 14, and worth keeping verbatim: state the decision
needed, the options, your recommendation, and the consequences of each.

Two additions learned from practice:

1. **Say what is already measured and what is still assumed.** An option list
   that mixes the two invites a decision on a false basis. Where an assumption
   is load-bearing, say so and say whether it was checked.
2. **Cost the options.** "Smallest diff" and "needs an ADR plus a lint
   exception" are different answers to the same question, and the difference
   usually decides it.
