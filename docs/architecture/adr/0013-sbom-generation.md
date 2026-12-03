# ADR-0013: Generate a CycloneDX SBOM with `cargo cyclonedx`

- **Status:** Accepted
- **Date:** 2026-12-03
- **Deciders:** Maintainer
- **Supersedes:** none
- **Superseded by:** none
- **Related:** `docs/engineering/RELEASE_ENGINEERING.md`, `.github/workflows/release.yml`, `.github/workflows/ci.yml`, issue #187

## Context

`docs/engineering/RELEASE_ENGINEERING.md` lists an SBOM as a required release
artefact (`SPDX or CycloneDX`). v0.1.0 shipped without one, so the standard and
the release disagreed. Either the standard changes or the release does.

An SBOM answers a question that `Cargo.lock` answers poorly for anyone outside
the build: which components, at which versions, with which licences, are inside
the artefact a user downloaded.

## Decision

Generate a **CycloneDX 1.6 JSON** document with **`cargo cyclonedx`**
(`cargo-cyclonedx`, currently 0.5.x) from `Cargo.lock`, and treat it as a
release artefact.

1. **Generation is continuous.** A `SBOM` job in `ci.yml` builds the document on
   every pull request and asserts it against `cargo metadata`. A generator that
   breaks is discovered on a pull request, not during a release.
2. **Generation resolves all targets.** `--target all` includes the
   platform-specific dependency graph, so the document describes every published
   archive rather than only the runner's host.
3. **The release attaches and attests it.** `connduit-<tag>.cdx.json` joins the
   archives, is covered by `SHA256SUMS`, and is signed by
   `actions/attest-build-provenance` like the binaries.
4. **`SOURCE_DATE_EPOCH` is set to the commit time** so an unchanged commit
   produces an unchanged document.

The document's subject is the crate itself (`metadata.component`); dev-only
dependencies are excluded by the tool, which is correct: they are not in the
artefact. The CI check therefore asserts that every non-dev dependency declared
in the manifest appears, not that the document equals `Cargo.lock`.

## Consequences

- `RELEASE_ENGINEERING.md` becomes true instead of aspirational.
- One more CI tool. It is installed in the job that needs it and never enters the
  binary, the dependency graph, or the MSRV.
- The SBOM describes the dependency graph, not a vulnerability verdict. It makes
  the "is this component in the release?" question answerable; it does not
  answer "is this component safe?" — that is `cargo-deny` and `cargo audit`.
- Dev-dependency drift is invisible in the SBOM. Accepted: dev dependencies are
  not shipped.

## Alternatives considered

| Alternative | Rejected because |
|---|---|
| `syft` (Anchore) | General-purpose and container-first; heavier to install, and it would rescan what Cargo already resolved. Useful later for the image, not needed for the crate |
| `cargo sbom` / SPDX | Valid format, but CycloneDX has broader downstream tooling and the crate tooling is more mature |
| Hand-rolled generator over `Cargo.lock` | Cheapest to start and wrong in the details: licence expressions, dependency graph edges, and hashes are exactly where hand-rolled SBOMs fail review |
| Keep `Cargo.lock` as the SBOM | A lockfile is not an SBOM: no licence claims, no format a scanner can ingest, no attestation target |
| Drop the SBOM requirement from the standard | The requirement is cheap to meet and is a real supply-chain expectation; deleting it to match reality would be the wrong direction |
