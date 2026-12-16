# ADR-0030: Validation warnings travel as data beside the config, not as log lines

**Status:** Accepted

**Date:** 2026-12-16

**Issue:** #446 (decision D25)

## Context

Configuration validation is **error-only**. A configuration is either rejected
with a list of errors or accepted in silence; there is no third thing the
validator can say about it.

Verified on 2026-12-16:

| | |
|---|---|
| `validate_config(AppConfig) -> Result<ValidatedConfig, Vec<ValidationError>>` | `src/config/validation.rs:239`, `pub`, re-exported at `src/config/mod.rs:21` |
| `parse_and_validate(&str, &Path) -> Result<ValidatedConfig, ConfigFailure>` | `src/config/mod.rs:327` |
| `load_and_validate(&Path) -> Result<ValidatedConfig, ConfigFailure>` | `src/config/mod.rs:312` |
| every `validate_*` helper | takes `errors: &mut Vec<ValidationError>`, no second channel |
| `warn!` anywhere under `src/config/` | **none** |

#431 needs one. It wants to tell an operator that `write_idle` is low enough to
take the throughput floor's attribution -- a configuration that is *legal* and
probably not what they meant. That is the definition of a warning, and there is
nowhere to put it.

### The shape of an error is the whole decision

`ValidationError` (`:184-191`) is three fields:

```rust
pub struct ValidationError {
    pub field: String,
    pub message: String,
    pub line: Option<usize>,
}
```

The validator constructs it with `line: None` (`:194-200`). The line number is
filled in **a layer up**, by `attach_locations` (`:216-222`), which
`parse_and_validate` calls because that is where the configuration *text* is
still in scope:

```rust
pub(crate) fn attach_locations(source: &str, errors: &mut [ValidationError]) {
    for error in errors.iter_mut() {
        if error.line.is_none() {
            error.line = locate::line_of(source, &error.field);
        }
    }
}
```

So a diagnostic acquires its location by being *carried out* of the validator
and matched against the source. This is not incidental; it decides D25.

### What #446 assumed, and what changed under it

#446 argues that M01's health machine "will likely want the same channel for its
own 'enabled but will not fire' cases (D18)", and concludes that one channel
designed now beats three added later.

**That consumer no longer exists.** [ADR-0027](0027-target-health-is-counted-passively.md)
D18, decided earlier the same day, puts **no knob at all** on the health machine
in 0.4.0, and says so in terms: "No knob also keeps M01 clear of D25 entirely."

With one known consumer rather than three, the argument for generality is
weaker than #446 assumed and the issue's own constraint -- "propose the smallest
thing that works rather than building a framework" -- binds harder.

## Decision

### 1. Warnings are returned beside the validated configuration (D25)

`validate_config` returns both:

```rust
pub fn validate_config(
    config: AppConfig,
) -> Result<(ValidatedConfig, Vec<ValidationWarning>), Vec<ValidationError>>
```

and `parse_and_validate` and `load_and_validate` propagate the warnings, keeping
`ConfigFailure` for the error side.

A tuple rather than a named struct, because there are exactly two things to
return. If a third ever appears, that is when a struct earns its name -- and not
before.

### 2. A warning carries the same three fields as an error (D25)

`ValidationWarning` is `field`, `message`, `line: Option<usize>`.

This is not symmetry for its own sake. It means a warning is located by **the
same step** that locates an error -- the existing `attach_locations` walk over
the same `field` -> line lookup -- so warnings and errors point at the
configuration file with equal precision, and no second locating mechanism comes
into existence.

Whether that is one shared struct, two structs, or a small private trait over
the attach step is left to #431, the way
[ADR-0029](0029-the-pool-keeps-reqwests-idle-and-dns-staleness-is-unbounded.md)
left `pool_max_idle_per_host`'s value to #369. The decision here is the channel,
not the type mechanics.

### 3. Logging inside the validator is rejected, on a defect rather than on taste (D25)

A `warn!` call inside the validator **cannot produce a located warning.** At the
point it would fire, the configuration text is not in scope -- that is precisely
why `ValidationError.line` starts as `None` and is filled a layer up. Such a
warning would read `write_idle is low` with no line number, printed next to
errors that say `(line 42)`.

That is a concrete, demonstrable regression in diagnostic quality, not a
preference. It also fails #446's own acceptance condition, that a warning be
assertable in a test without capturing logs, and it would put I/O inside a
function that is pure today and is driven by the fuzz and property targets.

### 4. A field on `ValidatedConfig` is rejected (D25)

`ValidatedConfig` (`:21-40`) holds eight fields -- address, trusted proxies,
TLS, timeouts, limits, admin address, upstreams, routes. Every one answers *how
should the proxy behave*. A warning answers *what did we notice while reading
this*, which is a different kind of thing with a different lifetime: the config
is consumed for the life of the process, while a warning is spent the moment it
is reported.

