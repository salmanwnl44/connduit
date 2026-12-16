# Release checklist

**Release in preparation:** v0.3.0 — section 0. Sections 1 to 8 are the
procedure, written for v0.2.0 and reused unchanged, with that release's and
v0.2.1's recorded evidence still in them.

**Owner:** maintainer
**Rule:** a human signs off. An agent may prepare the release but must not tag
or publish without explicit instruction (`AGENTS.md` §13).
**Previous release:** [`release-record-v0.1.0.md`](release-record-v0.1.0.md)

Nothing below is ticked. Each item is ticked by the person who checked it, with
the evidence beside it.

## 0. v0.3.0 — prepared by an agent, awaiting the maintainer

Everything in this section is **prepared, not done**. `AGENTS.md` §13 bars an
agent from tagging or publishing without explicit instruction, so the steps that
touch a registry or a tag are listed for the maintainer and are deliberately not
ticked.

### 0.1 What is ready

| Item | State |
|---|---|
| Scope | Every issue in `docs/implementation/v0.3.0/WORK_BREAKDOWN.md` is closed. Six register items moved to later milestones with reasons recorded; #330 was declared in 0.3.0 scope and moved to 0.4.0, which is recorded on the issue |
| Release gates | All ten gates in that document's section 6 carry evidence from the released revision. An eleventh was **removed** rather than met: in 0.3.0 nothing can make a target ineligible, so it would have shipped an `Outcome` whose counter is always zero (D11, #405) |
| Throughput and memory | Re-measured 2026-12-16 against `v0.2.1` on the release revision: no measurable difference at one route, 8.3% less resident memory, 30.8% more throughput and 39.3% less memory at 201 routes. `docs/engineering/PERFORMANCE_BASELINE.md` section 9. The earlier run predated the throughput floor and could not have satisfied this |
| Changelog | `[Unreleased]` holds the v0.3.0 entries, including the `ValidatedUpstream` breaking library change, and its subsections are in Keep a Changelog order |
| Decisions | Every `[DECISION]` is answered and recorded in an ADR. ADR-0026 was written for D08, which had been answered in the work breakdown and in #398 with no ADR — the gate caught that |

### 0.2 What the maintainer still has to do

