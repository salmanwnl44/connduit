# ADR-0004: Adopt Rust 2024 edition, MSRV 1.85, and a stable toolchain

- **Status:** Accepted
- **Date:** 2026-11-26
- **Deciders:** Maintainer
- **Supersedes:** none
- **Superseded by:** none
- **Related:** `Cargo.toml`, `rust-toolchain.toml`, `docs/engineering/BOOTSTRAP_AUDIT.md`

## Context

The README describes Connduit as a Rust-powered API gateway, but the repository contained only Node.js scaffolding and no Rust manifest. The bootstrap needs a concrete language baseline so that contributors and CI build the same code with the same rules.

Constraints:

- The project is new; there is no legacy MSRV obligation.
- Edition 2024 requires Rust 1.85 or newer.
- The gateway is infrastructure: stability and reproducibility matter more than access to the newest language features.
- No runtime or HTTP dependencies have been selected; those require separate ADRs.
- The local environment had a broken `stable` toolchain, which had to be repaired before the gates could run.

## Decision

We will use:

- **Edition:** 2024.
- **MSRV:** 1.85, declared in `Cargo.toml` and checked in CI.
- **Toolchain:** the `stable` channel, pinned in `rust-toolchain.toml`, with `rustfmt` and `clippy` components.
- **Lints:** `unsafe_code = "forbid"`, `missing_docs = "warn"`, and `clippy::all = "warn"`; CI promotes warnings to errors with `-D warnings`.
- **Dependencies:** none at bootstrap. Every dependency requires its own ADR covering license, maintenance, MSRV, binary size, and security surface.
- **Lockfile:** `Cargo.lock` is committed for this binary; builds use `--locked`.
- **CI:** test on stable across Linux, Windows, and macOS; check the MSRV separately.

The exact stable version may be pinned once the dependency graph is non-trivial. Until then, the MSRV check and lockfile provide the reproducibility guarantee.

## Consequences

### Positive

- Modern language and tooling behavior without a nightly dependency.
- A clear MSRV gives contributors and dependency authors a concrete target.
- `unsafe_code = "forbid"` and `missing_docs` encode two important standards in the build.
- The stable channel receives security and tooling fixes without manual intervention.

### Negative

- Edition 2024 and MSRV 1.85 exclude older toolchains and some crates that require a lower MSRV.
- A moving `stable` channel can introduce new lints or behavior; CI may break on an upgrade.
- `missing_docs` will make undocumented public items build failures under `-D warnings`.

### Neutral

- The choice can be revisited by a superseding ADR if a required dependency demands a different MSRV.
- Nightly-only features are not allowed in the main build; any nightly tooling runs as a separate, non-blocking job.

## Alternatives considered

### Edition 2021

- Description: Use the previous edition for broader compatibility.
- Why rejected: There is no legacy code to support, and edition 2024 is the current baseline. Choosing 2021 would add migration work later for no present benefit.

### Nightly toolchain

- Description: Track nightly to use the newest features.
- Why rejected: Unstable features and compiler behavior are unacceptable for production infrastructure. The local environment already had a broken stable toolchain; adding nightly as a requirement would increase fragility.

### Pin an exact stable version immediately

- Description: Set `channel = "1.100.0"` instead of `stable`.
- Why rejected: Exact pinning is valuable once dependencies and build scripts are present. At bootstrap it adds maintenance overhead without a corresponding reproducibility gain, because the MSRV check and lockfile already constrain the build.

## Validation

- `cargo fmt --all -- --check` passes on stable.
- `cargo clippy --all-targets --all-features -- -D warnings` passes on stable.
- `cargo test --all-features --locked` passes on stable.
- `cargo check --all-targets --locked` passes on 1.85.
- `cargo doc --no-deps --document-private-items` passes with `-D warnings`.
- A future dependency that raises the MSRV requires a superseding ADR.

## References

- `Cargo.toml`
- `rust-toolchain.toml`
- `rustfmt.toml`, `clippy.toml`, `deny.toml`
- `.github/workflows/ci.yml`
- `docs/engineering/BOOTSTRAP_AUDIT.md`