Putting warnings there would send them everywhere the configuration goes, long
after anyone could act on them, and nothing would oblige a caller to look.

### 5. Where the line against a framework is (D25)

Explicitly **not** in 0.4.0: no severity enum, no diagnostic trait, no reporter
or sink abstraction, no suppression list, no allowlist, no warnings-as-errors
mode, no exit-code change.

Two collections of the same shape and one locating step. The line moves when a
*third* severity is genuinely wanted -- at which point a shared type and an enum
have earned their keep. Naming this here is the answer to #446's observation
that "that argument is also how frameworks get built".

## Consequences

### Positive

- A warning is ordinary data: assertable in a unit test with no log capture,
  and reportable by the binary in the same form as an error.
- Warnings get source locations for free, from the mechanism that already
  locates errors.
- The signature makes the channel **unmissable**. A caller cannot accidentally
  keep compiling while dropping warnings, which is exactly what a warning
  channel is for.
- `validate_config` stays pure. The fuzz and property targets keep driving it
  without a logging subscriber.

### Negative

- **Three public signatures change,** which is a breaking library change.
  `CHANGELOG.md` must say so in the established form -- see `:23`, `:25` and
  `:44` for the pattern, each ending "Permitted before `1.0.0` (#NNN)". No
  behaviour changes: a configuration that validates today still validates.
- Every caller that only wants the configuration now writes
  `let (config, _) = ...`, including the fuzz targets. Mild noise, and the
  price of clause 1's unmissability.
- A warning that nobody renders is worse than no warning at all, because it
  looks like coverage. #431 must actually print them.

### Neutral

- Nothing is emitted until #431 adds the first warning. This ADR builds the
  channel; it does not decide what travels down it.
- `ConfigFailure` is untouched. The error path keeps its shape.

## Alternatives considered

### `warn!` inside the validator -- #446's option 2

Rejected in clause 3. The smallest option by line count, and the only one that
cannot do the job: it produces warnings with no line number, and it cannot be
tested without capturing logs.

### A field on `ValidatedConfig` -- #446's option 3

Rejected in clause 4. No signature change, and that is also its defect: nothing
makes a caller look, and diagnostics outlive their usefulness on a value that
represents behaviour.

### Keep `validate_config` as it is and add `validate_config_with_warnings`

Rejected, though it is tempting because it breaks nothing. It leaves two
entry points forever, and the obviously-named one is the lossy one -- a trap for
the next reader, and the surest way for a warning to be added and never seen.
The purpose of this channel is that warnings are hard to ignore; an opt-in
defeats it at the first call site.

### A named struct instead of a tuple

Rejected for now, under clause 1. It is the right shape for three or more
returned things, and it is one refactor away if that day comes.

### A general diagnostics framework, designed once for all future consumers

Rejected in clause 5, and worth recording that **#446 argued for a version of
this and was working from a premise that had already changed**: ADR-0027 D18
removed the health machine as a second consumer hours earlier. One consumer does
not justify an abstraction.

## Validation

1. `validate_config` returns warnings, and a configuration with none returns an
   empty vector rather than an `Option`.
2. A warning is asserted in a unit test by inspecting the returned vector, with
   no logging subscriber installed.
3. A warning carries a line number for a field present in the source text,
   filled by the same `attach_locations` step as an error.
4. A configuration that validates today still validates, with the same
   `ValidatedConfig` contents.
5. The fuzz and property targets still drive `parse_and_validate` and still
   require no subscriber.
6. `CHANGELOG.md` carries a `**Breaking (library).**` entry naming the three
   signatures and citing #431.
7. `connduit validate` prints warnings distinguishably from errors and **exits
   zero** when there are only warnings.

## References

- #446 (this decision), #431 (the first consumer and the implementation)
- [ADR-0027](0027-target-health-is-counted-passively.md) D18 -- no knob in
  0.4.0, which removed the second consumer #446 assumed
- [ADR-0029](0029-the-pool-keeps-reqwests-idle-and-dns-staleness-is-unbounded.md)
  -- the precedent for deciding a shape here and leaving the mechanics to the
  implementing issue
- `src/config/validation.rs:184-191` (`ValidationError`), `:194-200`
  (`line: None` at construction), `:216-222` (`attach_locations`), `:21-40`
  (`ValidatedConfig`), `:239` (`validate_config`)
- `src/config/mod.rs:21` (the re-export), `:312` (`load_and_validate`), `:327`
  (`parse_and_validate`)
- `CHANGELOG.md:23`, `:25`, `:44` -- the breaking-library-change form this
  release must follow
