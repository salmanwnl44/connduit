# Module Map — CONNDUIT v0.2.0

**Status:** Implementation baseline
**Scope:** v0.2.0 only
**Specification:** [`versions/connduit-v0.2.0-engineering-pack/`](../../../versions/connduit-v0.2.0-engineering-pack/)
**Work tracking:** [`WORK_BREAKDOWN.md`](WORK_BREAKDOWN.md)

This map says where v0.2.0 work lands in the source tree. The v0.1.0 design rules still hold: one binary and one library, no empty scaffolding, no placeholder configuration fields, one owner per piece of state.

---

## 1. Where each module changes the code

| Plan module | Source modules touched | New source modules |
|---|---|---|
| M01 Windows support | `src/lib.rs` (shutdown signal), `src/config/budget.rs`, `npm/connduit/bin/connduit.js` | `npm/platforms/win32-x64-msvc/` |
| M02 Listener TLS | `src/config/` (model, validation), `src/listener/`, `src/lib.rs`, `src/forwarding.rs` | `src/tls.rs`: loading certificates and keys, building the acceptor |
| M03 Upstream TLS | `src/config/validation.rs` (target scheme, `ca_file`), `src/forwarding.rs` (client construction, failure classes), `src/telemetry/counters.rs` | none; one client per distinct trust configuration lives in `forwarding` |
| M04 Operations and documentation | none | none |
| M05 Release | `Cargo.toml`, `npm/` manifests | none |

`src/tls.rs` is created by M02-01, when its first behaviour exists. It depends on `config` types and on the TLS library only. Nothing else imports the TLS library directly.

## 2. Dependency direction

```text
main -> lib -> { config, listener, routing, forwarding, idle, body, capacity, errors, admin, telemetry, tls }
listener -> tls        (accepting)
forwarding -> tls      (trust roots for upstream clients)
tls -> config          (paths and parsed material)
```

No cycles. `tls` never reads a request and never logs key material.

## 3. Stream layering on the client side

```text
TcpStream
  -> PermitStream            connection limit (listener)
  -> TLS stream              only when the listener has a tls table (M02-02)
  -> IdleTimeoutStream       read_idle / write_idle on what the client actually sends and receives
  -> Hyper HTTP/1.1
```

The idle wrapper sits above TLS so its deadlines measure application progress. The handshake happens below it and is bounded separately by M02-03.

## 4. Configuration additions

```toml
[[listeners]]
name = "public"
address = "0.0.0.0:8443"

[listeners.tls]                      # optional; absent means plaintext, as in v0.1.0
certificate = "/etc/connduit/tls/fullchain.pem"
private_key = "/etc/connduit/tls/key.pem"

[[upstreams]]
id = "users"
[[upstreams.targets]]
url = "https://users.internal:8443"  # https is new
ca_file = "/etc/connduit/ca/internal.pem"   # optional
```

The schema version stays `2`: every addition is optional, and a v0.1.0 binary rejects the new fields as unknown, which is the documented behaviour for a newer configuration.

## 5. Tests

| Kind | Location |
|---|---|
| Windows process test | `tests/windows_process_tests.rs`, compiled only on Windows |
| TLS listener tests | `tests/tls_listener_tests.rs` |
| TLS upstream tests | `tests/tls_upstream_tests.rs`, with `tests/support` in TLS mode |
| Launcher tests | `npm/connduit/test/` |

Certificates are generated inside the tests. No certificate or key is committed.
