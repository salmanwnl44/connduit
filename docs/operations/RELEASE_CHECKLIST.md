# Release checklist — v0.2.0

**Owner:** maintainer
**Rule:** a human signs off. An agent may prepare the release but must not tag
or publish without explicit instruction (`AGENTS.md` §13).
**Previous release:** [`release-record-v0.1.0.md`](release-record-v0.1.0.md)

Nothing below is ticked. Each item is ticked by the person who checked it, with
the evidence beside it.

## 1. Preconditions

| Check | Command / evidence |
|---|---|
| `main` is green | every check on the commit to be tagged |
| Version matches everywhere | `Cargo.toml`, `npm/connduit/package.json` and its optional dependencies, and every `npm/platforms/*/package.json` are `0.2.0` |
| Changelog | `CHANGELOG.md` has `[0.2.0]` with the right date |
| Migration guide | `docs/operations/migration-v0.1.0-to-v0.2.0.md` |
| Support matrix | `docs/operations/SUPPORT_MATRIX.md` matches the release workflow |
| Scope | every issue in `docs/implementation/v0.2.0/WORK_BREAKDOWN.md` is closed |
| Required checks | branch protection matches `docs/engineering/QUALITY_GATES.md` §3.2 (issue #211) |

## 2. Gates

The release workflow runs these itself (`gate` job) and refuses to build if
they fail or if the tag is not on `main`. Run them locally first:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo +1.85.0 check --all-targets --locked
cargo doc --no-deps --document-private-items
cargo deny check
( cd npm/connduit && node --test )
```

## 3. Artefacts

| Artefact | Produced by |
|---|---|
| Four `.tar.gz` archives: Linux x64 glibc and musl, Linux ARM64, macOS ARM64 | `release.yml` `build` |
| `connduit-v0.2.0-x86_64-pc-windows-msvc.zip`, new in this release | `release.yml` `build` on `windows-latest` |
| `SHA256SUMS` over every archive and the SBOM | `release.yml` `publish` |
| `connduit-v0.2.0.cdx.json`, CycloneDX SBOM, new in this release | `release.yml` `publish` |
| Build provenance for the archives, the SBOM, and `SHA256SUMS` | `release.yml` `publish` |
| npm: the launcher and five platform packages, including `@connduit/win32-x64-msvc` for the first time | `release.yml` `npm`, needs `NPM_TOKEN` |
| crates.io: `connduit 0.2.0` | `release.yml` `crate`, needs `CARGO_REGISTRY_TOKEN` |
| Container image | not published; the `Dockerfile` is built and smoke-tested in CI |

**First-time items in this release.** They have never run, so watch them:

- the Windows build and its `7z` packaging step;
- staging `connduit.exe` into `npm/platforms/win32-x64-msvc`;
- publishing `@connduit/win32-x64-msvc`: the npm scope must allow a new
  package name, and the token must cover it;
- the `gate` job and the "tag is reachable from `main`" check;
- per-job permissions: only `publish` can create the release and attest;
- the SBOM generation and its attestation.

A failure in `build` or `gate` happens before anything is published. A failure
in `npm` after some packages are out is recoverable: the publish steps skip
versions already on the registry, so re-run the job.

## 4. Execute

1. Confirm `main` is the intended commit and CI is green.
2. If today is not the date under `[0.2.0]` in `CHANGELOG.md`, correct it first
   and merge that.
3. Create and push an annotated tag:

   ```bash
   git tag -a v0.2.0 -m "Connduit v0.2.0"
   git push origin v0.2.0
   ```

4. Watch the `Release` workflow: `verify`, `gate`, `build` (5), `publish`,
   `crate`, `npm`.

## 5. Verify the release

```bash
gh release view v0.2.0
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify connduit-v0.2.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit
gh attestation verify connduit-v0.2.0-x86_64-pc-windows-msvc.zip \
  --repo salmanwnl44/connduit
npm view @connduit/connduit version
npm view @connduit/win32-x64-msvc version
cargo search connduit --limit 1
```

On Linux or macOS, and on Windows:

- download the archive, run `connduit --version`, expect `connduit 0.2.0`;
- `connduit validate --config config/connduit.example.toml`, expect exit 0;
- `npm install --global @connduit/connduit`, then `connduit --version`.
- from a checkout of the tag: `sh examples/storefront/make-certs.sh`, then
  `node examples/storefront/check.mjs <path to the downloaded binary>`, expect
  `0 failed`. This is the released binary against real services, which the
  two commands above are not.

On Windows also: start it with a configuration, press Ctrl+C, and confirm it
exits 0 after draining.

## 6. Security advisories

Three draft advisories describe defects in v0.1.0 that v0.2.0 fixes. The fixes
are public on `main`; the advisories are not yet published.

| Advisory | Defect |
|---|---|
| GHSA-pq2x-f3cq-8j7w | encoded dot segments (`%2e%2e`) escaped the matched route prefix |
| GHSA-jpm6-7v67-fhvv | a client-aborted upload reached the upstream as a complete request |
| GHSA-vjv2-2x47-hxwf | a bodyless `POST` was replayed by the stale-connection retry |

After the release is verified:

1. In each advisory set **Patched versions** to `0.2.0` and **Affected
   versions** to `<= 0.1.0`.
2. Publish all three.
3. Deprecate the vulnerable npm versions, pointing at the fix:

   ```bash
   npm deprecate "@connduit/connduit@0.1.0" "Security fixes in 0.2.0; see the repository's security advisories"
   ```

4. Yank `connduit 0.1.0` on crates.io only if you want to stop new installs of
   it; yanking does not break existing lockfiles.

## 7. Record evidence

Fill in when the release is done.

| Item | Result |
|---|---|
| Release workflow run URL | |
| Tag commit | |
| Checksum of one archive, matched | |
| Attestation verified (Linux archive, Windows archive) | |
| SBOM attached | |
| crates.io version | |
| npm versions, all six packages | |
| Windows: `--version`, `validate`, Ctrl+C drain | |
| Advisories published | |
| Sign-off (human) | |

## 8. Rollback

A published npm or crates.io version cannot be replaced. If the release is
wrong:

1. deprecate the npm versions and, if needed, yank the crate version;
2. mark the GitHub release as a pre-release, or delete the tag **only** with
   maintainer agreement;
3. publish a patch release with the fix.

For an operator, rollback is a restart with the previous binary and the
previous configuration; see the migration guide, section 6.
