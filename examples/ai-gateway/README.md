# AI gateway: connduit in front of model providers

Applications that call language models usually talk to more than one provider:
a hosted chat model, a second vendor over TLS, an embeddings service, a model
on your own GPU. An AI gateway gives them one endpoint and puts the rules in
one place: where each call goes, how large a prompt may be, how long a model
may take, how many generations a GPU runs at once.

This example is that gateway, built from a `connduit` configuration file and
nothing else, with a page that shows which gateway features the deployment
uses and what each one did to the traffic.

```text
                    TLS :8444                 http  :4001  chat        (JSON and token streams)
  applications  ───────────────▶  connduit ──▶ https :4002  messages    (private CA)
                                    │          http  :4003  embeddings
                    admin :9911 ◀───┤          http  :4004  local model (two GPU slots)
                                    │
               dashboard :9912 ◀────┘  reads the gateway's log and /stats
```

The providers are local stand-ins that answer in the shape of the common chat,
messages, and embeddings APIs with canned text. No model runs, no key is real,
and nothing leaves the machine.

## Run it

You need Node 20 or later, `openssl`, and a `connduit` binary (`cargo build
--release` in the repository root, or an installed release).

```sh
sh make-certs.sh
node dashboard.mjs ../../target/release/connduit        # connduit.exe on Windows
```

Open <http://127.0.0.1:9912> and press **Send demo traffic**. One run takes
about five seconds and makes twenty calls, half of them failures on purpose.

Ports 4001-4004, 8444, 9911, and 9912 must be free.

## The analytics page

| Section | What it shows | Where the numbers come from |
|---|---|---|
| Tiles | Requests, share answered, median and 95th-percentile time, bytes, calls turned away | `/stats` and the access log |
| Requests by route | Which route matched each call | access log, `route_id` |
| How requests ended | The gateway's outcome for every call | `/stats`, `outcomes` |
| Median time by route | Time to the provider's first byte and to the end of the response | access log, `upstream_ttfb_ms` and `duration_ms` |
| Features in use | Each gateway feature, the setting that turns it on, and what it did | all three sources below |
| Latest requests | The access log, newest first | access log |

Nothing on the page is simulated. It has three sources:

1. the gateway's access log, one JSON line per request on standard output;
2. the gateway's admin endpoints, `/stats` and `/readyz`;
3. what the stand-in providers received, which is what the gateway sent.

The third source is how the page can say that a spoofed `X-Forwarded-For`
never reached a provider, or that the provider saw the same request ID as the
log line.

## Features shown

| Feature | In `connduit.toml` | In the demo traffic |
|---|---|---|
| TLS at the listener | `[listeners.tls]` | every call |
| Exact and prefix routes | `[[routes]]`, `match` | seven routes |
| No catch-all | no matching route | `/v1/images/generations` is `404` |
| Method allow-list | `methods = ["POST"]` | `GET /v1/chat/completions` is `405` |
| Malformed requests refused | always on | a request without `Host` is `400` |
| Prefix removed | `strip_prefix = true` | `/local/v1/…` reaches the local model as `/v1/…` |
| Verified TLS to a provider | `https` target with `ca_file` | `/v1/messages` |
| Unverifiable provider refused | `https` target without the CA | `/unverified/…` is `502` |
| Provider errors relayed | always on | a provider's `429` and its `Retry-After` arrive unchanged |
| Token streams relayed | always on | a streamed chat arrives in pieces |
| Provider down | `upstream_connect` | `/retired/…` is `502` |
| Retry on a stale connection | always on, idempotent methods | depends on timing; may show zero |
| Prompt size cap | `max_request_body = "256KiB"` | a 300 KiB prompt is `413` |
| Concurrency cap per provider | `max_in_flight = 2`, `queue_wait` | four calls at once: two run, two are `503` with `Retry-After` |
| First-byte deadline | `upstream_ttfb = "3s"` | a model that starts after 4 s is `504` |
| Silent streams cut | `read_idle = "3s"` | a stream that stops mid-answer is ended |
| Request ID end to end | always on | the provider sees the ID in the gateway's log |
| Untrusted client headers | `trusted_proxies = []` | a false address and request ID are replaced |
| API keys stay out of the log | always on | the key reaches the provider and no log line |
| Admin endpoints | `[admin]` | the page polls `/stats` every second |
| Structured access log | always on | the page is built from it |

## What connduit does not do here

It is a reverse proxy, not an AI product. It does not hold provider API keys
or add them to calls: the application sends its own key, and the gateway
passes it through. It does not count tokens, choose a model, fall back from
one provider to another, cache answers, or rate-limit by user. Those belong in
the application or in a service behind the gateway.

## Check it

```sh
node check.mjs ../../target/release/connduit
```

Starts everything, sends the traffic, and checks what the applications saw and
that the dashboard found evidence for every feature. The exit code is the
number of failed checks. CI runs it on Linux and Windows.

## Files

| File | What it is |
|---|---|
| [`connduit.toml`](connduit.toml) | The gateway: a TLS listener, six upstreams, seven routes |
| [`providers.mjs`](providers.mjs) | The four stand-in providers, on Node's standard library |
| [`traffic.mjs`](traffic.mjs) | The calls an application makes, including the ones that fail |
| [`dashboard.mjs`](dashboard.mjs) | Starts everything, collects the evidence, serves the page |
| [`dashboard.html`](dashboard.html) | The analytics page |
| [`check.mjs`](check.mjs) | The end-to-end check |
| [`make-certs.sh`](make-certs.sh) | Creates a throwaway CA and two certificates with `openssl` |

## Notes

- **The deadlines are short** so a run takes seconds. A real model can take
  much longer to produce its first token; size `upstream_ttfb` and `read_idle`
  for the slowest model you serve.
- **Keep `read_idle` above the time a provider connection can take.** A call
  with a body that waits longer than `read_idle` for its provider connection
  is dropped without an answer (issue #308). On Windows a refused connection
  takes about two seconds to report, which is why the demo uses `3s`.
- **The dashboard listens on 127.0.0.1 only** and is part of the example, not
  of connduit. For production, ship the gateway's JSON log to your log system
  and scrape `/stats`.
- **The certificates are for the demonstration.** `make-certs.sh` writes
  unprotected private keys into `certs/`, which is ignored by git.
