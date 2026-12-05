# CONNDUIT Security Requirements for v0.1.0

This document records engineering requirements; it is not a vulnerability disclosure contact policy. Add a verified security contact and response process before public release.

## Request and proxy safety

- Strictly validate HTTP framing; never forward ambiguous `Content-Length`/`Transfer-Encoding` combinations (ADR-0014).
- Reject duplicate Host, invalid percent encoding, NUL, encoded slash, and encoded backslash.
- Strip hop-by-hop headers and headers nominated by `Connection`.
- Do not trust inbound `Forwarded`, `X-Forwarded-*`, or request-ID values unless the immediate peer is configured as trusted.
- Never log credentials, cookies, authorization values, or sensitive query parameters.
- Do not follow upstream redirects.
- Reject unsupported protocols rather than partially handling them.

## Resource exhaustion controls

- Bound connections, in-flight requests, per-upstream concurrency, queue wait, header bytes/count, request body size, and telemetry queue.
- Ensure permits are released on completion, error, timeout, and cancellation.
- Enforce write-idle deadlines at the I/O layer.
- Do not let logging/telemetry block request processing.
- Validate connection limits against the operating system file-descriptor budget.

## Admin listener

- Bind admin endpoints to localhost by default.
- Expose only liveness, readiness, and read-only runtime statistics in v0.1.0.
- Warn operators not to publish the admin port externally.
- In container deployments, require deliberate admin bind configuration.

## Supply chain and release

- Build release artifacts in CI.
- Publish checksums and build provenance.
- Use npm provenance/trusted publishing where supported and require two-factor authentication.
- Do not use install-time binary downloads.
- Verify package contents with `npm pack --dry-run`.
- Do not publish until license selection, package identity, and clean-install checks are complete.

## Deferred security features

TLS, authentication, API keys, authorization policies, audit events, CORS, and authenticated admin APIs are not v0.1.0 commitments. Do not imply otherwise in documentation.
