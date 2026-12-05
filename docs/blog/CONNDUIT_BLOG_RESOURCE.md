# Connduit — blog source pack

**Purpose:** everything needed to write one or more posts about Connduit v0.1.0 without re-deriving facts.
**Status of the claims:** every number here was measured on `main` at the commit that shipped `v0.1.0` plus the follow-up work, not estimated.
**Audience:** technical readers — backend, platform, and infrastructure engineers; Rust developers; people who ship binaries.

---

## 1. The one-paragraph pitch

Connduit is a small, configurable HTTP reverse proxy written in Rust. It does one job — accept HTTP/1.1, pick an upstream from a TOML route table, forward the request with correct RFC 9110/9112 semantics, and stream the response back — and refuses to grow features it has not specified. Version 0.1.0 is deliberately narrow: no TLS, no authentication, no metrics exporter, no hot reload. What it does have is an unusually explicit engineering contract, a release pipeline that produces checksums, build provenance, and an SBOM for every artefact, and documentation that states what is *not* supported as plainly as what is.

**The angle that makes it interesting:** it is a case study in shipping a small piece of infrastructure *properly* — the hard part was never the proxy loop; it was the release, the supply chain, and refusing to fake completeness.

---

## 2. Fact sheet (copy-ready)

| Fact | Value |
|---|---|
| Release | `v0.1.0`, tagged 2026-12-02 on commit `9dc50b7` |
| Language / edition | Rust 2024, MSRV 1.85 |
| Source size | ~6,000 lines in `src/`, ~5,600 lines in `tests/` |
| Tests | 297 passing (`cargo test --all-features`) |
| Fuzz targets | 4 (`config`, `path`, `router`, `headers`), 36 seeded corpus inputs |
| CI | 13 job definitions, 15 check runs per pull request (matrices fan out) |
| ADRs | 12 (`0001`–`0008`, `0010`–`0013`; the numbering skips `0009`) |
| Release targets | 4: Linux x64 glibc, Linux ARM64 glibc, Linux x64 musl, macOS ARM64 |
| GitHub release | 4 archives + `SHA256SUMS` + CycloneDX SBOM, all attested |
| npm | 5 packages: `@connduit/connduit` + 4 platform packages, all `0.1.0` |
| crates.io | `connduit 0.1.0`, 110 files, 136 KiB compressed, docs.rs built |
| SBOM | CycloneDX 1.6 JSON, 131 components, ~167 KiB |
| Container | distroless, non-root, no shell |
| Config schema | `version = 2` (v0.0.1's `version = 1` is rejected with a migration pointer) |

**Numbers worth quoting in a post:** 297 tests, 15 checks, 4 targets, 3 channels, 1 tag.

---

## 3. What it is, and what it refuses to be

![Architecture of the request path](images/architecture.svg)

### The scope that shipped

- One public HTTP/1.1 listener.
- A separate, loopback-only admin listener with `/livez`, `/readyz`, `/stats`.
- TOML configuration validated at startup, with field-level diagnostics and line numbers.
- Path normalization exactly once: dot segments resolved, repeated slashes preserved, `%2F`, `%5C`, NUL, and invalid percent escapes refused with `400`.
- Exact and prefix routes; exact wins, otherwise the longest prefix at a segment boundary; optional `strip_prefix`.
- Per-route method allowlist with `405` and an `Allow` header.
- One origin-only `http://` upstream per route, streamed in both directions.
- Five independent deadlines: client headers, upstream connect, upstream TTFB, read idle, write idle.
- Global and per-upstream in-flight capacity, answered with `503` and `Retry-After`.
- Request-body cap enforced before forwarding and again mid-stream.
- Exactly one stale-connection retry, for requests without a body.
- Bounded counters and one structured JSON log event per request, correlated by `X-Request-Id`.
- Graceful shutdown on `Ctrl+C` and `SIGTERM` with a bounded drain.

### The scope that did not

TLS termination, upstream TLS, authentication, authorization, rate limiting, load balancing across targets, general retries, circuit breakers, upstream health checks, caching, request/response transformation, WebSockets, `CONNECT`, HTTP/2, HTTP/3, gRPC, hot reload, an admin write API, Prometheus/OTLP export, and any database.

**Blog point:** the interesting decision is not the list of features, it is that the list of *non*-features is written down, versioned, and enforced by review. A missing feature is a roadmap item; an undocumented one is a bug.

---

## 4. The request path

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant P as Public listener
    participant R as Router
    participant F as Forwarder
    participant U as Upstream

    C->>P: GET /api/users/42
    P->>P: framing checks, request ID
    P->>R: normalized path
    R->>R: exact match, else longest prefix
    R-->>P: route + method policy
    P->>F: filtered headers, permit
    F->>U: upstream request (Host rewritten)
    U-->>F: response headers
    F-->>C: streamed response + X-Request-Id
    P->>P: one JSON log event
```

Three details carry most of the correctness:

1. **Normalization happens once.** The path is resolved before routing and the same value is forwarded. Two normalizations is how path-confusion bugs get in.
2. **Exact beats prefix.** `/api/users` as an exact route wins over `/api` as a prefix, so a specific route cannot be shadowed by a broader one added later.
3. **Headers are rebuilt, not passed through.** Hop-by-hop headers are dropped, `Host` is rewritten unless `preserve_host = true`, and `X-Forwarded-*` is regenerated — client-supplied forwarding metadata is discarded unless the peer is a trusted proxy.

### The error taxonomy

| Status | Code | Meaning |
|---:|---|---|
| 400 | `bad_request` | request target was not origin-form |
| 404 | `route_not_found` | no route matches |
| 405 | `method_not_allowed` | path matched, method did not |
| 413 | `payload_too_large` | body exceeds the configured cap |
| 500 | `internal_error` | unexpected failure inside the gateway |
| 501 | `not_implemented` | protocol upgrade requested |
| 502 | `upstream_error` | upstream failed before sending headers |
| 503 | `capacity_exceeded` | at capacity; `Retry-After` says when |
| 504 | `upstream_timeout` | upstream missed the header deadline |

Bodies are `{"error":{"code":"…","message":"…"}}`. A malformed HTTP message rejected by the HTTP library before the gateway sees it is not guaranteed a JSON body — an honest limitation, stated rather than hidden.

---

## 5. Configuration as a contract

```toml
version = 2

[[listeners]]
name = "public"
address = "127.0.0.1:8080"
trusted_proxies = []

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "60s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "127.0.0.1:9901"
allow_remote = false
```

Diagnostics report every problem at once, with the field path and, when a key appears once, a line number:

```text
connduit: configuration is invalid in `connduit.toml`:
  version: unsupported version 3; expected 2 (line 1)
  listeners[0].address: invalid socket address "localhost"; expected host:port (line 5)
  routes[0].methods: invalid HTTP method "GE T" (line 22)
```

**Blog point:** "report every problem at once" is a small decision with a large operational payoff — a config typo does not become a ten-round-trip debugging session.

`connduit validate --config <path>` runs the same loader without binding a socket, which makes configuration testable in CI.

---

## 6. Security posture

| Control | Behaviour |
|---|---|
| Framing | duplicate `Host`, conflicting `Content-Length`, `Content-Length` + `Transfer-Encoding`, and obsolete line folding are rejected before the handler |
| Path | encoded separators, backslashes, NUL, and bad percent escapes refused |
| Headers | hop-by-hop and `Connection`-nominated headers dropped; `Host` rewritten; forwarding metadata regenerated |
| Admin surface | loopback by default; a non-loopback address requires `allow_remote = true`; no authentication exists, and that is stated |
| Bodies | capped before forwarding and mid-stream |
| Logs | structured, bounded cardinality, request-correlated; no secrets |
| Supply chain | `cargo deny` + `cargo audit` on every PR; SBOM and build provenance on every release |

**Blog point:** the admin listener has no authentication. That is not an oversight to apologise for — it is a loopback-only design with an explicit escape hatch that documents its own risk. Saying that out loud is better than pretending a home-grown auth layer is safe.

---

## 7. Observability without an exporter

- `GET /livez` — the process is alive.
- `GET /readyz` — the process is accepting work; flips to not-ready *before* the drain starts, so a load balancer stops sending traffic before connections close.
- `GET /stats` — bounded counters: requests, outcomes, retries, capacity refusals, log drops.
- One JSON log line per request with a request ID that is also returned as `X-Request-Id`.

There is no Prometheus endpoint. ADR-0007 records that decision: counters only, exporter deferred. A metrics endpoint has its own exposure and cardinality rules, and shipping a half-considered one is worse than shipping none.

---

## 8. How the engineering is enforced

Connduit is built under `AGENTS.md`, a binding contract that applies to humans and AI agents alike. The parts that matter to a reader:

| Rule | Effect |
|---|---|
| Read before writing; cite the files relied on | no changes from vibes |
| One issue → one PR, `Closes #N` | traceability |
| Test behaviour changes first | failing test before fix |
| Never weaken a test to get green | the suite cannot rot into decoration |
| Run the gates yourself and report exact commands | no fabricated evidence |
| No dependency without an ADR | 12 ADRs, each with alternatives |
| Determinism is mandatory; a flaky test is a defect | one flake was root-caused and fixed, not re-run |
| Change budget per PR | small, reviewable diffs |

### The test pyramid that actually exists

| Layer | What it covers |
|---|---|
| Unit | normalization tables, route selection, header classification, error mapping |
| Integration | real TCP against a local upstream — never the public internet |
| Property | config documents, path matching, route precedence, and the header filters |
| Fuzz | request lines, headers, paths, routes, config |
| Container smoke | image runs as non-root with no shell, starts, serves `/readyz`, drains |

Property tests are gated behind a `property` feature so a default `cargo test` stays fast; CI runs `--all-features`.

---

## 9. The release pipeline, in detail

![Release pipeline](images/release-pipeline.svg)

### Trigger and verification

Pushing a tag matching `v*` starts the workflow. The first job refuses to build unless the tag equals the version in `Cargo.toml` **and** in all five npm manifests. A tag that says one thing while the code says another is the most common release mistake, and it costs one job to prevent.

### The build matrix

| Runner | Target | Why |
|---|---|---|
| `ubuntu-latest` | `x86_64-unknown-linux-gnu` | the common server case |
| `ubuntu-latest` | `aarch64-unknown-linux-gnu` | ARM servers, with a cross linker |
| `ubuntu-latest` | `x86_64-unknown-linux-musl` | Alpine and scratch images |
| `macos-latest` | `aarch64-apple-darwin` | Apple Silicon laptops |

Windows builds and tests on every pull request but publishes nothing (ADR-0006): it is a portability signal, not a support promise. Shipping an artefact labelled "unsupported" is still read as support by everyone who downloads it.

### Publishing

```mermaid
flowchart LR
    T[push tag v*] --> V[verify<br/>tag == Cargo.toml == npm]
    V --> B1[build linux x64 gnu]
    V --> B2[build linux arm64 gnu]
    V --> B3[build linux x64 musl]
    V --> B4[build macos arm64]
    B1 & B2 & B3 & B4 --> P[publish]
    P --> S[SHA256SUMS]
    P --> SB[CycloneDX SBOM]
    P --> A[attestation]
    P --> G[GitHub Release]
    B1 & B2 & B3 & B4 --> C[crates.io]
    B1 & B2 & B3 & B4 --> N[npm]
```

1. **Archives** — `connduit-<tag>-<target>.tar.gz`.
2. **`SHA256SUMS`** — covers the archives *and* the SBOM.
3. **SBOM** — CycloneDX 1.6 JSON generated from `Cargo.lock` with `cargo cyclonedx`, `--target all`, pinned by `SOURCE_DATE_EPOCH` so an unchanged commit yields an unchanged document (ADR-0013).
4. **Provenance** — `actions/attest-build-provenance` signs every archive, the SBOM, and the checksum file, binding them to the workflow, the commit, and the repository.
5. **crates.io** — the source crate; the job skips a version that already exists, so re-running a release is safe.
6. **npm** — four platform packages first, then the launcher, because the launcher declares them as optional dependencies.

### Verification a user can run

```bash
sha256sum -c SHA256SUMS --ignore-missing

gh attestation verify connduit-v0.1.0-x86_64-unknown-linux-gnu.tar.gz \
  --repo salmanwnl44/connduit

cargo search connduit --limit 1
npm view @connduit/connduit version
```

### Recovery paths

Two `workflow_dispatch` workflows exist because a release is a sequence of independent publishes, not an atomic transaction:

- **Publish npm launcher** — publishes one already-tagged launcher without rebuilding.
- **Publish to crates.io** — publishes one already-tagged crate; skips if the version is live.

**Blog point:** recovery workflows are the difference between "re-run the whole release" and "finish the one step that failed". They exist because the first release *did* fail in the middle.

---

## 10. Six things that went wrong, and what they teach

This is the most quotable section. Each is real, each was fixed in the repository, and each is documented so it cannot recur silently.

### 1. `npm publish npm/connduit` cloned a GitHub repository

npm parses a bare `owner/name` argument as the GitHub shorthand `github:owner/name`. The launcher step therefore ran `git ls-remote ssh://git@github.com/npm/connduit.git` and failed with `Permission denied (publickey)`.

**Fix:** `npm publish ./npm/connduit`. One `./`.
**Lesson:** CLI argument grammars are ambiguous; a leading `./` is not cosmetic.

### 2. The registry refused the unscoped `connduit` name

`403 Forbidden` on `PUT /connduit`, while the `@connduit/*` platform packages published fine. `conduit` already exists on npm, and `connduit` is one character away — the name is blocked by typosquat protection, not by ownership.

**Fix:** the launcher is `@connduit/connduit`; the installed command is still `connduit`.
**Lesson:** a scope is not a cosmetic choice; it is the difference between publishable and not.

### 3. A tag cannot be patched

The first crates.io attempt failed with `package.publish must be set to true or a non-empty list`. The workflow checked out `refs/tags/v0.1.0`, and that tag predated the crates.io metadata. Tags are immutable.

**Fix:** publish from `main` when only metadata differs, and record the rule in `RELEASING.md`.
**Lesson:** a tag is a snapshot of the manifest too.

### 4. A dependency was yanked mid-flight

A pull request passed all checks, then failed hours later on an unchanged commit:

```
error[yanked]: detected yanked crate (try `cargo update -p pin-project-lite`)
```

crates.io yanked `pin-project-lite` 0.2.15–0.2.18; the lockfile pinned 0.2.18.

**Fix:** `cargo update -p pin-project-lite` → 0.2.19.
**Lesson:** supply-chain checks are time-dependent, not commit-dependent. "It passed yesterday" is not evidence.

### 5. crates.io requires a verified email

The upload reached the registry and was rejected:

```
status 400: A verified email address is required to publish crates to crates.io
```

**Lesson:** account prerequisites surface only at the first publish; check them before release day.

### 6. GitHub Actions went down for two hours

No workflow runs were created for a new pull request. The API was up; Actions was not. Branch protection correctly refused to merge without checks. After recovery, GitHub did not replay the missed events — a close/reopen was needed to re-fire them.

**Lesson:** a merge gate that cannot be satisfied is still working correctly. Bypassing it would have been indistinguishable from "merge without CI because CI is inconvenient".

---

## 11. Operational notes worth quoting

- **Drain order:** readiness flips first, then acceptance stops, then in-flight requests get a bounded window. A load balancer therefore stops routing before connections close.
- **Capacity:** two limits — global `max_connections` and `max_in_flight` — with per-upstream in-flight as well. Refusals are `503` with `Retry-After`, not queueing forever.
- **Body cap:** enforced before forwarding *and* during streaming, so a client cannot declare a small `Content-Length` and stream past the limit.
- **One retry:** a bodyless request that hits a stale pooled connection is retried once; nothing else is retried, and the retry is counted.
- **No hot reload:** the process reads exactly the file passed to `--config`. Restart or nothing — stated plainly instead of half-implemented.

---

## 12. Platform support, stated honestly

| Platform | Binary | npm package | Notes |
|---|---|---|---|
| Linux x64 (glibc) | yes | `@connduit/linux-x64-gnu` | |
| Linux ARM64 (glibc) | yes | `@connduit/linux-arm64-gnu` | |
| Linux x64 (musl) | yes | `@connduit/linux-x64-musl` | Alpine, scratch |
| macOS ARM64 | yes | `@connduit/darwin-arm64` | not notarised |
| Windows x64 | no | — | builds in CI, not a release target |
| macOS x64 | no | — | Tier 1 is Apple Silicon |

The npm launcher refuses rather than guesses:

```text
connduit: no binary for win32-x64. Supported: linux-x64, linux-x64-musl,
linux-arm64, darwin-arm64. Set CONNDUIT_BINARY to use a local build.
```

`CONNDUIT_BINARY` is the escape hatch for local builds and unsupported hosts.

---

## 13. Suggested post structures

**Post A — "Shipping a reverse proxy nobody needed, properly" (2,000 words)**
Hook: the release was the hard part. Structure: the narrow scope → the contract that enforced it → six release failures → what the artefacts prove. Use sections 3, 8, 9, 10.

**Post B — "The six ways my release pipeline broke" (1,200 words)**
Pure incident post. Section 10, one heading per failure, each with the error text, the fix, and the lesson. Highest shareability.

**Post C — "Refusing features as an engineering practice" (1,500 words)**
Argument post: non-features are part of the specification. Use section 3, ADR-0007 (counters only), ADR-0006 (Windows), and the "Not in this version" list.

**Post D — "What an SBOM actually buys you" (900 words)**
Section 9 plus ADR-0013: why CycloneDX, why `cargo cyclonedx` over `syft`, and what the document does *not* answer.

### Hooks that work

- "The proxy loop took a weekend. The release took three weeks."
- "My first release failed because npm thought I wanted to clone a repository."
- "A commit that passed every check failed four hours later, unchanged."
- "The most useful file in the repository is the list of things it refuses to do."

### Things to show, not tell

- The `403` and `400` error strings — real output beats paraphrase.
- `gh attestation verify` exiting 0.
- The config diagnostics block with three errors at once.
- `curl :9901/readyz` flipping to not-ready during drain.

---

## 14. Links

| What | Where |
|---|---|
| Repository | <https://github.com/salmanwnl44/connduit> |
| Release | <https://github.com/salmanwnl44/connduit/releases/tag/v0.1.0> |
| crates.io | <https://crates.io/crates/connduit> |
| API docs | <https://docs.rs/connduit> |
| npm launcher | <https://www.npmjs.com/package/@connduit/connduit> |
| Design (normative) | [`DESIGN.md`](../../DESIGN.md) |
| Support matrix | [`docs/operations/SUPPORT_MATRIX.md`](../operations/SUPPORT_MATRIX.md) |
| Release procedure | [`docs/operations/RELEASING.md`](../operations/RELEASING.md) |
| Architecture decisions | [`docs/architecture/adr/`](../architecture/adr/README.md) |
| Engineering contract | [`AGENTS.md`](../../AGENTS.md) |

---

## 15. Glossary for a general audience

| Term | Plain meaning |
|---|---|
| Reverse proxy | a server that accepts requests and forwards them to another server, then returns the answer |
| Hop-by-hop header | a header that applies to one connection only and must not be forwarded |
| Build provenance | a signed statement that a specific file was built by a specific workflow from a specific commit |
| SBOM | a list of the components inside an artefact, with versions and licences |
| Attestation | the signed record; `gh attestation verify` checks it |
| MSRV | minimum supported Rust version, here 1.85 |
| Property test | generates many inputs and asserts an invariant, rather than checking one example |
| Fuzzing | feeds semi-random input looking for a crash |

---

## 16. Accuracy notes for the writer

- Say **"v0.1.0"** for the release, **"0.1.0"** for registry versions.
- The npm launcher is `@connduit/connduit`; the **command** is `connduit`. Do not conflate them.
- Windows is **not** a release target; CI still builds it. Do not write "Windows support".
- There is **no** Prometheus endpoint, **no** TLS, **no** authentication. If a post implies otherwise, it is wrong.
- The crate is published on crates.io; `cargo install connduit` compiles from source.
- SBOM counts are for `--target all`; dev-dependencies are excluded by design.
- Release artefacts are attested; "signed" is acceptable shorthand but "attested with build provenance" is precise.
