# Spike S4: TOML diagnostic quality

- **Issue:** #87 (M00-05)
- **Date:** 2026-11-30
- **Status:** Complete
- **Evidence:** [`tests/spike_s4_diagnostics.rs`](../../../tests/spike_s4_diagnostics.rs) — 4 passing tests

## Question

`CONFIGURATION.md` requires a diagnostic to identify the **file**, the **table or
field path**, and the **source location where available**. Does TOML provide
enough to meet that, or should v0.1.0 evaluate YAML?

## Method

Parse four failing documents with a `deny_unknown_fields` model shaped like the
v0.1 configuration, and assert what the error exposes.

## Findings

| Case | Measured |
|---|---|
| Broken table header | `TOML parse error at line 2, column 8` — line, column, **and a byte span** |
| Unknown field | `TOML parse error at line 5, column 1`, naming `backlog` |
| Wrong type | line and column, naming `version` |
| File name | **absent** — the parser sees text only, so the loader must add the path |

Real samples from the probe run:

```text
TOML parse error at line 2, column 8
TOML parse error at line 5, column 1
```

## Decision

**TOML stays. YAML is not evaluated.**

The requirement is "location where available". TOML provides line, column, and a
span for both syntax and semantic failures, which is everything the requirement
asks for. Comparing parsers would only be justified if TOML were insufficient;
it is not. Recorded here so the choice is traceable rather than assumed.

## A real defect this exposed

The v0.0.1 loader reports `toml::de::Error::message()`, which **drops line and
column**. The information exists and the loader discards it:

```rust
// config/mod.rs — current
message: error.message().to_owned(),
```

`Display` carries the location; `message()` does not.

**Action for v0.1.0 (M03-02):** the diagnostic must carry file, table path, and
line/column. `ConfigError` gains a structured location instead of a pre-flattened
string, and the test suite asserts a line number appears in the rendered message.

## Consequences for implementation

- `errors`/`config` keep the file path in the error type; the parser never knows it.
- Diagnostics are rendered, not string-concatenated, so the same error can be
  printed for humans and emitted into a JSON log without re-parsing.
- The fixture suite gains an assertion that a line number is present, which would
  have failed under the v0.0.1 loader.

## Not answered here

- Whether YAML would be better for some future schema. Irrelevant while TOML meets
  the requirement.
