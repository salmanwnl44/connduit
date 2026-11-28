# v0.0.1 Test Supplement

> This is the feature-specific test matrix for the v0.0.1 proxy slice. Reuse the repository's existing testing strategy and CI; do not create a second testing standard.

## 1. Strategy

Use:
1. Unit tests for configuration, validation, route matching, target URI construction, and header filtering.
2. Integration tests with local mock upstream servers.
3. Manual smoke tests using `curl`.

Tests must be deterministic and must not depend on public internet services.

## 2. Configuration tests

- valid one-route config;
- valid two-route config;
- missing config file;
- malformed TOML;
- unsupported version;
- missing server address;
- invalid socket address;
- empty upstream list;
- empty route list;
- duplicate upstream ID;
- duplicate route ID;
- duplicate route prefix;
- non-HTTP upstream scheme;
- upstream without host;
- upstream URL with credentials;
- upstream URL with non-root path, query, or fragment;
- route referencing unknown upstream;
- empty or invalid method list;
- invalid route path;
- unknown config field.

## 3. Routing tests

- exact prefix path;
- child path;
- segment-boundary mismatch;
- overlapping prefixes;
- longest prefix wins;
- route miss;
- allowed method;
- method denied;
- `Allow` contains configured methods;
- duplicate prefix rejected during validation.

## 4. Proxy integration tests

Use local mock backends.

- GET reaches the configured backend.
- POST method and body are forwarded.
- query string is preserved.
- two routes reach two distinct backends.
- upstream status is preserved.
- permitted response headers are preserved.
- hop-by-hop headers are removed.
- `Connection`-nominated headers are removed.
- `Proxy-Connection` is removed.
- `Via` is appended.
- method mismatch does not call upstream.
- route miss does not call upstream.
- redirect is passed through and not followed.
- connection failure maps to 502.
- response-header deadline maps to 504.

## 5. Streaming tests

- multi-chunk request body reaches backend;
- multi-chunk response body reaches client;
- large body transfer;
- chunked or unknown-length response;
- client receives first response chunk before backend completes;
- response stream failure terminates the downstream stream;
- no full-body collection helper exists in the proxy forwarding path;
- a response stream lasting longer than 10 seconds is not terminated by the response-header timeout after headers have arrived.

Use channels or barriers in the mock backend to coordinate streaming tests. Avoid tests that depend only on arbitrary sleeps.

## 6. CLI and process tests

- `--help` succeeds;
- missing config argument returns a usage error;
- invalid config exits non-zero;
- occupied listener address exits non-zero;
- valid config starts and serves a request;
- Ctrl+C stops the process cleanly.

## 7. Quality commands

```bash
cargo fmt --check
cargo check --all-targets
cargo test --all-targets
cargo clippy --all-targets --all-features -- -D warnings
```

Run `cargo doc --no-deps` if public library documentation is introduced. Do not add `cargo deny`, `cargo audit`, fuzz infrastructure, or property-testing frameworks solely to make this small preview look more mature. Revisit those when dependency and security requirements justify them.

## 8. Evidence

For each task, record commands actually executed, pass/fail results, behavior covered, and remaining gaps. Do not claim streaming correctness based only on a small-body test.
