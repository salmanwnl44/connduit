# Spike S7: npm launcher signals, exit codes, and `--ignore-scripts`

- **Issue:** #89 (M00-07)
- **Date:** 2026-12-01
- **Status:** Complete (signal evidence produced by CI)
- **Prototype:** [`npm/connduit/`](../../../npm/connduit/) — launcher and 7 tests
- **Production owner:** M07-03

## Questions

1. Can a thin Node launcher locate the platform binary and fail clearly when there is none?
2. Can it forward `SIGINT`, `SIGTERM`, and `SIGHUP` and propagate the child's exit code?
3. Can it verify that the binary matches the package version?
4. Does the design work with `--ignore-scripts`?

## What the prototype does

- Resolves `CONNDUIT_BINARY` first, then the platform package's bundled binary.
- Maps exactly the Tier 1 matrix; `win32` and `darwin-x64` have no package and produce a message naming the supported platforms.
- Probes `--version`, compares it with `package.json`, and refuses to run on a mismatch.
- Spawns the engine with inherited stdio and forwards the three signals.
- Exits with the child's code, or `128 + signal` when the child was killed.

## Findings

| Question | Result |
|---|---|
| Platform mapping | Covered by 2 tests: exactly the three Tier 1 targets; Windows and macOS x64 return `null` |
| Version parsing | Covered by 1 test: `connduit 0.1.0`, `v1.2.3`, and no-version all handled |
| Exit code propagation | Covered by a Unix test: a child exiting `7` makes the shim exit `7` |
| Signal forwarding | Covered by a Unix test: `SIGTERM` to the shim reaches a child whose handler exits `42`, and the shim propagates `42` |
| Version mismatch | Covered by a Unix test: a child reporting `9.9.9` is refused, exit `1` |
| `--ignore-scripts` | Satisfied **by construction**: nothing runs at install time; the binary is resolved from an optional dependency at launch |

Tests that require a real signal are skipped on Windows, where `SIGHUP` does not
exist. A dedicated CI job (`npm shim (linux)`) runs the whole suite on Linux, so
those assertions execute rather than being assumed.

## The blocker this found

**The engine has no `--version`.** v0.0.1 deliberately omitted it. Without it, the
launcher cannot perform the version-agreement check that `DISTRIBUTION.md`
requires, and the prototype fails with:

```text
connduit: <binary> does not report a version; cannot verify it matches package 0.1.0
```

**Action:** M01-03 must add `--version` to the CLI and print `connduit <semver>`
from `CARGO_PKG_VERSION`. M07-03 and M07-04 depend on it.

## Consequences for implementation

- The launcher stays dependency-free: `child_process`, `module`, `path`, `os`. No
  postinstall download, so no supply-chain surface at install time.
- Version agreement is a launch-time check, not an install-time one, which keeps
  `--ignore-scripts` working and keeps the failure visible to the user.
- The unsupported-platform message must name the supported targets and the
  `CONNDUIT_BINARY` escape hatch.

## Not answered here

- `npm pack --dry-run` contents and package allowlists — M07-03.
- Real install from the registry — requires published platform packages, M07-04.
- Exit-code behaviour when the engine is killed by a signal on Windows, which has
  no equivalent mechanism.
