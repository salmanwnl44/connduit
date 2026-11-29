# v0.1.0 Configuration Contract

## Format and rules

- TOML is the configuration format.
- The schema version is explicit (`version = 2`). Version 1 is the v0.0.1 schema and is rejected with a migration pointer (ADR-0005).
- Unknown fields are rejected.
- Configuration is parsed and fully validated before activation.
- IDs are stable and unique within their respective resource types.
- Only fields implemented for v0.1.0 are accepted.
- Validation errors should identify the file, table/field path, and source location where available.
- The example in `config/connduit.example.toml` is the reference v0.1 configuration.

## Supported configuration areas

- One HTTP/1.1 plaintext listener.
- Global connection, in-flight, header, and request-body limits.
- Client-header, upstream-connect, upstream-TTFB, read-idle, and write-idle timeouts.
- A separate localhost admin listener.
- Upstreams with one target each.
- Routes with explicit methods, match type, path, upstream, and rewrite policy.

## Validation must reject

- Missing required fields or unsupported schema versions.
- Unknown fields.
- Duplicate listener, route, upstream, or target IDs.
- Routes referencing unknown upstreams.
- Invalid URL schemes or authorities.
- Unsupported multiple-target upstreams in v0.1.0.
- Invalid method tokens.
- Invalid timeout and limit ranges.
- Listener/admin address conflicts.
- Invalid trusted-proxy CIDRs.
- Unsupported combinations and invalid path rules.
- A connection limit that exceeds the validated file-descriptor budget.

## Compatibility

Pre-1.0 releases may make breaking configuration changes, but release notes must explain them. Add `connduit config migrate` when migration is practical. Do not accept later-release fields early.
