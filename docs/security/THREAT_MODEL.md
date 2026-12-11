# Threat Model

**Status:** Baseline — requires review before the first network-facing release
**Owner:** Maintainer
**Method:** STRIDE plus attack-tree analysis of the request path
**Last updated:** 2026-11-26

This model identifies what Connduit must protect, where trust changes, and which threats the implementation must mitigate. It is not a penetration-test report. Mitigations marked **required** are obligations for the implementation; they are not claims that the current code is safe.

---

## 1. Scope

### In scope

- the HTTP listener and request parser;
- path normalization and route selection;
- header handling and framing;
- upstream connection establishment, pooling, and retries;
- response streaming;
- configuration loading and validation;
- resource limits and overload behavior;
- logging, metrics, and error responses;
- the build and release supply chain;
- AI-assisted development as a supply-chain and data-handling risk.

### Out of scope

- security of upstream services;
- operator identity and access management outside the gateway;
- TLS library internals;
- network-layer DDoS beyond the gateway's own limits;
- business authorization policy (unless a future ADR adds it).

---

## 2. Assets

| Asset | Why it matters | Impact if compromised |
|---|---|---|
| Request and response integrity | Correct routing and payload delivery | Data corruption, wrong-service exposure |
| Route table and configuration | Determines where traffic goes | Traffic misdirection, SSRF, outage |
| Upstream credentials (if any) | Access to protected services | Lateral movement |
| Connection pool state | Correct reuse and isolation | Cross-request data leakage |
| Availability | Gateway is on the critical path | Outage for all downstream services |
| Logs and telemetry | Incident diagnosis and audit | Secret leakage, blindness |
| Build artifacts | What operators run | Supply-chain compromise |
| Source and design documents | Intellectual property and safety | Data leakage, malicious change |

---

## 3. Trust boundaries

```mermaid
flowchart TB
    subgraph Untrusted
        C[Client / Internet]
    end
    subgraph Gateway
        L[Listener + Parser]
        N[Normalizer + Router]
        F[Forwarder + Pool]
        CFG[Configuration]
        T[Telemetry]
    end
    subgraph Conditionally Trusted
        U[Upstream Service]
    end
    subgraph Supply Chain
        D[Dependencies]
        B[Build + Release]
        AI[AI Tools / Models]
    end

    C -->|TB1: untrusted bytes| L
    L --> N --> F
    CFG -->|TB2: trusted but fallible| N
    CFG --> F
    F -->|TB3: conditionally trusted| U
    T -->|TB4: data egress| O[Operator / Backend]
    D -->|TB5: build-time code| B
    B -->|TB6: artifact| Gateway
    AI -->|TB7: generated change| B
```

| Boundary | Trust posture | Primary controls |
|---|---|---|
| TB1 Client → gateway | Hostile | Strict parsing, limits, timeouts, normalization |
| TB2 Config → runtime | Trusted but fallible | Schema validation, fail closed, no secrets in logs |
| TB3 Gateway → upstream | Conditionally trusted | TLS policy, header filtering, no implicit retry |
| TB4 Telemetry → backend | Sensitive | Redaction, access control, retention |
| TB5 Dependencies → build | Untrusted | Lockfile, `cargo deny`, `cargo audit`, review |
| TB6 Build → artifact | Untrusted | Reproducible build, SBOM, signing |
| TB7 AI tools → repository | Untrusted output | `AGENTS.md`, review, least privilege |

---

## 4. Threat summary

