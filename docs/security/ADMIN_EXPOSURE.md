# Admin listener exposure

**Status:** enforced in `src/config/validation.rs`
**Default:** `127.0.0.1:9901`
**Tests:** `src/config/validation.rs`, `tests/fixtures/admin-public.toml`,
`tests/fixtures/valid-admin-public.toml`, `tests/fixtures/no-admin.toml`

## What the admin listener serves

`/livez`, `/readyz`, and `/stats` (see `docs/operations/` once the runbook
lands). It exposes no configuration, no request data, and no control operations.

## Why loopback is the default

The endpoints have **no authentication**. A remote `/stats` reveals traffic
volume and error rates; `/readyz` reveals when the process is draining. That is
useful to an operator and also useful to an attacker mapping the deployment.

The address therefore defaults to `127.0.0.1:9901` and is **not** taken from the
public listener.

## Exposing it deliberately

A non-loopback address is rejected unless the operator opts in:

```toml
[admin]
address = "0.0.0.0:9901"
allow_remote = true
```

The opt-in is a deliberate act with a name that says what it does. Without it:

```text
admin.address: 0.0.0.0:9901 is not loopback; set admin.allow_remote = true to expose it deliberately
```

## Recommended remote pattern

Prefer keeping the loopback bind and reaching it through one of:

- an SSH tunnel (`ssh -L 9901:127.0.0.1:9901 host`);
- a sidecar or service mesh that authenticates the caller;
- a firewall rule that admits only the monitoring network.

Binding `0.0.0.0` and relying on a network firewall is the last resort: it fails
open if the firewall is misconfigured or the host moves networks.

## Tests

| Fixture | Expectation |
|---|---|
| `admin-public.toml` | rejected at `admin.address` |
| `valid-admin-public.toml` | accepted with `allow_remote = true` |
| `no-admin.toml` | accepted; the address defaults to loopback |
