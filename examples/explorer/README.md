# Explorer: every feature, runnable

A page that lists every feature of connduit as a card. Each card says what the
feature does and which configuration enables it, and has a **Run** button.
Running one sends real requests to a gateway on your machine and shows what was
sent, what came back, the gateway's own access-log line, and whether the
behaviour matched the documentation.

Use it to learn what a setting does before you rely on it, or to check a new
build: **Run all** is a test of the whole product in about half a minute.

## Run it

Node 20 or later, `openssl`, and a connduit binary. No other dependencies.

```sh
cargo build --release
sh examples/explorer/make-certs.sh
node examples/explorer/explorer.mjs target/release/connduit
```

Then open <http://localhost:8088>. On Windows the binary is
`target\release\connduit.exe`. Stop it with Ctrl+C.

To run every scenario without a browser, the way CI does:

```sh
node examples/explorer/check.mjs target/release/connduit
```

## What is running

| Address | What |
|---|---|
| `http://localhost:8088` | the page, served through connduit (`connduit.site.toml`) |
| `https://localhost:8446` | the gateway being explored (`connduit.toml`) |
| `127.0.0.1:9931`, `:9932` | the two admin ports |
| `127.0.0.1:6001` | the explorer app: the page and the scenario runner |
| `127.0.0.1:6002`-`6005` | backends: echo, reports, secure (https), pooled |

Port 6999 must stay unused: it is the upstream that is not there.

There are two gateways because a configuration has one listener. The explored
one uses TLS, trusts no proxy, and has short deadlines so the scenarios that
wait for a deadline take seconds. The other serves the page over plain HTTP, so
no browser needs the demo certificate authority, and it trusts `127.0.0.1`,
which the trusted-proxy scenario uses.

## The scenarios

| Group | Scenarios |
|---|---|
| Routing | prefix and exact routes, segment boundaries, 404, 405 with `Allow`, `strip_prefix`, path normalisation, encoded slashes |
| Headers | forwarding headers, request IDs, trusted proxies, hop-by-hop headers, `preserve_host`, pass-through of redirects and errors |
| TLS | listener TLS and ALPN, refused TLS versions, verified upstream TLS with `ca_file`, an unverifiable upstream |
| Limits | `max_header_bytes`, `max_header_count`, `max_request_body`, per-upstream `max_in_flight` with `queue_wait`, `max_connections` |
| Deadlines | `client_header`, `upstream_connect`, `upstream_ttfb`, `read_idle`, `write_idle` |
| Streaming | streamed responses, chunked uploads, `Expect: 100-continue`, keep-alive and pipelining |
| Protocol safety | `Content-Length` with `Transfer-Encoding`, malformed requests, upgrades, retry on a stale pooled connection |
| Observability | `/livez`, `/readyz`, `/stats`, the access log and what it leaves out, a client that leaves (499) |
| Command line | `--version`, `--help`, `validate` |

Every scenario is an entry in [`scenarios.mjs`](scenarios.mjs): a description,
the configuration snippet, and a function that sends the requests and returns
its checks. Adding one there adds it to the page and to `check.mjs`.

Not covered here: graceful drain, because it ends the gateway being explored.
[`examples/storefront`](../storefront/) and
[`examples/delivery-platform`](../delivery-platform/) check it.

## Files

| File | What it is |
|---|---|
| `connduit.toml` | the explored gateway: every setting connduit has |
| `connduit.site.toml` | the gateway that serves the page |
| `backends.mjs` | the four backend services |
| `scenarios.mjs` | the catalogue of scenarios |
| `explorer.mjs` | starts everything; serves the page and runs scenarios |
| `page.html` | the page |
| `check.mjs` | runs every scenario from the command line |
| `make-certs.sh` | a throwaway CA and two certificates |
