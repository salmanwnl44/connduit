# ADR-0016: Publish npm packages to the `latest` dist-tag before 1.0

**Status:** accepted
**Date:** 2026-12-05
**Issue:** #210
**Amends:** v0.1.0 design section 16.4, `DISTRIBUTION.md`

## Context

The design says pre-1.0 npm releases use the `next` dist-tag. The release
workflow never passed `--tag`, so `0.1.0` of all five packages was published to
`latest`, and the README install command (`npm install --global
@connduit/connduit`) relies on that.

npm always has a `latest` tag for a package once one version exists, and it
cannot be removed. Following the design from here on would therefore leave
`latest` on `0.1.0` for as long as the project is pre-1.0: a plain
`npm install` would keep delivering the first release, including defects fixed
since, while the maintained versions sat under a tag users must ask for.

## Decision

Pre-1.0 releases are published to `latest`. The workflows pass `--tag latest`
explicitly, so the choice is visible rather than a default.

Pre-1.0 status is communicated by the version number (`0.x`), the README's
"developer preview" banner, and the changelog, not by the dist-tag.

A pre-release of a version (for example `0.2.0-rc.1`) must be published with
`--tag next`, so it never becomes what a plain install delivers.

## Consequences

- `npm install @connduit/connduit` always delivers the newest release.
- The pack's statement about `next` no longer applies to ordinary releases;
  `DISTRIBUTION.md` and the design are amended to point here.
- The publish steps skip a version that is already on the registry, so a
  release that failed part-way can be re-run instead of needing a separate
  recovery workflow. The launcher recovery workflow remains for publishing
  from an older tag.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Move to `next` now | `latest` stays on `0.1.0` and plain installs get a stale, defective version |
| Publish to both tags | Two tags that always agree carry no information |
| Deprecate `0.1.0` and use `next` | A plain install then prints a deprecation and still installs `0.1.0` |
