# ADR-0006: Windows is not a v0.1.0 release target

- **Status:** Accepted
- **Date:** 2026-11-30
- **Deciders:** Maintainer
- **Supersedes:** none
- **Superseded by:** ADR-0018, for v0.2.0 and later
- **Related:** `versions/connduit-v0.1.0-engineering-pack/SUPPORT_MATRIX.md`, `DISTRIBUTION.md`, `.github/workflows/release.yml`, issue M07-02

## Context

The v0.1.0 pack excludes Windows: `SUPPORT_MATRIX.md` says "Windows — Deferred to v0.3", and `DISTRIBUTION.md` lists it as "Not in v0.1.0".

The repository does the opposite. `v0.0.1` published `connduit-v0.0.1-x86_64-pc-windows-msvc.zip`, and CI builds and tests Windows on every pull request.

Both cannot stand. A published artefact is a support claim whether or not a document says otherwise: users download it, run it, and file bugs against it. Meanwhile deleting the CI job would discard a genuinely useful portability signal, because Rust code that compiles on Windows rarely has platform-specific defects that Linux and macOS miss.

## Decision

1. **Windows is not a supported v0.1.0 target.** The support matrix continues to say so.
2. **No Windows artefact is published** in the v0.1.0 release.
3. **CI keeps the Windows build and test job**, and it remains required. It is a correctness signal for portable code, not a support promise.
4. **The regression is stated explicitly** in the v0.1.0 release notes: v0.0.1 shipped a Windows binary, v0.1.0 does not, and the reason is scope.

## Consequences

- Windows users who installed v0.0.1 are told plainly that the next milestone does not carry them forward. Bad news, delivered deliberately rather than by omission.
- The CI matrix stays broad without implying support.
- Re-adding Windows later is a scope change with an ADR, not an accidental artefact.

## Alternatives considered

| Alternative | Rejected because |
|---|---|
| Publish Windows labelled "unsupported" | An artefact in the release page is read as supported, whatever the label says |
| Remove the Windows CI job | Loses a real portability signal for a platform that costs one job |
| Support Windows in v0.1.0 | Expands the platform promise without tests for Windows-specific behaviour |
