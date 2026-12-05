# ADR-0018: Windows x64 is a Tier 1 target from v0.2.0

**Status:** accepted
**Date:** 2026-12-06
**Issue:** #249 (v0.2.0 M00-02)
**Supersedes:** ADR-0006, for v0.2.0 and later

## Context

ADR-0006 kept Windows out of the v0.1.0 platform promise: no artefact was
published, while CI kept building and testing Windows as a portability signal.
The reason was not a known defect. It was that nothing tested Windows-specific
behaviour, shutdown above all, and an artefact is a support claim.

Since then the Windows job has stayed required and green through every change,
including the idle-deadline, body, and telemetry rewrites after the audit. The
original design placed Windows in its v0.3. The maintainer has asked for it in
the next version.

What Windows actually lacks today is narrow:

- shutdown handles only Ctrl+C; there is no equivalent of `SIGTERM` for a
  supervisor to send;
- no test starts the built binary on Windows and proves a drained exit;
- no release archive or npm package exists.

## Decision

`x86_64-pc-windows-msvc` is a Tier 1 target from v0.2.0, with the same meaning
as the other four: the full suite runs in a required CI job, the release
workflow publishes an attested artefact, and the npm launcher installs it.

The Windows contract is `versions/connduit-v0.2.0-engineering-pack/WINDOWS.md`.
Its essentials:

- **Shutdown.** `CTRL_C`, `CTRL_BREAK`, `CTRL_CLOSE`, and `CTRL_SHUTDOWN` each
  start the same bounded drain that `SIGINT` and `SIGTERM` start on Unix.
  `CTRL_BREAK` is the event a supervisor sends to a process group, so it is the
  practical stand-in for `SIGTERM`.
- **Artefact.** `connduit-<tag>-x86_64-pc-windows-msvc.zip` containing
  `connduit.exe`, in `SHA256SUMS` and attested.
- **npm.** `@connduit/win32-x64-msvc`. The launcher does not forward signals on
  Windows, because the console delivers control events to every attached
  process.
- **Evidence.** A process test on Windows starts the binary, forwards a
  request, sends `CTRL_BREAK`, and asserts a drained exit 0.

## Excluded

- Running as a Windows service. There is no Service Control Manager
  integration; an operator who needs one wraps the binary.
- Windows on ARM64.
- A Windows container image.

## Consequences

- A Windows-only failure now blocks a release, not only a merge.
- The release takes one more build job and the npm publish one more package,
  which must stay in version lockstep with the rest.
- Where Windows ends a process sooner than the ten-second drain bound (console
  close, system shutdown), Windows wins; the runbook must say so.
- The file-descriptor budget has no Windows equivalent. The existing floor
  applies, and the rule is documented rather than emulated.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Keep Windows as an untested portability signal | The platform already passes the suite; what is missing is small and testable |
| Publish an archive without the shutdown work | An artefact that cannot be stopped cleanly by a supervisor is not supportable |
| Add Service Control Manager integration now | A new dependency or `unsafe` FFI for one deployment style; out of proportion for this version |
