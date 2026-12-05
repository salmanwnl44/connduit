# v0.1.0 Release Checklist

## Product and owner decisions
- [ ] Confirm product/package naming and check registry/trademark confusion.
- [x] Licence confirmed as MIT (ADR-0007); declared in `LICENSE` and `Cargo.toml`.
- [x] Security contact and disclosure process: `SECURITY.md`, with GitHub private vulnerability reporting enabled (#213).
- [x] npm dist-tag policy confirmed: `latest` for releases, `next` for pre-releases (ADR-0016).

## Implementation
- [ ] All v0.1.0 scope items are implemented.
- [ ] No later-version feature is accidentally accepted by configuration.
- [ ] Streaming is proven for request and response bodies.
- [ ] Deadlines work at the I/O layer.
- [ ] Capacity limits and cancellation behavior are bounded and tested.
- [ ] Error and mid-stream failure behavior matches the contract.
- [ ] Graceful shutdown and readiness/draining behavior are verified.

## Quality and security
- [ ] Unit, integration, property, and fuzz tests pass.
- [ ] Dependency/license/security review is complete.
- [ ] Logs redact secrets and sensitive query values.
- [ ] Admin listener exposure is documented and safe by default.
- [ ] No unsupported performance claims appear in docs.

## Distribution
- [ ] CI builds all four Tier 1 targets.
- [ ] Clean-environment binary installation works on each target.
- [ ] Docker image smoke test passes.
- [ ] npm package works with `--ignore-scripts`.
- [ ] Signal forwarding and exit-code propagation pass.
- [ ] Root and platform package versions match.
- [ ] `npm pack --dry-run` contents are reviewed.
- [ ] Checksums and build provenance are attached.
- [ ] README, SECURITY.md, issue tracker, and confirmed LICENSE are included.

## Documentation
- [ ] README quick start matches the actual CLI/config implementation.
- [ ] Support matrix lists only verified targets and features.
- [ ] Changelog lists breaking changes and known limitations.
- [ ] Configuration example validates against the release binary.
- [ ] Release notes clearly distinguish implemented features from future roadmap items.
