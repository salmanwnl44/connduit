# Release Engineering

**Status:** Binding
**Owner:** Maintainer
**Scope:** versioning, changelog, release gates, artifacts, rollback, and post-release verification.

A release is a promise: this artifact, built from this commit, with this evidence, is safe to run. The process exists to make that promise verifiable.

---

## 1. Versioning

Connduit follows [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html), with pre-1.0 caveats:

- `0.x.y`: `x` may contain breaking changes; `y` is a compatible fix or addition.
- `1.0.0` and later: standard SemVer.
- A breaking change before `1.0` is still called out explicitly in the changelog and, where relevant, in an ADR.
- The configuration schema and public library API have their own compatibility notes; a version bump must state which surfaces changed.

Version is set in `Cargo.toml`. Tags use `v<version>` (for example, `v0.1.0`).

---

## 2. Branching and tags

- **Trunk-based:** `main` is always releasable.
- **Release tags:** annotated tags on `main`, signed once signing is configured.
- **Release branches:** not used for `0.x`. If a security fix must ship from an older line, create `release/0.x` and document it.
- **Hotfixes:** branch from the release tag, fix, test, tag a patch, and merge back to `main`.
- **No force pushes** to `main` or to release tags.

---

## 3. Changelog

`CHANGELOG.md` follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Rules:

- Every user-visible change has an entry under `Unreleased`.
- Categories: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, `Security`.
- Entries describe the user-visible effect, not the implementation detail.
- Breaking changes are marked **BREAKING** and include migration guidance.
- The changelog is updated in the same PR as the change, not at release time.
- The release commit moves `Unreleased` entries under the new version and date.

---

## 4. Release checklist

### 4.1 Pre-release

- [ ] `main` is green on the exact commit to be tagged.
- [ ] All G0–G2 gates pass.
- [ ] `cargo deny check` and `cargo audit` are clean.
- [ ] Full test suite passes on Linux, Windows, and macOS.
- [ ] Fuzz targets have run for the agreed duration with no findings.
- [ ] Load/soak results are within budget; no unexplained regression.
- [ ] No open Critical or High security findings.
- [ ] `CHANGELOG.md` is complete and reviewed.
- [ ] Version in `Cargo.toml` is correct; `Cargo.lock` is updated.
- [ ] Documentation reflects the release, including configuration reference.
- [ ] Migration notes exist for breaking changes.
- [ ] Rollback has been rehearsed and is documented.
- [ ] Post-release verification plan is written.

### 4.2 Build

- [ ] Build from a clean checkout of the tagged commit.
- [ ] Use the pinned toolchain and locked dependencies (`--locked`).
- [ ] Produce a reproducible artifact; record the build environment.
- [ ] Generate an SBOM (ADR-0013; the release workflow does this automatically).
- [ ] Generate checksums; sign artifacts once signing is configured.
- [ ] Verify the artifact starts and passes a smoke test.

### 4.3 Publish

- [ ] Tag `v<version>` and push the tag.
- [ ] Create a GitHub release with the changelog section and artifact links.
- [ ] Publish checksums and verification instructions.
- [ ] Publish the advisory if the release contains a security fix.
- [ ] Announce the release with scope, breaking changes, and upgrade steps.

### 4.4 Post-release

- [ ] Deploy to a canary or staging environment.
- [ ] Verify health, error rate, latency, and saturation for the observation window.
- [ ] Promote progressively; stop on SLO burn.
- [ ] Confirm the version reported by the running binary.
- [ ] Watch for at least one full traffic cycle before declaring success.
- [ ] Record the release in the changelog and the operations log.

---

## 5. Artifacts

