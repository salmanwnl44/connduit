# Releasing

**Workflow:** `.github/workflows/release.yml`
**Trigger:** a tag matching `v*`
**Decision:** D2 — Windows is not a v0.1.0 release target (ADR-0006)

## Preconditions

1. `Cargo.toml` and the npm packages carry the same version as the tag.
2. CI on `main` is green.
3. `CHANGELOG.md` describes the release.
4. The release checklist has been walked and its evidence recorded.

The workflow's `verify` job fails if the tag and crate version differ.

## Artefacts

| Target | Archive |
|---|---|
| `x86_64-unknown-linux-gnu` | `connduit-<tag>-x86_64-unknown-linux-gnu.tar.gz` |
| `aarch64-unknown-linux-gnu` | `connduit-<tag>-aarch64-unknown-linux-gnu.tar.gz` |
| `x86_64-unknown-linux-musl` | `connduit-<tag>-x86_64-unknown-linux-musl.tar.gz` |
| `aarch64-apple-darwin` | `connduit-<tag>-aarch64-apple-darwin.tar.gz` |

Plus `SHA256SUMS`.

Windows is deliberately absent. CI still builds `x86_64-pc-windows-msvc` on
every pull request as a portability signal, but no Windows archive is attached
to a release.

## Verify a download

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

## Verify provenance

Every archive and `SHA256SUMS` is attested by
`actions/attest-build-provenance`:

```bash
gh attestation verify connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit
```

The attestation binds the artefact to the workflow, the commit, and the
repository. A mismatch means the file did not come from a release run.

## Failure modes

| Symptom | Cause |
|---|---|
| `tag does not match crate version` | bump `Cargo.toml` before tagging |
| An attestation step fails | missing `id-token`/`attestations` permission; both are declared at the top of the workflow |
| A build fails only on ARM | the cross linker package or `--config` linker path |
| `fail_on_unmatched_files` | an archive was not produced; read the build job |
