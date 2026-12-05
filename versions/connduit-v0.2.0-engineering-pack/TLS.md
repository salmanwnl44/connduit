# v0.2.0 TLS Contract

The library and crypto provider are chosen in the TLS ADR (M00-03). This document states behaviour, which does not depend on that choice.

## Listener TLS

- Optional per listener. A listener without a `[listeners.tls]` table is plaintext, exactly as in v0.1.0.
- The operator supplies a PEM certificate chain and a PEM private key. Both are read and checked at validation time: a missing file, an unparsable file, an empty chain, or a key that does not match the certificate is a configuration error with a field path. Key material is never printed.
- TLS 1.2 is the floor; TLS 1.3 is preferred. Protocol versions and cipher suites are the library's safe defaults and are not configurable in v0.2.0.
- ALPN advertises `http/1.1` only.
- The handshake is bounded by `timeouts.client_header`. A client that stalls mid-handshake is closed at the deadline and its connection permit released.
- Plaintext sent to a TLS listener fails the handshake and the connection is closed. No HTTP response is attempted.
- After the handshake everything is as on a plaintext listener: header limits, idle deadlines, the body cap, drain.
- Certificates are read once at startup. Rotation is a restart.
- No client certificates.

## Forwarding metadata

`X-Forwarded-Proto` is `https` for a request accepted over TLS and `http` otherwise. An untrusted client still cannot set it; a trusted proxy's value is still honoured.

## Upstream TLS

- A target URL may use `https`. `http` targets are unchanged.
- The upstream certificate is verified: chain to a trusted root, validity period, and host name against the URL's host. There is no option to turn this off in v0.2.0.
- Trust roots are the set chosen in the ADR. A target may add `ca_file`, a PEM bundle that is trusted for that upstream only. It is validated at startup.
- Server Name Indication carries the URL's host.
- `preserve_host` affects the HTTP `Host` header only, never the name used for verification.

## Failures

| Failure | Client sees | Log outcome |
|---|---|---|
| Upstream certificate not trusted, expired, or wrong name | `502 upstream_error` | `upstream_tls` |
| Upstream TLS handshake failure | `502 upstream_error` | `upstream_tls` |
| Upstream TLS handshake exceeds `upstream_connect` | `504 upstream_timeout` | `upstream_connect_timeout` |
| Client TLS handshake failure or timeout | connection closed | none: there is no request |

A TLS failure is never retried: it is not a stale connection.

## Security requirements

- Private keys are read from files the operator protects; the gateway never logs, prints, or serves them.
- Test certificates and keys are generated at test time. None is committed.
- The dependency decision follows `AGENTS.md` section 9 and passes `cargo deny`.

## Not in v0.2.0

Mutual TLS, certificate reload without a restart, ACME, OCSP stapling, session-ticket configuration, cipher or version configuration, HTTP/2.