| Artifact | Required | Notes |
|---|---|---|
| Binary | Yes | Per supported platform |
| `Cargo.lock` | Yes | Committed; used with `--locked` |
| SBOM | Yes | CycloneDX 1.6 JSON (`cargo cyclonedx`, ADR-0013); attached and attested with the archives |
| Checksums | Yes | SHA-256 |
| Signature | Once supported | Sigstore or equivalent |
| Container image | If distributed | Pinned base, non-root, minimal |
| Source archive | Yes | GitHub tag archive is acceptable |
| npm packages | Yes | Launcher plus one package per supported platform |
| crates.io crate | Yes | Source crate, published from the release tag |
| Release notes | Yes | From `CHANGELOG.md` |

Artifacts are immutable. Never replace a published artifact; publish a new patch version.

---

## 6. Rollback

Every release must have a rollback path before it ships.

- **Binary rollback:** redeploy the previous tag; configuration must remain compatible.
- **Configuration rollback:** keep the previous validated snapshot; a failed reload must not change the active config.
- **Database/state:** the gateway should be stateless. If state is added, a migration and rollback plan are mandatory.
- **Artifact rollback:** keep the last known-good artifact available and verified.
- **Time to rollback:** measure it. If it exceeds the incident SLO, fix the process.

Rollback triggers:

- 5xx rate above the SLO for 5 minutes;
- p99 latency above 2× baseline for 10 minutes;
- FD or memory growth that does not stabilize;
- a security finding in the release.

---

## 7. Hotfix process

1. Create a branch from the affected release tag.
2. Add a failing regression test.
3. Implement the smallest fix.
4. Run the full gate plus the security scan.
5. Tag a patch release.
6. Merge the fix back to `main`.
7. Publish an advisory if the fix is security-relevant.

Hotfixes do not skip gates. If a gate cannot run, the exception is recorded and approved by the maintainer.

---

## 8. Compatibility policy

| Surface | Compatibility rule |
|---|---|
| Public library API | SemVer; deprecate before removal |
| Configuration schema | Versioned; unknown keys rejected; migrations documented |
| Wire behavior | Specified in `DESIGN.md`; changes require an ADR |
| Metrics and log fields | Treated as an API; rename with a transition period |
| Error codes | Stable; new codes are additive |

Deprecation:

- Announce in the changelog and docs.
- Keep the old behavior for at least one minor release.
- Emit a warning log or metric when the deprecated path is used.
- Remove only in a major release, or in a pre-1.0 minor with an explicit **BREAKING** note.

---

## 9. Supply chain

- Build with `--locked` and the pinned toolchain.
- Fetch only from crates.io; deny unknown registries and git sources.
- Review build scripts and procedural macros.
- Generate an SBOM for every release (ADR-0013) and attest it with the binaries.
- Sign artifacts and publish verification instructions once supported.
- Keep the release environment isolated from development credentials.
- Retain build logs and provenance for audit.

---

## 10. Release roles

| Role | Responsibility |
|---|---|
| Release owner | Runs the checklist, owns the decision to ship |
| Reviewer | Confirms gates and changelog |
| Security reviewer | Confirms no open High/Critical findings (for security releases) |
| Operator | Deploys, observes, and rolls back if needed |

For a solo maintainer, the same person may hold multiple roles, but the checklist and cooling-off still apply.

---

## 11. Post-release review

Within five working days of a release:

- Did any gate fail or get waived? Why?
- Did the rollout reveal a telemetry gap?
- Was the rollback path exercised or validated?
- Did the changelog accurately describe the change?
- Are follow-ups assigned with owners and dates?

A release that required a waiver is reviewed before the next release.

---

## 12. Release anti-patterns

| Anti-pattern | Risk | Fix |
|---|---|---|
| Tagging from a dirty tree | Unreproducible artifact | Build from a clean checkout |
| Skipping the changelog | Users cannot assess impact | Update in the PR |
| Replacing an artifact | Breaks verification | Publish a new patch |
| Releasing on a Friday without coverage | Longer incident | Schedule or ensure on-call |
| No rollback rehearsal | Panic during an incident | Rehearse before shipping |
| Waiving security gates | Known vulnerability shipped | Fix or delay |
| "It passed locally" | Environment drift | CI on the exact SHA |
