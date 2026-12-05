# v0.1.0 Distribution and Packaging

## Channels

1. GitHub release binaries: primary direct-install channel.
2. Container image: primary server-deployment channel.
3. npm: developer-convenience channel. Releases go to the `latest` dist-tag; only pre-releases of a version use `next` (ADR-0016).

## One implementation

Rust is the gateway engine. npm is a thin launcher, not a JavaScript reimplementation. The npm root package locates and launches an optional platform package binary.

Candidate platform package names from the design:

- `@connduit/linux-x64-gnu`
- `@connduit/linux-arm64-gnu`
- `@connduit/linux-x64-musl`
- `@connduit/darwin-arm64`

Names and install behavior must be proven by the packaging spike before publication.

## Launcher requirements

- Locate the platform binary.
- Support `CONNDUIT_BINARY` override.
- Spawn Rust binary with inherited standard streams.
- Forward SIGINT, SIGTERM, and SIGHUP.
- Return the binary exit code.
- Check binary/package version match.
- Print a clear unsupported-platform error.
- Work with `--ignore-scripts`; do not download binaries from `postinstall`.
- Document that Node remains resident while the Rust child runs and adds memory overhead.

## v0.1 Tier 1 platform matrix

| Target | v0.1.0 status |
|---|---|
| Linux x64 GNU | Tier 1 |
| Linux ARM64 GNU | Tier 1 |
| Linux x64 musl | Tier 1 |
| macOS ARM64 | Tier 1 |
| Windows | Not in v0.1.0 |
| macOS x64 | Not in v0.1.0 |

TLS crypto-provider selection and cross-compilation become a packaging gate when TLS enters scope. v0.1.0 is plaintext only, so it carries no TLS stack; see ADR-0007.

## Release safeguards

- Build and publish through CI.
- Use npm trusted publishing/provenance where supported.
- Enforce two-factor authentication.
- Publish root and platform packages in lockstep.
- Attach checksums and build provenance to GitHub releases.
- Treat published package versions as immutable.
- Include README, confirmed license, issue tracker, SECURITY.md, and package allowlist.
- Test clean installs on every supported target.
