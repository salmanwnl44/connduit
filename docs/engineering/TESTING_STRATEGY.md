# Testing Strategy

**Status:** Binding
**Owner:** Maintainer
**Scope:** unit, integration, contract, property, fuzz, load, and security testing.

Tests are the evidence that the gateway behaves correctly under conditions we cannot manually reproduce. The strategy favors a small number of high-signal tests over a large number of shallow ones.

---

## 1. Principles

1. **Test behavior, not implementation.** Assert observable outcomes: status, headers, body, route decision, connection reuse.
2. **Determinism is mandatory.** No `sleep`, no wall-clock races, no shared mutable state, no public network.
3. **Isolation.** Each test owns its ports, fixtures, and upstream. Bind to port `0`.
4. **Fast feedback.** Unit tests run in milliseconds; integration tests in seconds. Slow suites are marked and run in CI, not on every save.
5. **Failure messages are diagnostic.** A failing test should say what was expected, what happened, and with which input.
6. **Coverage is a diagnostic, not a goal.** A test that executes code without asserting behavior is noise.

---

## 2. Test layers

| Layer | Location | Scope | Speed | Required for |
|---|---|---|---|---|
| Unit | `src/**` `#[cfg(test)]` | Pure functions, parsing, mapping | ms | Every behavior |
| Integration | `tests/` | Real TCP, local upstream, full request path | s | Every feature |
| Contract | `tests/contract/` | RFC semantics, header matrix, status codes | s | Protocol behavior |
| Property | `tests/property/` | Invariants over generated inputs | s–min | Normalization, routing |
| Fuzz | `fuzz/` | Parser robustness, panic freedom | min–hours | Before v0.1 |
| Load/soak | `benches/`, `tests/load/` | Throughput, latency, memory, FDs | min | Before release |
| Security | `tests/security/` | Smuggling, traversal, injection | s | Security-sensitive change |
| End to end | `examples/storefront/`, `examples/ai-gateway/` | The built binary with config files, real certificates, separate backend processes, and a network client | ~30 s | Every pull request (CI job `Example`) |

---

## 3. What to test

### 3.1 Routing and normalization

- exact match wins over prefix match;
- longest segment prefix wins among prefixes;
- segment boundaries are respected (`/api` does not match `/apix`);
- method mismatch returns `405` with a correct `Allow` header;
- unknown path returns `404`;
- normalization is idempotent;
- encoded separators do not change route selection;
- query strings are preserved byte-for-byte;
- unreserved characters are preserved;
- traversal attempts are rejected or normalized per spec;
- duplicate slashes and dot segments follow the specified order.

Use a **golden table**: input path, expected normalized path, expected route. One row per case, reviewed like code.

### 3.2 Forwarding

- request-line and headers are forwarded per RFC 9110/9112;
- hop-by-hop headers are removed;
- `Connection` tokens are honored;
- `Content-Length` and `Transfer-Encoding` conflicts are rejected;
- duplicate and obs-fold headers follow the spec;
- body streaming works above the buffer budget;
- response status, headers, and body are preserved;
- trailers are handled or explicitly rejected;
- upstream connection reuse is observable;
- a stale reused connection triggers exactly one retry for idempotent requests;
- non-idempotent requests are never retried;
- timeouts fire at the specified phases.

### 3.3 Resource governance

- in-flight limit returns `503` at the boundary, not a panic;
- file-descriptor budget is enforced;
- buffer pool never exceeds its bound;
- graceful shutdown drains and exits within the deadline;
- cancellation does not leak a connection.

### 3.4 Configuration

- valid configuration loads;
- unknown keys are rejected;
- invalid values fail closed with a useful diagnostic;
- secrets are not present in `Debug` output or logs;
- defaults are applied and documented.

### 3.5 Error mapping

- every error variant maps to the intended status;
- internal detail is absent from the response;
- the correlation ID is present in logs and, if specified, the response;
- no double logging.

---

## 4. Test structure and naming

```rust
#[test]
fn exact_match_wins_over_prefix_match() {
    // Arrange
    // Act
    // Assert
}
```

- Names describe the behavior: `method_mismatch_returns_405_with_allow_header`.
- One behavior per test. Multiple assertions are fine when they describe one outcome.
- Use helpers for fixtures, not for hiding the behavior under test.
- Keep the arrange/act/assert structure visible.

Integration test layout:

