# v0.1.0 Test Plan

Tests must be deterministic, local, and independent of public internet services. Use a mock-upstream harness rather than live third-party backends.

## Required test layers

### Unit tests
- Config parsing, unknown-field rejection, validation paths.
- Route matching, method handling, prefix boundaries, exact paths.
- Path normalization and rewrite joining.
- Header filtering, `Connection`-nominated header removal, Host policy.
- Error mapping and request-ID behavior.
- Timeout and limit parsing.

### Property tests
- Path normalization invariants.
- Route matcher consistency.
- Configuration validation invariants.
- Header sanitation invariants where practical.

### Fuzz targets
- TOML/config parser and validator boundaries.
- Request-target/path normalization.
- HTTP header/framing validation.
- Route matching inputs.

### Integration tests
- End-to-end request to mock upstream.
- Request and response streaming.
- First response chunk reaches client before upstream completes.
- Large request and response bodies without full buffering.
- Slow client/backpressure.
- Upstream connect and TTFB timeouts.
- Read-idle and write-idle deadlines.
- Client cancellation and upstream reset.
- Permit release after success, timeout, and cancellation.
- Per-upstream and global capacity rejection.
- Narrow stale-connection retry conditions and negative cases.
- 404/405 distinction and `Allow`.
- 413 behavior for known and streaming body overflow.
- Graceful shutdown and bounded draining.
- Admin `/livez` and `/readyz`.
- Log redaction and bounded telemetry behavior.

## Release and packaging tests
- Build every Tier 1 target.
- Install binaries in clean environments.
- Verify Docker image starts, serves traffic, and drains.
- Verify npm install with scripts disabled.
- Verify npm platform package selection and unsupported-platform error.
- Verify `CONNDUIT_BINARY` override.
- Verify SIGINT, SIGTERM, and SIGHUP forwarding and child exit-code propagation.
- Verify root and platform package versions match.
- Inspect `npm pack --dry-run` output and package allowlists.
- Verify checksums and provenance.

## Performance evidence

Do not publish unsupported performance claims. Benchmark against direct-backend and established-proxy baselines using reproducible workloads. Record environment, payload sizes, concurrency, streaming behavior, throughput, latency percentiles, CPU, and memory.