1. **Bump the version.** Not done here on purpose: `main` should not advertise a
   version that is not published. Every place it appears:
   - `Cargo.toml`
   - `npm/connduit/package.json` and its optional dependencies
   - every `npm/platforms/*/package.json`
   - **`fuzz/Cargo.lock`** — regenerate it with cargo, never by hand. It
     currently says `connduit 0.2.0` against a `Cargo.toml` of `0.2.1`, because
     the fuzz job is the only CI job that resolves without `--locked` and so
     never fails on a stale lockfile (#438)
2. Rename `[Unreleased]` to `[0.3.0]` with the date.
3. Run section 2's gates on the tag commit, then sections 3 to 7.
4. **Fill the `Sign-off (human)` row in the v0.2.1 record below**, which is still
   empty for a release that shipped, and decide whether
   `Linux and macOS archives run by hand: Not done` is to be closed out.
5. #367 (deprecate the npm `0.1.0` packages) is **deferred to 0.8.0**, carried on
   its own issue rather than left as a loose end in this document.

### 0.3 Known gaps, declared

- The `src/config/validation.rs` mutation sweep is carried to 0.4.0 (#436): the
  run in the working copy is from 2026-12-10 at a scope this repository already
  knows over-reports by 44%, so its survivors are re-measured rather than
  counted.
- The release gate for the fuzz lockfile and `--locked` is 0.4.0 work (#438);
  only the regeneration in step 1 above belongs to this release.

---

## 1. Preconditions

| Check | Command / evidence |
|---|---|
| `main` is green | every check on the commit to be tagged |
| Version matches everywhere | `Cargo.toml`, `npm/connduit/package.json` and its optional dependencies, every `npm/platforms/*/package.json`, and the `connduit` entry in `fuzz/Cargo.lock` are `0.2.0`. Regenerate the lockfile with cargo — `cargo metadata --manifest-path fuzz/Cargo.toml` suffices and changes only that one line — never by hand (`AGENTS.md`). **Added 2026-12-16 (#438):** this row omitted `fuzz/Cargo.lock`, which is why it sat at `0.2.0` through the whole of v0.2.x while `Cargo.toml` read `0.2.1`. CI now fails on the mismatch instead of hiding it, so skipping this step turns the fuzz job red |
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
| Release workflow run URL | https://github.com/salmanwnl44/connduit/actions/runs/47800354925 (all ten jobs succeeded, 2026-12-07) |
| Tag commit | `dcb032b` on `main` |
| Checksum of one archive, matched | `connduit-v0.2.0-x86_64-pc-windows-msvc.zip`: `9794806b563f88411f61715aaea7eeb28f7b1029360b4a55082d3bf68c1a2c07`; `sha256sum -c SHA256SUMS` reports OK for all six files |
| Attestation verified (Linux archive, Windows archive) | `gh attestation verify` exits 0 for the Linux x64 archive, the Windows archive, the SBOM, and `SHA256SUMS` |
| SBOM attached | `connduit-v0.2.0.cdx.json`, 219,348 bytes |
| crates.io version | `0.2.0` |
| npm versions, all six packages | `0.2.0` for the launcher and all five platform packages, `@connduit/win32-x64-msvc` for the first time. The registry took about five minutes to serve two of them |
| Windows: `--version`, `validate`, Ctrl+C drain | Released archive: `connduit 0.2.0`; `validate` exits 0; storefront check 121 of 121; AI gateway check 47 of 47. `npm install @connduit/connduit@0.2.0`, then `connduit --version`: `connduit 0.2.0`. Ctrl+C drain was not run by hand; `tests/windows_process_tests.rs` covers it in CI |
| Linux and macOS archives run by hand | Not done: verified by checksum and attestation only |
| Advisories published | All three published on 2026-12-07 with affected `<= 0.1.0` and patched `0.2.0`. GHSA-vjv2-2x47-hxwf went out before the release existed and had its patched version set afterwards. GHSA-pq2x-f3cq-8j7w needed the stale pull request in its private fork closed (unmerged) first. The npm `0.1.0` deprecation in section 6, step 3, is not done yet |
| Sign-off (human) | |

Prepared by an agent on the maintainer's instruction. The tag was pushed by
the agent after the maintainer confirmed it.

### v0.2.1 (2026-12-08)

A patch release: the fix for GHSA-3gfq-p833-x2r9 and the two fixes already on
`main` (#308, #311). Same checklist; no new artefact types.

| Item | Result |
|---|---|
| Release workflow run URL | https://github.com/salmanwnl44/connduit/actions/runs/48123891320 (every job succeeded) |
| Tag commit | `cc49705` on `main`, the merge of #325 |
| Checksum of one archive, matched | `connduit-v0.2.1-x86_64-pc-windows-msvc.zip`: `c376bbf04b864f405aecd988dc726167f86bcb7eaa5708d701812ce55f3f472c`; `sha256sum -c SHA256SUMS` reports OK |
| Attestation verified | `gh attestation verify` exits 0 for the Windows archive. The other archives were not checked |
| SBOM attached | `connduit-v0.2.1.cdx.json`, 219,348 bytes |
| crates.io version | `0.2.1` |
| npm versions, all six packages | `0.2.1` for the launcher and all five platform packages |
| Windows: released binary | `connduit 0.2.1`; `examples/delivery-platform/lab.mjs --quick` 121 of 121 |
| Linux and macOS archives run by hand | Not done |
| Advisory published | GHSA-3gfq-p833-x2r9, 2026-12-08, affected `<= 0.2.0`, patched `0.2.1`. The fix went through public pull request #325 about fifteen minutes before the release, because an advisory fork cannot be merged through the API and has no CI; the maintainer agreed to that |
| Sign-off (human) | |

Prepared by an agent on the maintainer's instruction. The tag was pushed by
the agent after the maintainer confirmed it.

## 8. Rollback

A published npm or crates.io version cannot be replaced. If the release is
wrong:

1. deprecate the npm versions and, if needed, yank the crate version;
2. mark the GitHub release as a pre-release, or delete the tag **only** with
   maintainer agreement;
3. publish a patch release with the fix.

For an operator, rollback is a restart with the previous binary and the
previous configuration; see the migration guide, section 6.
