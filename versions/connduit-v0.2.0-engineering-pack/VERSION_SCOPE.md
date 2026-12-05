# CONNDUIT v0.2.0 Scope

**Milestone mapping:** the source design's `v0.2 — Safe to expose` is split. v0.2.0 takes its TLS items and adds Windows, which the design placed in v0.3. The rest of the design's v0.2 moves to v0.3.0.

## Product promise

Route configured HTTP requests to configured backends, over plaintext or TLS on either side, on Linux, macOS, and Windows, with the corrected v0.1.0 behaviour.

## Included

1. Everything in v0.1.0, with the corrections merged after its audit (issues #197 to #216 and the three security fixes).
2. **Windows x64 as a Tier 1 platform:** graceful shutdown on console control events, a release archive, an npm platform package, and CI evidence.
3. **Listener TLS:** operator-supplied certificate and key, HTTP/1.1 only through ALPN, a bounded handshake.
4. **Upstream TLS:** `https` targets, verification on by default, an optional CA bundle per target.
5. A migration guide from v0.1.0.

## Explicitly excluded from v0.2.0

- Multiple targets per upstream, load balancing, and health checks.
- DNS re-resolution policy.
- Configuration reload; certificates are read at startup and rotate with a restart.
- Slow-client minimum-throughput protection.
- Client certificates (mutual TLS) in either direction.
- An option to disable upstream certificate verification.
- ACME or any certificate automation.
- HTTP/2 and HTTP/3; ALPN advertises `http/1.1` only.
- Running as a Windows service; Windows on ARM64.
- Everything v0.1.0 excluded that is not listed under Included.

## Deferred to v0.3.0

Multiple targets and round-robin, the per-target health state machine, DNS policy, safe reload with state continuity, old-generation monitoring, and slow-client protection. They depend on each other and on a state registry that v0.2.0 does not need.

## Why this split

- The audit fixes are unreleased. They should reach users in the next release, not wait for the largest features.
- Windows needs no new dependency and little new code; the platform already builds and passes the test suite in CI.
- TLS is what makes the gateway usable without a separate terminator. It is self-contained: it changes how bytes are carried, not how requests are routed.
- Reload, multiple targets, and health need shared runtime state and are better designed together.

## Release discipline

Unchanged from v0.1.0: a feature is supported only when it is implemented, tested, documented, and operationally understood. Configuration fields exist only when the behaviour behind them exists.
