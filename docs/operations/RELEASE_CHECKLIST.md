# Release checklist — v0.1.0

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
| Four `.tar.gz` binaries | `release.yml` `build` |
| `SHA256SUMS` | `release.yml` `publish` |
| Build provenance attestations | `release.yml` `publish` |
| Container image | built and smoke-tested by CI (image is not published yet) |
| npm platform packages + launcher | `release.yml` `npm`, requires `NPM_TOKEN` |

Windows produces **no** artefact (ADR-0006).

## 4. Execute

1. Confirm `main` is the intended commit and CI is green.
2. Confirm the version is `0.1.0` in the crate and all npm manifests.
3. Create and push an annotated tag:

   ```bash
   git tag -a v0.1.0 -m "Connduit v0.1.0"
   git push origin v0.1.0
   ```

4. Watch the `Release` workflow: `verify`, `build` (4), `publish`, `npm`.
5. If `npm` fails for a missing secret, stop; do not retry blindly. Configure
   `NPM_TOKEN` and re-run the job.

## 5. Verify the release

```bash
gh release view v0.1.0
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit
npm view connduit version
```

Download one archive, run `connduit --version`, and start it with
`validate --config` against the example.

## 6. Record evidence

| Item | Result |
|---|---|
| CI run URL | |
| Tag commit | |
| Artefact checksums matched | |
| Attestation verified | |
| Container smoke job | |
| npm versions | |
| Post-release smoke (`--version`, `validate`) | |
| Sign-off (human) | |

## 7. Rollback

A published npm version cannot be unpublished reliably. If the release is
wrong:

1. deprecate the npm versions (`npm deprecate`);
2. mark the GitHub release as a pre-release or delete the tag **only** with
   maintainer agreement;
3. publish a patch release with the fix.

The binary has no hot reload; rollback is a restart with the previous build and
configuration.
