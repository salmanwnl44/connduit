# Releasing

**Workflow:** `.github/workflows/release.yml`
**Trigger:** a tag matching `v*`
**Targets:** five, including Windows x64 from v0.2.0 (ADR-0018)

## Preconditions

1. `Cargo.toml` and the npm packages carry the same version as the tag.
2. CI on `main` is green.
3. `CHANGELOG.md` describes the release.
4. The release checklist has been walked and its evidence recorded.

The workflow's `verify` job fails if the tag and crate version differ.

## The release gate

Branch protection covers `main`, not tags, so the workflow does not rely on
"CI was green". After `verify`, the `gate` job must pass before anything is
built or published:

| Check | Why |
|---|---|
| The tagged commit is reachable from `main` | a tag on a side branch cannot ship |
| `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --all-features --locked` | the same gate as a pull request |
| `cargo deny check` | advisories, licences, and sources at release time |
| `node --test` in `npm/connduit` | the launcher that is about to be published |

`build`, `publish`, `crate`, and `npm` all depend on it. CI runs on `main` are
not cancelled by a later push, so each merged commit also keeps its own result.

## Artefacts

| Target | Archive |
|---|---|
| `x86_64-unknown-linux-gnu` | `connduit-<tag>-x86_64-unknown-linux-gnu.tar.gz` |
| `aarch64-unknown-linux-gnu` | `connduit-<tag>-aarch64-unknown-linux-gnu.tar.gz` |
| `x86_64-unknown-linux-musl` | `connduit-<tag>-x86_64-unknown-linux-musl.tar.gz` |
| `aarch64-apple-darwin` | `connduit-<tag>-aarch64-apple-darwin.tar.gz` |
| `x86_64-pc-windows-msvc` | `connduit-<tag>-x86_64-pc-windows-msvc.zip` (contains `connduit.exe`) |

Plus `SHA256SUMS`.

Windows x64 is a Tier 1 target from v0.2.0 (ADR-0018). Its archive is a `.zip`,
built on a Windows runner, and is covered by `SHA256SUMS` and by build
provenance like the others.

## Registry metadata is per version

Both npm and crates.io freeze package metadata with the published version:
`description`, `homepage`, `keywords`, and the rendered README. A wrong link
cannot be corrected on an existing version, only in the next one. Check the
metadata in the diff before tagging, because the fix costs a release.

## Verify a download

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

## SBOM

Every release attaches `connduit-<tag>.cdx.json`, a CycloneDX 1.6 document
generated from `Cargo.lock` by `cargo cyclonedx` (ADR-0013). It covers every
supported target, is listed in `SHA256SUMS`, and is attested like the archives.

Regenerate it locally:

```bash
cargo install cargo-cyclonedx --locked
cargo cyclonedx --format json --spec-version 1.6 --target all --override-filename connduit.cdx
```

The document describes the dependency graph, not a vulnerability verdict.
`cargo deny` and `cargo audit` answer the second question.

## Verify provenance

Every archive, `SHA256SUMS`, and the SBOM are attested by
`actions/attest-build-provenance`:

```bash
gh attestation verify connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit
```

The attestation binds the artefact to the workflow, the commit, and the
repository. A mismatch means the file did not come from a release run.

## crates.io

`cargo install connduit` is the source channel. The release workflow publishes
the crate after the builds succeed, using the `CARGO_REGISTRY_TOKEN` secret.

- Without the secret the step is skipped with a warning; the rest of the release
  still completes.
- A version that is already on crates.io is skipped, so re-running a release is
  safe.
- crates.io cannot replace a published version. A wrong upload is yanked, never
  overwritten, so the fix ships as the next patch release.

To publish an already-tagged commit by hand:

```bash
cargo publish --dry-run --locked   # verify the package first
cargo publish --locked
```

The crate ships 110 files: `src/`, `tests/`, `Cargo.toml`, `Cargo.lock`, the
README, the license, and the changelog. CI, the npm launcher, the fuzz crate,
and the engineering docs are excluded through `exclude` in `Cargo.toml`; they
belong to the repository, not to the crate.

Recovery: run the **Publish to crates.io** workflow with the release tag as
`ref`.

A tag is immutable, and the crate metadata is read from the checked-out commit:
a tag cut before this channel existed still carries `publish = false` and
cannot be published. When the only difference between `main` and such a tag is
crate metadata and documentation, dispatch with `ref=main`; the version in
`Cargo.toml` must still match the release being published.

## npm dist-tag

Releases are published with `--tag latest` (ADR-0016). A pre-release such as
`0.2.0-rc.1` must be published with `--tag next` instead, so a plain
`npm install` never delivers it.

Both publish steps skip a version that is already on the registry, so a
release whose npm job failed part-way can simply be re-run.

## Recovering a failed npm step

The platform packages and the launcher publish separately. If the launcher
fails after the platform packages are live, do **not** cut a new version.

1. Fix the cause in the workflow.
2. Run the **Publish npm launcher** workflow (`workflow_dispatch`) with the
   release tag as `ref`.
3. Verify with `npm view @connduit/connduit version`.

The launcher must be published with a directory path beginning `./`: npm parses
`npm/connduit` as the GitHub shorthand `github:npm/connduit` and tries to clone
it instead of publishing the directory.

## Failure modes

| Symptom | Cause |
|---|---|
| `tag does not match crate version` | bump `Cargo.toml` before tagging |
| `is not reachable from main` | the tag was created on a commit that was never merged |
| `Quality gate` fails | the tagged commit does not pass the gate; fix on `main` and tag the fixed commit |
| An attestation step fails | missing `id-token`/`attestations` permission; both are declared on the `publish` job, the only one that needs them |
| A build fails only on Windows | MSVC-specific code or the `7z` packaging step; the `Test (windows-latest)` CI job builds the same target |
| A build fails only on ARM | the cross linker package or `--config` linker path |
| `fail_on_unmatched_files` | an archive was not produced; read the build job |
| `git ls-remote ssh://git@github.com/npm/...` during publish | the package path was parsed as a GitHub shorthand; prefix it with `./` |
| `status 400` and "A verified email address is required to publish crates" | the crates.io account email is unverified; confirm it at <https://crates.io/settings/profile> |
| crates.io `status 403` | the token lacks `publish-new`/`publish-update`, or its crate scope excludes `connduit` |