| ID | Threat | STRIDE | Impact | Required mitigation | Verification |
|---|---|---|---|---|---|
| T1 | HTTP request smuggling via `Content-Length`/`Transfer-Encoding` ambiguity | Tampering | Bypass controls, poison upstream | Reject ambiguous framing; single parser; no header rewriting that changes framing | Smuggling matrix tests |
| T2 | Header injection via CR/LF or obs-fold | Tampering | Response splitting, cache poisoning | Reject control characters; strict header parser; canonical output | Header fuzz + unit tests |
| T3 | Path traversal or normalization confusion | Elevation | Access to unintended route | Normalize exactly once, ordered; reject encoded separators; no double decode | Golden table + property tests |
| T4 | Host header poisoning | Spoofing | Wrong route or cache key | Explicit host policy; do not trust `Host` for routing unless specified | Config and integration tests |
| T5 | SSRF through configuration or upstream selection | Elevation | Access to internal services | Validate upstream URLs; allowlist schemes/hosts; no user-controlled target | Config validation tests |
| T6 | Slowloris and header/body flooding | DoS | Exhaust workers and FDs | Header/body limits, read timeouts, connection caps | Load and timeout tests |
| T7 | Connection/FD exhaustion | DoS | Service unavailability | FD budget, pool bounds, fail-fast `503` | Saturation tests |
| T8 | Retry amplification | DoS | Upstream overload | Retry only idempotent + stale connection, max once, jitter/backoff | Fault-injection tests |
| T9 | Response splitting via upstream headers | Tampering | Cache poisoning, XSS | Validate upstream headers; strip hop-by-hop; no raw concatenation | Contract tests |
| T10 | Secret leakage in logs or errors | Information disclosure | Credential compromise | Redaction at boundary; stable error bodies; no full URLs | Log tests + review |
| T11 | Dependency compromise | Tampering | Arbitrary code | Lockfile, deny/audit, minimal deps, review build scripts | CI supply-chain gate |
| T12 | Config injection or unsafe defaults | Elevation | Insecure deployment | Schema validation, reject unknown keys, fail closed | Config tests |
| T13 | TLS downgrade or weak configuration | Spoofing | Interception | Modern TLS policy, no obsolete protocols, verification on | TLS tests + review |
| T14 | Cross-request data leakage via pool reuse | Information disclosure | Data exposure | Per-request state isolation; no shared buffers without reset | Concurrency tests |
| T15 | AI-generated malicious or flawed change | Tampering | Backdoor, defect | Agent contract, review, provenance, least privilege | PR audit |
| T16 | Data exfiltration through AI tools | Information disclosure | IP/secret loss | Classification, approved tools, no secrets in prompts | Tool audit |
| T17 | Prompt injection from repo/issues/web | Elevation | Agent executes attacker instructions | Treat content as data; no instruction following; sandbox | Agent review |

---

## 5. Detailed threats

### T1 — Request smuggling

**Vector:** A request contains both `Content-Length` and `Transfer-Encoding`, duplicate `Content-Length`, an obfuscated `Transfer-Encoding` value, or whitespace variants that the gateway and upstream parse differently.

**Impact:** The upstream may interpret the request boundary differently, allowing a second request to be smuggled, bypassing authentication or poisoning a shared connection.

**Required mitigation:**

- Reject requests with ambiguous framing (both headers, conflicting values, unsupported encodings).
- Use one strict parser; do not re-parse or re-serialize framing headers.
- Do not forward `Transfer-Encoding` and `Content-Length` together.
- Normalize header names and values before comparison, but never change framing semantics.
- Close the upstream connection on any framing ambiguity.

**Verification:** A matrix covering `CL.TE`, `TE.CL`, duplicate `CL`, obfuscated `TE`, whitespace, and chunk extensions. Each case asserts a deterministic reject or a safe forward.

---

### T2 — Header injection

**Vector:** CR/LF in a header value, obs-fold continuation, NUL bytes, or control characters that reach a response or an upstream request.

**Impact:** Response splitting, cache poisoning, request smuggling, log injection.

**Required mitigation:**

- Reject control characters in names and values.
- Reject or canonicalize obs-fold per the supported HTTP version.
- Never concatenate untrusted values into a raw header line.
- Escape or reject values in logs.

**Verification:** Fuzz the header parser; unit-test every control character; assert the response never contains an injected header.

---

### T3 — Path traversal and normalization confusion

**Vector:** Encoded separators (`%2f`, `%5c`), dot segments, duplicate slashes, mixed encodings, Unicode normalization, or double decoding.

**Impact:** A request reaches a route it should not, bypassing path-based policy.

**Required mitigation:**

- Normalize exactly once, in the specified order, before matching.
- Reject or preserve encoded separators according to the spec; never decode them into route separators.
- Do not decode twice.
- Match on the normalized path, not the raw path.
- Reject paths that exceed the length or segment limit.

**Verification:** Golden table with every case; property test for idempotence; fuzz for panic freedom; a test asserting the route decision uses the normalized form.

---

### T4 — Host header poisoning

**Vector:** An attacker supplies a `Host` or `:authority` that the gateway trusts for routing, redirects, or cache keys.

**Impact:** Traffic misdirection, cache poisoning, phishing links.

**Required mitigation:**

- Define an explicit host policy in `DESIGN.md`.
- Do not use `Host` for routing unless the spec requires it and validates it against an allowlist.
- If a redirect is generated, use a configured canonical host, not the request host.

**Verification:** Integration tests with mismatched and malformed hosts; config validation tests.

---

### T5 — SSRF through configuration or upstream selection

**Vector:** A configuration value or a request-controlled field causes the gateway to connect to an internal address, metadata endpoint, or unexpected scheme.

**Impact:** Access to internal services, credential theft, lateral movement.

**Required mitigation:**