```text
tests/
  routing/
    exact_match.rs
    prefix_match.rs
    normalization.rs
  forwarding/
    headers.rs
    streaming.rs
    retry.rs
  security/
    smuggling.rs
    traversal.rs
  common/
    upstream.rs      # local test server
    fixtures.rs      # config and request builders
```

`tests/common` is a module, not a test target. Use `mod common;` and keep helpers free of assertions that belong in the test.

---

## 5. Determinism rules

- **No `sleep` in a test body.** Logic that depends only on timers uses Tokio's
  paused time (`start_paused = true`) and asserts the exact elapsed bound. A
  test that waits for something on another thread or a real socket polls a
  condition under a deadline with `tokio::task::yield_now()`; it never guesses
  a delay.
- **Delays belong to the mock upstream.** A slow or stalled upstream is a fault
  the test injects (`tests/support`: `delay_headers`, `delay_between_chunks`,
  `stall`). Paused time cannot drive a real socket, so these tests use real
  time: the injected delay must be at least five times any bound it is
  compared with, in whichever direction makes a slow runner harmless.
- **Assert one outcome.** A test that accepts "this status or a dropped
  connection" also passes when the process crashes.
- **Spike tests are evidence.** `tests/spike_s*.rs` back the spike records in
  `docs/architecture/spikes/`; they pin the behaviour of dependencies that an
  ADR relies on and stay in the suite for that reason.
- **No public network.** Use a local upstream bound to `127.0.0.1:0`.
- **No shared ports.** Let the OS assign a port and read it back.
- **No shared files** without a unique temporary directory per test.
- **No ordering assumptions** between tests.
- **No reliance on hash iteration order.** Sort or use an ordered structure.
- **No wall-clock assertions.** Inject a clock or use paused time.
- **No retries to hide flakiness.** A flaky test is a defect.

---

## 6. Property-based testing

Use property tests for invariants that are hard to enumerate:

- normalization is idempotent: `normalize(normalize(p)) == normalize(p)`;
- normalization never panics on arbitrary bytes;
- route selection is deterministic for the same table and path;
- exact match is never shadowed by a prefix;
- a matched route always has a method decision;
- query preservation: parse and re-emit yields the same bytes.

Properties must be paired with at least one example-based test that documents the expected behavior. A property test that passes vacuously is worse than no test.

---

## 7. Fuzzing

Fuzz targets are required before v0.1 for:

- request-line parsing;
- header parsing and folding;
- path normalization;
- configuration parsing;
- chunked transfer decoding.

Requirements:

- No panic, abort, or unbounded allocation on any input.
- Run for at least 24 hours in CI/nightly before a release; 72 hours before v0.1.
- Keep a corpus of minimized regressions in `fuzz/corpus/`.
- Every crash becomes a regression test, not just a corpus entry.

---

## 8. Load, soak, and chaos

Before a release:

- **Baseline:** throughput and p50/p95/p99 latency at a defined concurrency.
- **Soak:** 24 hours at steady load; memory and FD usage must be flat.
- **Spike:** sudden concurrency increase; behavior must be fail-fast and recover.
- **Chaos:** upstream latency, connection resets, and half-closed connections; retries and timeouts must behave as specified.

Record the environment, tool, command, and variance. A benchmark without a baseline is not evidence.

### 8.1 Tools and commands

`examples/delivery-platform` answers whether the gateway behaves under load and
fault; its own throughput figures are its single-threaded Node client's ceiling,
not the gateway's, so do not quote them as the gateway's rate:

```
node examples/delivery-platform/lab.mjs target/release/connduit[.exe] [--quick]
```

For a throughput or latency number about the gateway, use a load generator that
is not the bottleneck, against a release build:

```
oha -z 20s -c 50 --no-tui --output-format json http://127.0.0.1:8085/v1/restaurants
```

Baseline, recorded 2026-12-09 on a six-core Windows laptop, plain listener,
`examples/delivery-platform/connduit.internal.toml`, 48-byte JSON response, best
of repeated 20-second runs:

| Measurement | Through the gateway | Straight to the backend |
|---|---|---|
| Requests per second at 50 connections | 22,456 | 46,922 |
| p50 | 2.33 ms | 0.93 ms |
| p99 | 2.92 ms | 3.42 ms |

