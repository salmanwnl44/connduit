# Release record — v0.1.0

This is the checklist as it was walked for v0.1.0, kept as the record of that
release. The current checklist is [`RELEASE_CHECKLIST.md`](RELEASE_CHECKLIST.md).

**Owner:** maintainer
**Rule:** a human signs off. An agent may prepare the release but must not tag
or publish without explicit instruction (`AGENTS.md` §13).

## 1. Preconditions

| Check | Command / evidence |
|---|---|
| `main` is green | every required check on the latest commit |
| Version matches everywhere | `Cargo.toml`, `npm/connduit/package.json`, and every `npm/platforms/*/package.json` are `0.1.0` |
| Changelog describes the break | `CHANGELOG.md` has the v0.1.0 section and the schema migration |
| Migration guide exists | `docs/operations/migration-v0.0.1-to-v0.1.0.md` |
| Support matrix is accurate | `docs/operations/SUPPORT_MATRIX.md` matches the release workflow |
| Local gates | see §2 |

The release workflow's `verify` job fails if the tag disagrees with the crate or
any npm manifest.

## 2. Gates

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo +1.85.0 check --all-targets --locked
cargo doc --no-deps --document-private-items
cargo deny check
```

Record each result. A failing gate stops the release.

## 3. Artefacts

| Artefact | Produced by |
|---|---|
| Four `.tar.gz` binaries and one Windows `.zip` | `release.yml` `build` |
| `SHA256SUMS` | `release.yml` `publish` |
| Build provenance attestations | `release.yml` `publish` |
| Container image | built and smoke-tested by CI (image is not published yet) |
| npm platform packages + launcher | `release.yml` `npm`, requires `NPM_TOKEN` |

Windows x64 produces `connduit-<tag>-x86_64-pc-windows-msvc.zip` from v0.2.0 (ADR-0018). The evidence recorded below is for v0.1.0, which had no Windows artefact.

## 4. Execute

1. Confirm `main` is the intended commit and CI is green.
2. Confirm the version is `0.1.0` in the crate and all npm manifests.
3. Create and push an annotated tag:

   ```bash
   git tag -a v0.1.0 -m "Connduit v0.1.0"
   git push origin v0.1.0
   ```

4. Watch the `Release` workflow: `verify`, `gate`, `build` (4), `publish`,
   `crate`, `npm`. Nothing is built unless `gate` passes.
5. If `npm` fails for a missing secret, stop; do not retry blindly. Configure
   `NPM_TOKEN` and re-run the job. `crate` is skipped with a warning when
   `CARGO_REGISTRY_TOKEN` is absent, so an unset crates.io secret does not fail
   the release.

## 5. Verify the release

```bash
gh release view v0.1.0
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit
npm view @connduit/connduit version
cargo search connduit --limit 1
```

Download one archive, run `connduit --version`, and start it with
`validate --config` against the example.

## 6. Record evidence

Release of 2026-12-02 (v0.1.0, npm publication completed by a recovery run):

| Item | Result |
|---|---|
| CI run URL | <https://github.com/salmanwnl44/connduit/actions/runs/46816321521> (build/publish), <https://github.com/salmanwnl44/connduit/actions/runs/46823785621> and <https://github.com/salmanwnl44/connduit/actions/runs/46824473343> (launcher recovery) |
| Tag commit | `9dc50b7` |
| Artefact checksums matched | yes: `connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz` = `6300ce28910cfc7ce6a8728443e39d287d5d809f341f7e7f534e28ae3284196d` |
| Attestation verified | yes: `gh attestation verify … --repo salmanwnl44/connduit` exits 0 |
| Container smoke job | pass on pull requests (job `Container`, e.g. run 46823367671) |
| SBOM | not in v0.1.0; produced and attested from the next release on (ADR-0013) |
| crates.io version | `0.1.0` published from `388fd1d` on `main` (run <https://github.com/salmanwnl44/connduit/actions/runs/46831912158>); `cargo search connduit` prints `0.1.0`, 136 KiB, MIT |
| npm versions | `@connduit/connduit`, `@connduit/linux-x64-gnu`, `@connduit/linux-x64-musl`, `@connduit/linux-arm64-gnu`, `@connduit/darwin-arm64` all `0.1.0` |
| Post-release smoke (`--version`, `validate`) | `cargo build --release --locked`; `connduit 0.1.0`; `validate --config config/connduit.example.toml` exits 0 |
| Sign-off (human) | Salman Ansari, 2026-12-02 |

Two publication issues were found and fixed during the release:

1. the launcher step ran `npm publish npm/connduit`, which npm parsed as the GitHub shorthand `github:npm/connduit`; it now uses `./npm/connduit`;
2. the unscoped `connduit` name is refused for this account (`403`), so the launcher is published as `@connduit/connduit` (the installed command remains `connduit`).

npm also records a `0.0.0-stage` placeholder version for a new package; it is not installable and `latest` points at `0.1.0`.

## 7. Rollback

A published npm version cannot be unpublished reliably. If the release is
wrong:

1. deprecate the npm versions (`npm deprecate`);
2. mark the GitHub release as a pre-release or delete the tag **only** with
   maintainer agreement;
3. publish a patch release with the fix.

The binary has no hot reload; rollback is a restart with the previous build and
configuration.