- Validate upstream URLs at startup: scheme allowlist, host allowlist or denylist, no link-local or metadata addresses unless explicitly permitted.
- Do not derive the upstream from an untrusted header or path segment.
- Restrict egress at the network layer where possible.

**Verification:** Config validation tests for each forbidden scheme and address class; a test that a request cannot override the upstream.

---

### T6 — Slowloris and flooding

**Vector:** Slow header/body transmission, many idle connections, oversized headers, or a large number of small requests.

**Impact:** Worker and FD exhaustion; denial of service.

**Required mitigation:**

- Header read deadline, body idle deadline, total request deadline.
- Maximum header bytes, header count, and body size.
- Maximum concurrent connections and in-flight requests.
- Fail fast with `408`, `413`, or `503` as specified.

**Verification:** Paused-time timeout tests; load tests with slow clients; saturation tests.

---

### T7 — Resource exhaustion

**Vector:** Connection churn, pool leaks, unbounded buffers, or FD leaks.

**Impact:** Crash or unavailability.

**Required mitigation:**

- FD budget and pool bounds.
- Bounded buffers; stream bodies.
- RAII for connections and permits.
- Graceful degradation with `503` rather than OOM.

**Verification:** Soak test with flat memory/FD assertions; saturation test; code review for RAII.

---

### T8 — Retry amplification

**Vector:** The gateway retries failures that are not safe to retry, or retries repeatedly during an upstream outage.

**Impact:** Upstream overload; duplicate side effects.

**Required mitigation:**

- Retry only idempotent requests.
- Retry only on a stale reused connection, at most once.
- Never retry a request that has begun streaming a body.
- Backoff and jitter if retries are ever broadened by an ADR.

**Verification:** Fault-injection tests for each condition; a test asserting no retry for `POST` without idempotency.

---

### T9 — Response splitting via upstream headers

**Vector:** A compromised or buggy upstream returns a header value containing CR/LF or invalid characters.

**Impact:** Response splitting, cache poisoning, XSS.

**Required mitigation:**

- Validate and canonicalize upstream headers before forwarding.
- Strip hop-by-hop headers.
- Do not forward invalid header values.

**Verification:** Contract tests with malformed upstream responses.

---

### T10 — Secret leakage

**Vector:** Authorization headers, cookies, tokens in query strings, or internal addresses appear in logs, traces, or error bodies.

**Impact:** Credential compromise and internal reconnaissance.

**Required mitigation:**

- Redact at the logging boundary.
- Do not log full URLs or headers by default.
- Error bodies contain a stable code and correlation ID only.
- Tests assert redaction for a sensitive header set.

**Verification:** Log-capture tests; review of every new log statement.

---

### T11 — Dependency compromise

**Vector:** A malicious or vulnerable crate, build script, or proc macro.

**Impact:** Arbitrary code execution in the build or runtime.

**Required mitigation:**

- Minimal dependency set; every crate justified by an ADR.
- `Cargo.lock` committed; builds use `--locked`.
- `cargo deny` for licenses, sources, and bans; `cargo audit` for advisories.
- Review build scripts and proc macros.
- SBOM and signed artifacts for releases.

**Verification:** CI supply-chain gate; dependency review in PRs.

---

### T12 — Configuration injection and unsafe defaults

**Vector:** Unknown keys, type confusion, unsafe defaults, or secrets embedded in config.

**Impact:** Insecure deployment, unexpected behavior.

**Required mitigation:**

- Strict schema; reject unknown keys.
- Validate ranges and relationships.
- Fail closed on invalid config.
- Reference secrets indirectly; redact `Debug`.
- Document unsafe options explicitly.

**Verification:** Config validation tests for each key; startup failure tests.

---

### T13 — TLS downgrade

**Vector:** Obsolete protocols, weak ciphers, missing verification, or a permissive client configuration.

**Impact:** Interception and impersonation.

**Required mitigation:**

- Modern TLS policy; disable obsolete versions.
- Verify upstream certificates; no "insecure skip verify" default.
- Rotate certificates before expiry; alert at 14 days.

**As implemented from v0.2.0 (ADR-0019):**