Concurrency does not raise the gateway's own rate on that machine: 21,217/s at
100 connections and 19,725/s at 250. At 400 connections, above
`max_in_flight = 256`, it shed the excess as `503` and still completed about
22,000/s, with no retries and no `internal_error`. Repeated runs after shedding
438,038 requests and accepting 100,000 fresh connections measured 24,739/s and
23,897/s, so the figures are stable across fault traffic.

This is one machine, not a target to defend; compare like with like, and record
the machine with any new number.

---

## 9. Security testing

- Request-smuggling matrix: `CL.TE`, `TE.CL`, duplicate `Content-Length`, obfuscated `Transfer-Encoding`, whitespace variants.
- Path traversal and normalization confusion.
- Header injection via CRLF in values.
- Host header poisoning.
- Oversized headers and bodies.
- Slowloris and idle connection behavior.
- Error responses do not leak internals.

See `docs/security/THREAT_MODEL.md` for the threat list.

---

## 10. Coverage

| Area | Target |
|---|---|
| Overall line coverage | ≥ 80% |
| Routing, normalization, headers | ≥ 90% branch |
| Forwarding error and retry paths | ≥ 90% branch |
| Config validation | ≥ 90% branch |

Rules:

- Coverage is reported, not gamed.
- Exclusions require a written justification.
- A coverage decrease needs an explanation in the PR.
- Mutation testing is encouraged for critical modules.

Commands:

```
cargo llvm-cov --all-features --summary-only
cargo mutants --file src/routing/normalize.rs -- --test normalization_tests --test rewrite_tests --test property_tests --lib
```

Scope a mutation run to one file and to the tests that cover it: the whole crate
against the whole suite takes hours, and the connection and memory tests are
too slow and too timing-dependent to mutate against. Expect to review the
survivors rather than kill them all. Some cannot be killed, and saying so in the
pull request saves the next run: `|` and `^` are the same function over two hex
nibbles that share no bits, and a branch kept for fidelity to a specification
can be unreachable for every input the type allows.

A mutation run is worth most where the coverage report looks finished. The
shutdown drain is the example: `telemetry::flush` sat at 100% line coverage,
because `main` calls it on every run, while nothing asserted what it returned.
Replacing its body with `true` or with `false` passed the whole suite, so the
coverage figure said the line was exercised and nothing said the answer was
right. The two mutants are the two ways the operator warning misleads — `false`
with nothing queued cries wolf on every clean exit, `true` with a stuck sink
hides the loss the flush exists to report — and
`tests/telemetry_flush_tests.rs` now pins both. It adds no line coverage,
which is the point.

A mutation run can also fail quietly, and `unviable` is where it hides.
`cargo mutants` copies the source tree into the system temp directory, which is
not necessarily on the drive holding the repository. When that drive fills, a
mutant whose build died of disk exhaustion is reported as `unviable` — the same
bucket as a mutant that genuinely does not compile — so the run reports fewer
survivors than exist. That hid one of the two real survivors in
`src/telemetry/access.rs` behind a report that otherwise looked finished.
`-j 1` does not help: the constraint is the temp drive, not parallelism. Point
the temp directory at a drive with room, and treat an `unviable` count as
unverified until its logs are clear. The failure wears more than one face, so
match on all of them: a copy that cannot finish says `os error 112`, a build
cache corrupted under pressure says `error[E0786] found invalid metadata
files`, and a linker with nowhere to put its own temp files says
`link.exe ... exit code 1102`. Only the first names the disk.

```
TMP=E:/tmp TEMP=E:/tmp cargo mutants --file src/telemetry/access.rs -- --test access_log_tests --lib
grep -rlE "os error 112|invalid metadata|exit code 1102" mutants.out/log/
```

A run can also fail quietly in the opposite direction, and the `--` arguments
above are where that hides. Narrowing the test command to a subset of targets
makes the run faster, but a mutant whose only killing test lives outside that
subset is reported as `MISSED` when the full suite would catch it. The run
reports *more* survivors than exist, and every one costs triage time.

The `src/config/validation.rs` pass is the measured case: 9 survivors under
`-- --lib --test config_tests`, of which **4 were killed by the full suite** —
`ValidatedConfig::trusts` replaced with both `true` and `false`, `index == 0`
in `validate_listeners`, and the `%2f`/`%5c`/`%00` check in `validate_path`.
All four are covered by integration tests the scope excluded;
`header_contract_tests` alone kills the first two. That is a 44 % false-positive
rate, and the two `trusts` mutants are the alarming kind — a function deciding
whether inbound forwarding headers are honoured, apparently unprotected.

