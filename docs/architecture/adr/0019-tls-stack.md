# ADR-0019: rustls with the aws-lc-rs provider is the TLS stack

**Status:** accepted
**Date:** 2026-12-06
**Issue:** #250 (v0.2.0 M00-03)
**Evidence:** spike S8, `tests/spike_s8_tls.rs`

## Context

v0.2.0 terminates TLS on the listener and originates it towards upstreams
(`versions/connduit-v0.2.0-engineering-pack/TLS.md`). That needs a TLS library
on both sides, and `AGENTS.md` section 9 requires the choice to be argued
before the dependency lands.

Constraints:

- five Tier 1 targets, including Windows x64, two cross-compiled Linux targets,
  and a distroless container;
- `unsafe_code = "forbid"` in this crate;
- MSRV 1.85;
- the HTTP client, `reqwest`, must use the same stack: two TLS libraries in one
  binary are two audit surfaces.

## Decision

1. **Library:** `rustls` 0.23, through `tokio-rustls` 0.26 on the listener and
   through `reqwest`'s rustls backend towards upstreams.
2. **Crypto provider:** `aws-lc-rs`, which is rustls's own default.
3. **Trust roots:** the operating system's store, read with
   `rustls-native-certs`. An operator's private CA works the way it does for
   every other program on the host.
4. **No process-wide TLS state.** `src/tls.rs` builds each configuration with
   the provider named explicitly, and the HTTP client is handed a complete
   configuration (`use_preconfigured_tls`). Nothing calls `install_default`.
5. **One module owns the library.** In `src/`, only `tls.rs` imports `rustls`.

### Why aws-lc-rs and not ring

The spike started with `ring`, because it needs no C toolchain. It compiled and
passed, but `rustls` 0.23.48 marks `ring::default_provider` **deprecated** ("no
support for post-quantum algorithms"), and clippy rejects the call under
`-D warnings`. Building a new feature on a provider its library is steering
away from would have meant a lint exception on day one and a migration later.

`aws-lc-rs` was then built on Windows x64 with neither CMake nor NASM
installed: it compiled, using its prebuilt assembly. The Tier 1 build jobs on
the pull request that adds this ADR prove the other four targets and the MSRV.

## Answers to `AGENTS.md` section 9

| Question | Answer |
|---|---|
| What does it solve that `std` cannot? | TLS. `std` has none. |
| Alternatives, including writing it ourselves | See below. Writing TLS is not an option. |
| Maintained? Release cadence? | `rustls` and `aws-lc-rs` release frequently and are widely deployed; `aws-lc-rs` is maintained by AWS, `rustls` by its own project with ISRG funding. |
| Licence | `rustls`, `tokio-rustls`, `rustls-native-certs`: Apache-2.0 OR ISC OR MIT. `aws-lc-rs` and `aws-lc-sys`: ISC AND (Apache-2.0 OR ISC), with OpenSSL-licensed files in `aws-lc-sys`. `cargo deny check licenses` passes against the existing allowlist. |
| Transitive dependencies | The non-dev dependency set grows from 148 to 165 crates. |
| MSRV or `unsafe` | No MSRV change: every crate supports 1.85. This crate still forbids `unsafe`; the cryptography is C and assembly inside `aws-lc-sys`, which is the point of using a vetted implementation. |
| Failure and security surface | A C library is linked in. Its build needs a C compiler on every build host, which every Tier 1 runner and the container builder already have. Vulnerabilities arrive through RustSec and are caught by `cargo audit` and `cargo deny`. |

Binary size on Windows x64, release profile: 4.42 MiB before, 5.43 MiB after
(about 1 MiB), measured before any listener code uses it.

## Consequences

- **A default `reqwest` client panics** in a build with the no-provider
  feature, because it looks for a process-wide provider. Production code never
  builds one. Tests did, so every test client now comes from
  `forwarding::build_client()`, which is also what they should have been
  exercising.
- `build_client` returns `ClientError`, not `reqwest::Error`, because preparing
  TLS can fail separately. `StartupError::Client` carries it. This is a public
  API change, noted in the changelog.
- The operating system's roots are loaded once per process, at the first
  client build. A host with an empty or unreadable store still starts; an
  `https` upstream then fails verification at connect time.
- Upgrading `rustls` is a security-relevant change and gets a line-by-line
  review of `src/tls.rs`.

## A scoped advisory exception

Test certificates are generated at test time with `rcgen`, a dev-dependency, so
that no key is ever committed. `rcgen` depends on `time`, and
`time` 0.3.45 has RUSTSEC-2026-0009 (stack exhaustion when parsing certain
input). The fixed `time` requires Rust 1.88, above this project's MSRV.

The advisory is ignored in `deny.toml` and `.cargo/audit.toml` on these terms:

- `time` is reachable only through a dev-dependency; `cargo tree -e normal`
  does not contain it, so it is not in the shipped binary;
- the tests feed it only certificates they generated themselves;
- the exception is removed when the MSRV reaches 1.88 or `rcgen` drops the
  dependency, whichever comes first.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| `rustls` with `ring` | Deprecated by rustls itself in the version in use |
| `native-tls` (SChannel, Secure Transport, OpenSSL) | Three different TLS implementations with three behaviours; OpenSSL at build or run time on Linux and in the container |
| `openssl` crate | A system or vendored OpenSSL on every target, including the cross builds and musl |
| Bundled Mozilla roots (`webpki-roots`) | Ignores the operator's trust store and private CAs, and freezes the root set at build time |
| `reqwest` with its own roots and provider | Leaves the provider implicit and process-wide, and cannot add a per-upstream CA cleanly |
