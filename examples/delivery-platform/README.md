# Delivery platform: a load and fault lab

The other two examples check that connduit behaves correctly one request at a
time. This one puts it under load and breaks things around it, to answer three
questions: how fast is it, what happens at and past its limits, and do its own
numbers add up afterwards.

The setting is the public edge of a food-delivery platform. Seven services sit
behind the gateway:

| Service | Address | What it is for |
|---|---|---|
| api | `http://127.0.0.1:5001` | menus and orders: the bulk of the traffic |
| pricing | `http://127.0.0.1:5002` | a quote takes 150 ms; eight run at once, a caller waits 50 ms |
| tracking | `http://127.0.0.1:5003` | courier positions as a server-sent event stream |
| media | `http://127.0.0.1:5004` | photo uploads and downloads up to 48 MiB |
| partner | `https://localhost:5005` | a partner API behind a private CA, with `preserve_host` |
| kitchen | `http://127.0.0.1:5006` | the service the lab kills and restarts |
| legacy | `http://127.0.0.1:5007` | closes idle connections after 200 ms |

A configuration has one listener, so the gateway runs twice: `connduit.toml` is
the TLS edge that clients reach directly (port 8445, admin 9921), and
`connduit.internal.toml` is the same gateway behind a load balancer it trusts
(plaintext, port 8085, admin 9922).

## Run it

Node 20 or later, `openssl`, and a connduit binary. No other dependencies.

```sh
cargo build --release
sh examples/delivery-platform/make-certs.sh
node examples/delivery-platform/lab.mjs target/release/connduit        # about two minutes
node examples/delivery-platform/lab.mjs target/release/connduit --quick # about one; CI runs this
```

On Windows the binary is `target\release\connduit.exe`. Ports 5001-5007, 8085,
8445, 9921 and 9922 must be free.

## What it does

1. **Command line.** `--version`, `--help`, `validate` on good configurations
   and on thirteen broken ones, a missing file, a second instance on ports that
   are taken.
2. **HTTP behaviour and limits.** Routing, rewriting, the header policy for
   trusted and untrusted peers, pipelining, HTTP/1.0, chunked uploads,
   `Expect: 100-continue`, nine malformed requests, upgrades, header and body
   limits, TLS versions and ALPN, the admin endpoints.
3. **Throughput and latency.** One small GET over keep-alive connections:
   direct to the backend, through the plaintext gateway, through the TLS edge;
   then with a new connection for every request.
4. **A realistic traffic mix.** A hundred clients browsing, ordering, asking
   for quotes, uploading photos and calling the partner API, while thirty
   couriers are tracked over event streams.
5. **Abuse.** A burst above an upstream's capacity, 600 idle connections
   against a limit of 400, request heads that drip in one byte at a time, an
   upload that stalls, a client that asks for 48 MiB and never reads it, 200
   event streams at once, a client that leaves in the middle of a download.
6. **Faults.** A backend killed and restarted under load; an upstream that
   closes pooled connections.
7. **Whether it adds up.** `requests_total` against the access log and the
   outcome counters, memory across tens of thousands of closed connections,
   throughput at the end against the start, and (not on Windows) a drain with
   requests in flight.

## Reading the output

Each line is one of three things:

- a **measurement** (`label: value`), such as requests per second;
- a **check** (`ok` or `FAIL`): something the gateway must do. The exit code is
  the number of failed checks;
- a **finding** (`!!`): something that is not wrong by the contract but that an
  operator should know about, with a severity.

The same results go to `report.md` and `report.json` in this directory.

The load generator is single-threaded Node on the same machine as the gateway
and the backends, so the throughput figures are a floor and are only comparable
with each other. Checks never depend on a throughput figure, except that the
gateway must not have collapsed by the end of the run; a moderate drop is a
finding, because two passes a second apart have differed by half on a shared CI
runner.

How far a floor it is: against the plain listener on a six-core Windows laptop,
[`oha`](https://github.com/hatoo/oha) at 50 connections measured 22,456
requests per second through the gateway and 46,922 straight to the backend,
p50 2.33 ms against 0.93 ms, with the gateway's p99 the lower of the two
(2.92 ms against 3.42 ms). The same machine through this harness reports a few
thousand per second, so the figure below is the Node client's ceiling. Raising
concurrency did not raise the gateway's own rate: 21,217/s at 100 connections
and 19,725/s at 250, and at 400 it reached `max_in_flight` and shed the excess
as `503` while still completing about 22,000/s, with no retries and no
`internal_error`. Use `oha` for any number that is meant to describe the
gateway, and this harness for whether the gateway behaves.

The harness reports the end-of-run figure as roughly half the first one, on CI
and on a developer machine alike. That is the client: measured with `oha` on
the same gateway, 23,019/s before shedding 438,000 requests at 400 connections
and opening 100,000 fresh connections, then 24,739/s and 23,897/s after it.
Hence the finding rather than a failed check.

## What it has found

- Memory grew with every connection the gateway had ever accepted and was never
  returned. Fixed; the check "memory does not grow with the number of
  connections ever accepted" is the regression guard.
- An upload that stalls past `read_idle` is answered `400` with the message for
  a malformed request, and logged as `client_abort`.
- Silent connections can hold every connection slot until `client_header`
  expires; there is no limit per client address.
- A stopped backend is tried again by every request; nothing remembers that it
  is down.