The tell is cheap: **when both a function's `-> true` and `-> false` mutants
survive, the function is probably not being exercised at all**, which points at
the scope rather than at the tests. Confirm a survivor against the full suite
before believing it. The two failure modes pull in opposite directions, so a
scoped run's survivor count is an upper bound and its `unviable` count a lower
one, and neither number is a result until checked.

Substitute whichever drive has room; the point is only that it need not be the
default one.

A fourth face is not the disk at all and reads exactly like it: `link.exe ...
exit code 1104` while **two** mutation runs share one `target/` directory, each
relinking the same test binaries. Check for a second run before blaming the
drive.

A fifth face is not a build failure at all, and it is the only one that can
report a *wrong* result rather than no result: `cargo mutants` **copies the
source tree when it starts**, so a run begun while anything else is editing
that tree measures the edit. Started alongside a hand-written pass whose driver
had a fault applied, it reported `ERROR cargo test failed in an unmutated tree,
so no mutants were tested` with four unrelated tests red — which is the
harmless version. The harmful version is the same race with a fault the
baseline happens to tolerate: the run finishes, and every outcome in it was
measured against a tree nobody meant to test. A sweep and a hand pass cannot
overlap, and not only because of the drive: `-j 6` on this crate took D: from
44 GB free to 7.1 GB in under an hour — six trees at about 6 GB of `target/`
each — and the symptom was per-mutant build times rising from 60 s to 497 s
rather than any message about disk. `-j 2` peaks near 12 GB.

Each pass and its survivor triage is recorded in
`docs/engineering/MUTATION_PASSES.md`, so the next pass over a module starts
from the last one's reasoning rather than repeating it.

The three ways a run fails are worth telling apart. It can abort while copying,
which says so. It can fail in the baseline build before any mutant runs, which
also says so, though not always in the obvious words: one such failure arrived
as a compiler crash, `cannot determine resolution for the attribute macro
tokio::test` with `import resolution is stuck`, in a tree where
`cargo build --tests` succeeded, and a second as a codegen worker crash in
`rustc_codegen_ssa::back::write` while another mutation run held the machine.
Or it can finish and miscount. Only the third
is silent, and only the third invites a false claim in a pull request.

---

## 11. CI matrix

| Job | Channel | OS | Blocking |
|---|---|---|---|
| Format | stable | Linux | Yes |
| Clippy | stable | Linux | Yes |
| Test | stable | Linux, Windows, macOS | Yes |
| MSRV check | MSRV | Linux | Yes |
| Docs | stable | Linux | Yes |
| Deny / audit | stable | Linux | Yes |
| Example (storefront and AI gateway, end to end) | stable | Linux, Windows | Yes |
| Fuzz (short) | nightly | Linux | No, until pre-release |
| Benchmarks | stable | Linux | No, until baseline |

Nightly-only features are not allowed in the main build. If a tool requires nightly, it runs as a separate non-blocking job until the project explicitly adopts nightly.

---

## 12. Flaky tests

1. Label the test and open an issue within one working day.
2. Quarantine it for at most 14 days.
3. Fix the root cause or delete the test. Do not leave it skipped indefinitely.
4. A flaky test in a release gate blocks the release until resolved or explicitly waived.

---

## 13. Required tests by change type

| Change | Minimum tests |
|---|---|
| New route behavior | Unit + integration + golden table row |
| Header handling | Contract matrix + smuggling regression |
| Retry or timeout | Fault-injection integration test with paused time |
| Config key | Valid/invalid unit tests + startup integration |
| Error mapping | Unit test per variant + response assertion |
| Performance change | Benchmark before/after |
| Dependency upgrade | Full suite + deny/audit |
| Security fix | Regression test that fails before the fix |

---

## 14. What not to test

- Private implementation details that are free to change.
- Generated code or third-party crates.
- Trivial getters and setters.
- The exact wording of log messages (assert fields and levels instead).
- Behavior that is explicitly unspecified in `DESIGN.md`.

---

## 15. Test review checklist

- [ ] The test fails for the right reason before the fix.
- [ ] It asserts observable behavior, not internals.
- [ ] It is deterministic and isolated.
- [ ] It covers the failure mode, not just the happy path.
- [ ] It uses synthetic data and no secrets.
- [ ] It has a diagnostic failure message.
- [ ] It is in the correct layer and location.
- [ ] It does not duplicate an existing test.