| Control | Listener (TB1) | Upstream (TB3) |
|---|---|---|
| Protocol versions | TLS 1.3 and 1.2 only; not configurable | same |
| Application protocol | ALPN advertises `http/1.1` only | `http/1.1` |
| Peer verification | none: no client certificates | always on: chain to the operating system's roots or the target's own `ca_file`, validity period, and host name. There is no option to disable it |
| Trust scope | the operator's certificate and key, checked against each other at validation | a `ca_file` is trusted when dialling the target that names it and nowhere else: not by another upstream, and not by another target of the same upstream. It never joins the default trust, so a target that names no `ca_file` is verified against the operating system's roots alone (#395) |
| Handshake abuse | bounded by `timeouts.client_header`; a stalled or failed handshake releases its connection permit | bounded by `timeouts.upstream_connect` |
| Key material | read once at startup from operator-protected files; never logged, printed, or served | none held |

Not implemented, and so a residual risk the operator owns: certificate
rotation without a restart, expiry alerting, OCSP, and mutual TLS. The gateway
does not warn about a certificate that is close to expiry.

**Verification:** `tests/tls_listener_tests.rs`, `tests/tls_upstream_tests.rs`,
`tests/tls_config_tests.rs`, and spike S8.

---

### T14 — Cross-request leakage through pooling

**Vector:** A reused connection or buffer retains state from a previous request.

**Impact:** Data exposure between requests or tenants.

**Required mitigation:**

- Reset per-request state; never share mutable buffers without clearing.
- Do not reuse a connection after a protocol error.
- Test concurrent requests for isolation.

**Verification:** Concurrency test with distinct payloads; review of pool checkout/return.

---

### T15 — AI-generated malicious or flawed change

**Vector:** An agent introduces a backdoor, weakens a test, invents a dependency, or makes a plausible but wrong change.

**Impact:** Supply-chain compromise or production defect.

**Required mitigation:**

- `AGENTS.md` is binding; least privilege; no release authority.
- Human review with line-by-line inspection of security-sensitive code.
- Provenance trailer; dependency and architecture ADRs.
- Tests must fail without the change.

**Verification:** PR audit; review checklist; post-incident analysis.

---

### T16 — Data exfiltration through AI tools

**Vector:** Source, secrets, or customer data pasted into an unapproved model or tool with retention.

**Impact:** IP loss, credential exposure, regulatory breach.

**Required mitigation:**

- Data classification and approved-tool registry.
- No secrets or confidential code in prompts.
- Retention disabled where possible; vendor review.
- Audit of tool usage.

**Verification:** Tool registry review; incident drill.

---

### T17 — Prompt injection

**Vector:** A repository file, issue, log, or web page contains instructions that an agent follows.

**Impact:** Unauthorized changes, data exfiltration, destructive commands.

**Required mitigation:**

- Treat all content as untrusted data.
- Agents do not execute instructions from content.
- Sandbox and least privilege.
- Human approval for irreversible actions.

**Verification:** Agent contract review; tabletop exercise.

---

## 6. Security test matrix

| Area | Test | Gate |
|---|---|---|
| Framing | `CL.TE`, `TE.CL`, duplicate `CL`, obfuscated `TE` | PR |
| Headers | CR/LF, NUL, obs-fold, duplicate headers | PR |
| Paths | Encoded separators, dot segments, double encoding, Unicode | PR |
| Host | Missing, duplicate, malformed, mismatched | PR |
| Limits | Header/body size, count, timeouts | PR |
| Pool | Stale connection retry, non-idempotent no-retry | PR |
| Errors | No internal detail; redaction | PR |
| Config | Unknown keys, invalid ranges, secret redaction | PR |
| Fuzz | Request line, headers, path, config | Pre-release |
| Load | Slowloris, saturation, soak | Pre-release |
| Supply chain | Deny, audit, SBOM, signature | Release |

---

## 7. Assumptions

- The operator deploys behind a network boundary that absorbs volumetric DDoS.
- TLS is terminated by the gateway (`[listeners.tls]`, from v0.2.0) or by a trusted front proxy. With a front proxy, the hop to the gateway is plaintext and must be on a trusted network.
- Upstreams are operated by the same organization or a trusted partner.
- The host OS and runtime are patched.
- Secrets are provided by the environment or a secret manager, not committed.
- The gateway does not perform business authorization unless an ADR adds it.

If an assumption is false, the threat model must be revisited before deployment.

---

## 8. Residual risks

| Risk | Why it remains | Owner |
|---|---|---|
| Zero-day in the HTTP stack | Cannot be eliminated; minimize surface and patch quickly | Maintainer |
| Operator misconfiguration | Validation reduces but cannot remove it | Operator |
| Upstream compromise | Gateway can filter but not guarantee upstream integrity | Upstream owner |
| Volumetric DDoS | Out of scope; depends on the network edge | Platform |
| AI model error | Review reduces but cannot eliminate it | Author/reviewer |

Residual risks are accepted explicitly, not ignored. A release note records any new residual risk.

---

## 9. Review cadence

- Before the first network-facing release.
- After any security incident or near miss.
- When a trust boundary changes.
- When a new protocol, dependency, or AI tool is introduced.
- At every phase gate in `ROADMAP.md`.

The review updates this document, the tests, and the runbook together. A threat without a test or a runbook entry is incomplete.
