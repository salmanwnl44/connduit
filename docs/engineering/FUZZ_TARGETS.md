# Property tests and fuzz targets

**Status:** implemented in `tests/property_tests.rs` and `fuzz/`
**Contract:** `TEST_PLAN.md` property and fuzz sections
**CI:** `Fuzz` job, bounded runs on every pull request

## Property tests

Three properties run under the `property` feature:

| Property | Why it matters |
|---|---|
| `validation_never_panics` | A panic on a malformed file kills the process instead of reporting the problem |
| `matching_is_deterministic` | Route selection must not depend on configuration order |
| `the_matcher_never_panics_on_arbitrary_text` | `route_for` takes a raw string, which may not be a path at all |

The suites are gated so a default `cargo test` stays quick, and CI runs
`--all-features`, so they always execute there. Reproduce locally with:

```bash
cargo test --features property
```

Regressions are not persisted to disk: these properties are small and
deterministic, and a generated `proptest-regressions` file in the repository
would be noise.

Normalization idempotence is a separate property in `src/routing/normalize.rs`
and runs unconditionally, because it is the invariant that keeps matching and
forwarding from diverging.

## Fuzz targets

`fuzz/` is a standalone crate (`cargo-fuzz`), detached from the root workspace so
its nightly-only dependencies never reach the shipped build.

| Target | Input | Code under test |
|---|---|---|
| `config` | Arbitrary UTF-8 | `config::parse_and_validate` — the same entry point as `connduit validate` |
| `path` | Arbitrary UTF-8 | `NormalizedPath::parse` — rejection table and RFC 3986 resolution |
| `router` | Arbitrary UTF-8 | Normalization, exact/prefix selection, method policy, `strip_prefix` |
| `headers` | Arbitrary bytes | `httparse`, the parser Hyper uses for request lines and headers |

The gateway does not parse headers itself, so the `headers` target fuzzes the
parser that runs before the gateway sees a request. That is the layer a
malformed message reaches first.

## Running

Requires a Unix-like host and a nightly toolchain:

```bash
cargo install cargo-fuzz --locked
cd fuzz
cargo fuzz build
cargo fuzz run config -- -runs=10000 -max_total_time=60
```

CI builds all four targets and runs each with `-runs=2000 -max_total_time=60`.
A crash, a sanitizer finding, or a timeout makes `cargo fuzz` exit non-zero and
fails the job. No output is downgraded to a warning.

Corpora (`fuzz/corpus/`) and crash artefacts (`fuzz/artifacts/`) are generated
and ignored. A crash artefact is attached to the job log for reproduction; it is
not committed.

## Dependency note

`libfuzzer-sys`, `httparse`, and `http` in `fuzz/Cargo.toml` are fuzz-only. They
are not dependencies of the `connduit` package, so they do not affect the
shipped binary, its MSRV, or `cargo deny` on the root crate. `httparse` is
already present transitively through Hyper.
