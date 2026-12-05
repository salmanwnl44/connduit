# v0.2.0 Release Checklist

## Scope

- [ ] Every task in `docs/implementation/v0.2.0/WORK_BREAKDOWN.md` is closed by a merged pull request, or moved out of scope by an ADR.
- [ ] No configuration field exists without its behaviour.

## Quality

- [ ] The release workflow's gate passes on the tagged commit.
- [ ] The full suite passes on Linux, macOS, and Windows.
- [ ] `cargo deny check` and `cargo audit` pass with the TLS dependencies.
- [ ] No certificate or key is committed.

## Windows

- [ ] The Windows process test passes: start, proxy, `CTRL_BREAK`, drained exit 0.
- [ ] The release produces `connduit-<tag>-x86_64-pc-windows-msvc.zip`, attested and in `SHA256SUMS`.
- [ ] `@connduit/win32-x64-msvc` is published at the same version as the launcher.

## TLS

- [ ] Listener TLS: handshake, bounded handshake, and plaintext-refusal tests pass.
- [ ] Upstream TLS: trusted, untrusted, and custom-CA tests pass.

## Documentation

- [ ] The support matrix lists Windows and TLS only with CI evidence.
- [ ] The migration guide lists every breaking change since v0.1.0.
- [ ] The changelog has a 0.2.0 section.

## Security

- [ ] The three draft advisories are published with 0.2.0 as the patched version.

## Sign-off

- [ ] The maintainer creates the tag. An agent prepares the release but does not tag or publish.
