# Storefront: connduit in front of a small shop

A complete deployment you can run on one machine: the gateway, four backend
services, real TLS certificates, and a script that checks what the gateway does
through the network.

It exists for two reasons. It shows every configuration field doing its job in
a setting that looks like a real one. And it tests the product the way an
operator uses it (a config file, the built binary, separate processes), which
is how it found six defects that the in-process test suites had missed.

```text
                      TLS :8443                 http  :3001  users     (JSON CRUD)
  browser / curl  ───────────────▶  connduit ──▶ https :3002  catalog   (private CA)
                                      │          http  :3003  uploads   (request bodies)
                      admin :9901 ◀───┘          http  :3004  web       (static site)
```

## Files

| File | What it is |
|---|---|
| [`connduit.toml`](connduit.toml) | The public edge: a TLS listener, seven upstreams, eight routes |
| [`connduit.internal.toml`](connduit.internal.toml) | The same gateway behind a load balancer: plaintext, a trusted proxy, `preserve_host` |
| [`services.mjs`](services.mjs) | The four backends, on Node's standard library |
| [`make-certs.sh`](make-certs.sh) | Creates a throwaway CA and two certificates with `openssl` |
| [`check.mjs`](check.mjs) | Starts everything and checks about 120 behaviours |

You need Node 20 or later, `openssl`, and a `connduit` binary (`cargo build
--release` in the repository root, or an installed release).

## Run the check

```sh
sh make-certs.sh
node check.mjs ../../target/release/connduit        # connduit.exe on Windows
```

Each line is one behaviour. The exit code is the number that failed. The script
starts the services and the gateway itself, so ports 3001-3004, 8080, 8443, and
9901 must be free.

## Run it by hand

```sh
sh make-certs.sh
node services.mjs &
connduit --config connduit.toml          # from this directory
```

The certificate paths in `connduit.toml` are relative, and relative paths are
resolved against the working directory, so start the gateway from here.

```sh
curl --cacert certs/ca.pem https://localhost:8443/api/users
curl --cacert certs/ca.pem https://localhost:8443/api/catalog/items
curl --cacert certs/ca.pem -X POST --data-binary @README.md https://localhost:8443/api/uploads
curl --cacert certs/ca.pem https://localhost:8443/api/users/_debug/request   # what the backend received
curl http://127.0.0.1:9901/stats
```

On Windows, `curl` uses Schannel, which checks certificate revocation and fails
without a message for a private CA that publishes no revocation list. Add
`--ssl-no-revoke`.

## What the configuration shows

| In `connduit.toml` | Behaviour to look for |
|---|---|
| `[listeners.tls]` | TLS 1.3 and 1.2, HTTP/1.1 only; `X-Forwarded-Proto: https` reaches the backends |
| `trusted_proxies = []` | A client's `X-Forwarded-For` and `X-Request-Id` are replaced, not believed |
| `max_request_body = "1MiB"` | A larger upload is `413`, whether its size is declared or it grows while streaming |
| `max_header_bytes`, `max_header_count` | A larger request head is `431` |
| `client_header = "2s"` | A request head, or a TLS handshake, that does not finish in time is dropped |
| `upstream_ttfb = "3s"` | `/api/catalog/slow?ms=4000` is `504` |
| `read_idle = "3s"` | `/api/catalog/stall` is cut and logged as `upstream_abort` |
| upstream `reports`: `max_in_flight = 1`, `queue_wait = "100ms"` | A second report while one runs is `503` with `Retry-After` |
| upstream `catalog`: `https` with `ca_file` | Verified against the demo CA |
| upstream `catalog-unverified`: `https` without `ca_file` | `502`, logged as `upstream_tls`: verification cannot be skipped |
| upstream `legacy`: nothing listens | `502`, logged as `upstream_connect` |
| route `catalog-api`: `strip_prefix = true` | `/api/catalog/items` reaches the catalog as `/items` |
| route `home`: `path_type = "exact"`, `path = "/"` | Only `/` matches; there is no catch-all, so `/checkout` is the gateway's `404` |
| route `uploads`: `methods = ["POST"]` | `GET /api/uploads` is `405` with `Allow: POST` |

`connduit.internal.toml` shows the other side of `trusted_proxies`: with the
load balancer's address listed, its `X-Forwarded-*` headers are extended and
its request ID is kept.

## Notes

- **The deadlines are short** so the check finishes in about half a minute. Use
  `config/connduit.example.toml` for production-sized values.
- **A refused connection is slow on Windows.** The operating system retries for
  about two seconds before it reports the refusal. `upstream_connect` is `5s`
  here so the dead `legacy` upstream is a `502` on every platform; with a
  deadline under two seconds, Windows reports a `504` instead.
- **The drain check runs on Linux and macOS only.** It sends `SIGTERM`, which
  Windows does not have, and Node cannot send a console control event. Drain
  on Ctrl+Break is covered by `tests/windows_process_tests.rs`.
- **The certificates are for the demonstration.** `make-certs.sh` writes
  unprotected private keys into `certs/`, which is ignored by git. Do not reuse
  them.
