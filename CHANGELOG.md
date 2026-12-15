# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before `1.0.0`, minor versions may contain breaking changes; every breaking change is called out explicitly.

## [Unreleased]

### Changed

- **Breaking (library).** A route carries its upstream already resolved, so forwarding no longer searches `config.upstreams` by id on every request. `routing::Route`, `routing::RouteTable` and `routing::RouteMatch` take a type parameter for what a route points at, defaulting to `String` — the configured upstream id — so code that builds a table and matches against it is unaffected. `AppState::routes()` returns `&routing::RouteTable<RouteUpstream>`, where the new public `RouteUpstream` holds the configured id (`RouteUpstream::id()`) and the position `AppState::new` resolved it to; `routing::RouteTable::with_upstreams` is the constructor for routes pointing at anything, and `RouteTable::new` still takes routes carrying an id. No behaviour change: resolution moved from the request to startup, and a route naming an upstream the configuration does not define is still answered `500`, which validation makes unreachable in the first place. Permitted before `1.0.0` (#396).

- **Breaking (library).** `ValidatedUpstream` carries `targets: Vec<ValidatedTarget>` in place of its `url` and `ca` fields, so an upstream can hold more than one target. `ValidatedTarget` is a new public type with the `url` and `ca` of one target. Only the Rust API changes: the configuration file, the HTTP behaviour and the operational contract are unchanged by that reshape on its own. Code reading `upstream.url` reads `upstream.targets.first()` instead; `ca_file` was always a per-target field in the configuration, and the type now matches. Permitted before `1.0.0` (#376).

### Security

- Forwarding metadata from an untrusted client no longer reaches the upstream (GHSA-rjmc-4vp8-37w5). `X-Forwarded-For`, `X-Forwarded-Proto`, `X-Forwarded-Host` and `Forwarded` were already replaced or removed for a peer outside `trusted_proxies`, but every other `X-Forwarded-*` header was relayed verbatim, as were the conventional address headers `X-Real-IP`, `True-Client-IP` and `X-Client-IP`. An upstream reading any of them saw a value the client chose. Every `X-Forwarded-*` header is now removed from an untrusted peer, by prefix rather than by a list of names, so `X-Forwarded-Port` and `X-Forwarded-Server` are covered along with anything not enumerated; the three conventional names are removed as well. Underscores are folded to hyphens before matching, because CGI and FastCGI map both `X-Forwarded-For` and `X_Forwarded_For` to `HTTP_X_FORWARDED_FOR`, so a PHP or CGI upstream cannot tell the two spellings apart. A trusted proxy's values are unchanged. `Via` continues to be appended rather than replaced, because RFC 9110 defines that behaviour and a client may itself be a proxy, so an untrusted client's `Via` entries are unverified and `SECURITY.md` now records that they must not be used for access decisions. Affects 0.1.0, 0.2.0 and 0.2.1 (#366).

- **Breaking (library).** The upstream HTTP clients built for a `ca_file` are keyed per target instead of per upstream. `forwarding::clients_for_upstreams` becomes `forwarding::clients_for_targets`, returning the new `forwarding::TargetClients` — a map from upstream id to a map from target URL to client — and `AppState::with_upstream_clients` becomes `AppState::with_target_clients`, which takes it. The configuration file is unchanged. **This fixes a trust-scope bug, not only an API shape:** a client was built from an upstream's *first* target's roots and used to dial every target of that upstream, and a `ca_file` adds its roots to the platform trust store rather than replacing it, so one target's private CA was trusted when dialling its siblings — including a sibling that named no `ca_file` at all. Each target is now dialled with a client carrying exactly its own roots, and a target that names no `ca_file` uses the shared client, never a sibling's. Permitted before `1.0.0` (#395).

### Added

- A target's `ca_file` applies when that target is dialled, and to nothing else. Two targets of one upstream may name different `ca_file` values, and one may name a bundle while another names none; the validation rule that refused those configurations is removed, because the reason for it is gone (#395).
- An upstream may declare more than one `[[upstreams.targets]]` entry, and two targets naming the same origin are refused. `http://host:80` and `http://host` are recognised as one origin, so an operator cannot create two targets that would share the reload fingerprint and the health state keyed on it (#376).
- Requests to an upstream with more than one target are sent to its targets in rotation, one per request, in the order the configuration lists them. Each upstream rotates independently, and nothing about a request influences which target it gets. **This is load spreading, not failover and not high availability.** There is no health checking in this release, so a target that is down keeps receiving its full share of the rotation until 0.4.0 adds per-target health state: with `N` targets under one upstream and one of them down, roughly `1/N` of that upstream's requests fail — with two targets, half of them. Adding a second target raises the number of requests that fail when one backend dies; it does not lower it. The only cross-target recovery is the one ADR-0022 allows: a request whose **connection** to the chosen target fails may be tried once on another target, and only when it has no body and uses an idempotent method, so a target refusing connections outright is largely survivable for that class of request and for nothing else. A target that accepts a connection and then fails or stalls is **not** failed over — it consumes `timeouts.upstream_ttfb` and the request is answered `504` (`upstream_timeout`). Nothing can make a target ineligible, so the `503` for an empty eligible set does not exist here either; it moved to 0.4.0 with the health machine (#405). **What the rotation costs in throughput: nothing measurable.** It was measured on one revision with the target count as the paired axis — one target against two in front of the same backend process, both gateways resident, their measurement windows alternating seconds apart — and the per-repetition differences straddled zero in two independent runs, in throughput and in p50 alike. So no cost is claimed and none is denied below the harness's noise floor; the method and every figure are in [`docs/engineering/PERFORMANCE_BASELINE.md`](docs/engineering/PERFORMANCE_BASELINE.md) (#425). `docs/operations/CONFIG_VALIDATION.md` states the limitation and its arithmetic in full (#380).
- A request whose connection to one target is never established is tried once on another target of the same upstream. Both ways that can happen qualify: the connection is refused (unresolved, or reset before anything was sent), or it runs out of `timeouts.upstream_connect` without an answer — a dead host or a firewall dropping packets, which is the commoner outage. Only a request with no body using an idempotent method is moved, which is the same restriction the existing retry already carries. It spends that one retry rather than adding a second, so two targets do not mean two attempts on top of it, and `retries_total` counts it. Worst case a request now waits two `upstream_connect` budgets before it is answered; lower that setting if tail latency matters more than availability. A target that **accepts** the connection and then does not answer is not moved: it consumes `timeouts.upstream_ttfb` and returns `504`, because it has the request and may already have acted on it. Taking an unresponsive target out of rotation needs health checking, which arrives in 0.4.0; until then every target keeps its share of the rotation, so this is a narrow mitigation and not redundancy ([ADR-0022](docs/architecture/adr/0022-cross-target-failover-on-connect.md), #398).
- An upstream may declare more than one `[[upstreams.targets]]` entry, and two targets naming the same origin are refused. `http://host:80` and `http://host` are recognised as one origin, so an operator cannot create two targets that would share the reload fingerprint and the health state keyed on it. **Requests are still sent only to the first target**: choosing between them is a later change in this release, so a second target is accepted and recorded but not yet used (#376).
- `client_timeout`: a distinct log outcome and `/stats` counter for a client that stops sending its request body past `read_idle`. It was previously reported as `client_abort`, the same outcome as a client that hung up, which hid the difference between a `read_idle` set tighter than the clients in front of the gateway -- a tuning problem -- and a client or network that went away. The status is unchanged at `400`: a client that has stopped sending is unlikely to read any status, so the outcome is where the operational value is (#322). `docs/operations/RUNBOOK.md` claimed this case failed before a response, which was never true.
- Slow-client protection: `limits.min_response_rate`, in bytes per second, requires a client to take at least that much while a response body is being written to it. It is measured over a tumbling 10-second window, fixed and not configurable, and the first window of each response is exempt. A client that misses it has its connection cut and its request logged with a new outcome, `client_too_slow`; no status is sent, because the response head has gone already. Bytes are counted where the socket takes them, not where the TLS layer accepts plaintext, so a stalled TLS client cannot look fast (#333). The floor runs only while the gateway owes the client bytes: not between requests, and not while the gateway is waiting for the upstream. **The default is `0`, which is off**, and off installs nothing on the write path. The earliest the floor can cut is two windows, so a `timeouts.write_idle` under twenty seconds cuts a client that stops dead first and logs it `client_abort`; the floor still catches a client taking a few bytes every few seconds, which is the case it exists for, but `client_too_slow` is then not the signal for a client that goes silent. The shipped `write_idle` default of `30s` is above that threshold. ADR-0023 records the decision, including why this is a tumbling window and not Apache-style deadline credit (#407).
- `examples/delivery-platform`: a load and fault lab. It measures throughput, pushes past every limit, restarts a backend under load, and checks that the counters, the access log and memory agree afterwards. CI runs it in a short mode (#326).
- `examples/explorer`: a page, served through connduit, where each feature is a card that can be run. It shows what was sent, what came back, the access-log line, and whether the behaviour matched. CI runs all 42 scenarios (#331).
- `scripts/perf`: a harness that measures two arms of one comparison against each other on one machine — requests per second, p50 and p99 latency, and resident memory at a steady connection count — and reports the run-to-run spread beside every figure. Both arms run resident and their measurement windows alternate seconds apart, so the comparison is paired per repetition rather than taken as two runs. `--pair-axis` says what the arms differ in: two revisions of the gateway, or two configurations of one revision, which is how "what does a second target cost?" gets a paired answer at all now that every revision rotates (#425). It is run by hand, gates nothing, and binds no fixed port. Both runs — this release against the `v0.2.1` tag, and one target against two on this release — are recorded with their methodology and their noise floor in [`docs/engineering/PERFORMANCE_BASELINE.md`](docs/engineering/PERFORMANCE_BASELINE.md) (#402, #425).

### Removed

- Four public items that nothing called: `listener::DEFAULT_MAX_CONNECTIONS`, `serve_limited`, `tls::client_config()` and `AppState::client()`. Each was reachable only from its own definition; `serve_limited_with_drain_timeout`, `tls::client_config_with(None)` and `AppState::upstream().client()` do the same work and are already what the gateway uses. Permitted before 1.0 under ADR-0021, which makes the public API a compatibility commitment at 1.0 and not before (#358).

### Fixed

- `write_idle` now bounds a client that stops reading over TLS, without cutting one that is merely slow. The deadline was cleared by any ready write, but above TLS a ready write means the TLS layer buffered the plaintext, not that the socket took it -- `tokio-rustls` documents exactly that. A client that stopped reading could clear the deadline once per frame its buffer still had room for, measured at 6005 ms against a 3 s bound, and in one run was never cut at all. The deadline is now cleared by bytes the socket itself accepted, counted below the TLS layer and read by the deadline above it. A completed flush still clears it, but over TLS none completes while a response is streaming, so a client reading at a healthy 483 KiB/s was being cut at the 30 s default after 15 MB of a 24 MiB download; that download now completes. A client that takes nothing is cut one period after the socket stops accepting, which on loopback is 3022 ms against a 3 s bound (#333, #415).
- The response throughput floor counts bytes the client's socket accepted, not completed flushes. `limits.min_response_rate` credited a window only when a flush completed, and over TLS no flush completes while a response is streaming (#415): a client reading at a healthy 483 KiB/s took 15 MB of a 24 MiB response with **zero** flushes completing, so every window of that transfer would have been credited zero bytes and the connection cut at two windows and logged `client_too_slow` -- the healthy slow client the floor exists to keep. The floor now reads the same socket byte counter the write deadline reads, counted below the TLS layer, so a client whose socket keeps accepting is never cut however long its response takes, and a client that takes nothing is still cut at two windows. Two properties of that counter now apply to the floor, and the configuration documentation states both: it counts **bytes on the wire**, about 0.1% above body bytes because TLS record headers and MACs are counted with the payload, so the floor is marginally generous; and a client that stops reading has one kernel send buffer plus one 64 KiB TLS buffer accepted on its behalf -- 256,397 bytes on Windows loopback -- which the response's exempt first window absorbs. Reachable only with the floor switched on, which is not the default. The earliest the floor can cut is still two windows, so the twenty-second `write_idle` attribution threshold is unchanged ([ADR-0025](docs/architecture/adr/0025-the-throughput-floor-credits-socket-bytes.md), which supersedes ADR-0023 on this point, #416).
- A `Transfer-Encoding` whose list carries an empty element before or between codings is no longer refused. `, chunked` is the same request as `chunked`, which RFC 9110 section 5.6.1.2 requires a recipient to accept. A list naming no coding at all, such as a bare `,`, is still refused, as that section's own examples require. A *trailing* empty element, as in `chunked,`, is still refused by the HTTP layer before the gateway sees it, so this corrects the cases the gateway controls and not that one (#364).
- A `Transfer-Encoding` that lists any coding besides `chunked` is refused with 400. `gzip, chunked` and `chunked, chunked` were accepted: one layer of chunking was removed and the rest was forwarded as if it were the content. Only `chunked` alone is supported, as the HTTP contract says (#328).
- A request is refused with 400 when the path it would be forwarded with begins with `//`, which many backends read as a request for another host. With `strip_prefix` on a route on `/api`, `/api//other.example/x` was forwarded as `//other.example/x`. Repeated slashes later in the path are still forwarded unchanged (#329).
- An upstream response whose body is already malformed when its head arrives is answered `502` (`upstream_error`) instead of leaving the client with nothing. A chunked response whose first chunk size was invalid, in the same packet as the head, closed the connection without sending any response at all: the gateway had relayed a `200` that the HTTP layer had not yet flushed, and the body then failed. The body is now inspected once before the status is committed, without waiting, so a response that sends its head early and its first chunk much later still streams unchanged. A body that fails after the head has been relayed still cuts the connection and is recorded as `upstream_abort`, which is the only thing left once the status has reached the client (#330).
- A `101 Switching Protocols` from an upstream is answered `502` (`upstream_error`) instead of being relayed. The gateway refuses upgrade requests, so no client has asked for one (#330).
- A `Host` header whose port is above 65535 is refused with 400. `Host: localhost:99999` was accepted and the request was forwarded, so the backend received the invalid authority as `X-Forwarded-Host`. The port is now checked against its range, not only its length (#330).
- `connduit validate`, and a run with no `--config`, wait for the log queue to be written out before the process exits, as a served run already did. Nothing was observed to be lost — the queue drained in time under the timing that exists today — but nothing enforced it, and the lines at risk are the diagnostics the command exists to report (#404).

## [0.2.1] - 2026-12-08

A security fix and two corrections to 0.2.0. No configuration changes.

### Security

- The gateway no longer keeps memory for connections that have ended (GHSA-3gfq-p833-x2r9). Every accepted connection left its finished task in the accept loop's set until shutdown, so memory grew with the number of connections ever accepted, about 3 KiB each in a release build, and was never returned; any client able to reach the listener could exhaust it. Finished connections are now released as they end. Affects 0.1.0 and 0.2.0.

### Fixed

- A request with a body is no longer reset when it waits longer than `read_idle` for a capacity slot or an upstream connection. The client-side `read_idle` ran before the gateway had started reading the body, so the request was dropped without an answer; it now runs only while the gateway is waiting for body bytes it has asked for, and the wait is bounded by `queue_wait` and `upstream_connect` as documented. Reachable only with `read_idle` shorter than those waits (#308).
- A request whose connection ends before the gateway has a response now produces its access-log line: status `499`, outcome `client_abort`, with the route and upstream it was heading for. Previously it was counted in `requests_total` and left no line and no outcome, so the counters and the log disagreed. `499` is never sent to a client (#311).

## [0.2.0] - 2026-12-07

The audit corrections to v0.1.0, Windows x64 as a supported platform, and TLS
on the listener and towards upstreams. Upgrading from v0.1.0:
`docs/operations/migration-v0.1.0-to-v0.2.0.md`.

### Added

- `examples/storefront/`: a runnable deployment of the gateway in front of four services (TLS listener, a private-CA `https` upstream, uploads, a static site), with a script that checks about 120 behaviours through the network. CI runs it against the built binary on Linux and Windows (#294).
- `examples/ai-gateway/`: the gateway in front of four stand-in model providers (chat with token streaming, a private-CA `https` provider, embeddings, a local model with two slots), with a local analytics page that shows each gateway feature, the setting that turns it on, and what it did, built from the access log, `/stats`, and what the providers received. CI runs its check on Linux and Windows. The example is not part of the published crate.
- A migration guide from v0.1.0: `docs/operations/migration-v0.1.0-to-v0.2.0.md` lists every configuration that no longer validates and every behaviour change (#267).
- Upstream TLS: a target URL may use `https`. The certificate is always verified against the operating system's trust store and the URL's host name; an optional `ca_file` adds a PEM bundle trusted for that upstream only. A failed handshake is `502 upstream_error` with log outcome `upstream_tls`, and is never retried (#262, #263, #264, #265).
- Configuration: an optional `[listeners.tls]` table with `certificate` and `private_key`. Both PEM files are read and checked against each other at validation time. (#257).
- Listener TLS: a listener with a `[listeners.tls]` table terminates TLS (1.3 and 1.2, HTTP/1.1 only through ALPN). The handshake is bounded by `timeouts.client_header`, plaintext sent to a TLS listener is closed without an HTTP response, and `X-Forwarded-Proto` reports `https` for requests accepted over TLS (#258, #259, #260, #261).
- npm: `@connduit/win32-x64-msvc` carries the Windows binary and the launcher selects it. On Windows the launcher does not forward signals; the console delivers Ctrl+C and Ctrl+Break to the gateway, which drains (#255).
- Releases include a Windows x64 archive, `connduit-<tag>-x86_64-pc-windows-msvc.zip`, with checksums and build provenance (#254).
- Windows: the connection limit is checked against a fixed ceiling of `1000000` instead of the Unix descriptor floor, because Windows has no `RLIMIT_NOFILE`. CRLF configuration files and Windows paths in diagnostics are covered by tests (#253).
- Windows: `CTRL_BREAK`, console close, and system shutdown start the same bounded drain as Ctrl+C. `CTRL_BREAK` is the event a supervisor sends to a process group, so it stands in for `SIGTERM` (ADR-0018, #251).
- Releases attach a CycloneDX 1.6 SBOM (`connduit-<tag>.cdx.json`), covered by `SHA256SUMS` and build provenance; CI generates and validates it on every pull request (ADR-0013).
- ADR-0014: a request with both `Content-Length` and `Transfer-Encoding` is processed by `Transfer-Encoding` alone, never forwarded with both, and its connection is closed. The contract previously said "rejected", which the gateway never did (#200).
- Property tests for the header filters: hop-by-hop removal, `Connection`-nominated headers, `Host` policy, and forwarding metadata against an untrusted peer.

### Changed

- Operator texts describe 0.2.0: the example configuration's header, and two validation messages that still said "in v0.1.0". The runbook and `WINDOWS.md` now explain why a refused connection can be a `504` on Windows, and that Windows `curl` needs `--ssl-no-revoke` against a private-CA certificate (#295).
- The request log event names the selected upstream in `upstream_id` when the forward failed (`upstream_error`, `upstream_connect`, `upstream_tls`, the two timeouts, `capacity_exceeded`), not only when it succeeded. It was `-`, so the log could not say which upstream was failing (#292).
- The threat model, the operator hardening checklist, the runbook, and the support matrix describe TLS as implemented, including what is not: rotation without a restart, expiry alerting, and mutual TLS (#266).
- The TLS stack is chosen: rustls with the aws-lc-rs provider and the operating system's trust roots (ADR-0019). No TLS feature is exposed yet. **Library API:** `forwarding::build_client` and `build_client_with_connect_timeout` return `forwarding::ClientError` instead of `reqwest::Error`, and `StartupError::Client` carries it.
- Windows x64 is a Tier 1 platform from this version (ADR-0018). Windows is a release target again; v0.1.0 had none.
- The `Dockerfile` builds with the stable toolchain, like the release archives, and no longer advertises the admin port. The documents state that no container image is published; the CI smoke test now forwards a request through the container (#212).
- The release workflow runs the full gate (format, lints, tests, dependency policy, launcher tests) and requires the tag to be on `main` before it builds or publishes anything; CI runs on `main` are no longer cancelled by a later push (#208).
- A declared `Content-Length` is forwarded in both directions when it is unambiguous, instead of re-framing every body as chunked. `HEAD` responses keep their length, fixed-length uploads reach origins that do not accept chunked bodies, and a `GET` request with a body is forwarded with it (ADR-0015, #203).

### Security

- The npm launcher's version check searches at most the first 256 characters of the binary's `--version` output, with bounded number lengths. The previous pattern could take quadratic time on a long run of digits from a binary named by `CONNDUIT_BINARY` (code scanning alert `js/polynomial-redos`).
- `serde_json` 1.0.154 to 1.0.157 for RUSTSEC-2026-0649 (deserializing `RawValue` from a map skips JSON validation). The gateway does not use `RawValue`; the update keeps the dependency policy check passing.
- An HTTP/1.1 request with no `Host`, an empty `Host`, or a `Host` that is not `host[:port]` is refused with `400 bad_request`, as RFC 9112 requires. Such requests were forwarded, and the value was copied into `X-Forwarded-Host`. An HTTP/1.0 request may still omit `Host` (#290).
- The upstream request carries the gateway's `X-Request-Id`: the generated one, or a trusted proxy's when it was honoured. Previously the gateway sent none of its own and forwarded whatever an untrusted client supplied, so upstream logs could not be joined to gateway logs and carried a client-chosen value (#289).
- Percent-encoded dot segments (`%2E%2E`) are resolved like `..` before routing. Previously the route was chosen on the encoded path while the upstream received the resolved one, so a request could reach paths outside its route's prefix.
- An upload the client abandons is aborted towards the upstream. Previously the gateway ended the upstream request cleanly, so the upstream processed a partial body as if it were complete.
- The stale-connection retry applies only to idempotent methods (`GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE`). A `POST` without a body used to be replayed, so it could be executed twice while the client saw one response (ADR-0017).

### Fixed

- A `413` sent while the request body is still arriving now reaches the client. The gateway closed the connection with the rest of the body unread, which resets it, and the reset could destroy the response before the client read it; on a TLS listener the client usually saw only "connection reset". A closing connection now shuts its write side and discards inbound bytes for up to one second before it is released (#291).
- Proxy environment variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`) are ignored. Upstream requests were sent through the proxy they named, so the environment could redirect or break every route (#288).
- Log lines still queued at shutdown are written before the process exits, so the last request events of a drain are no longer lost (#216).
- `read_idle` is enforced on the upstream response body: a gap longer than the bound between chunks aborts the exchange, releases its in-flight permits, and is recorded as `upstream_abort` (#206).
- The request event and its counter are recorded when the exchange ends, not when upstream headers arrive. A response that fails or is abandoned mid-stream is now `upstream_abort` or `client_abort` instead of `forwarded`, `duration_ms` covers the whole exchange, and the event gains `upstream_id`, `upstream_ttfb_ms`, `bytes_in`, and `bytes_out` (#207).
- Gateway error bodies include `request_id`, equal to the `X-Request-Id` header (#205).
- `read_idle` and `write_idle` run only while a read or write is stalled. Previously they ran from the last successful I/O, so an upstream slower than `write_idle`, a keep-alive connection reused after `write_idle`, and any response longer than `read_idle` were aborted (#197). An idle keep-alive connection is now closed after `read_idle`.
- `CONNECT` and `TRACE` are answered `405` for every target; `CONNECT` used to get `400` and `TRACE` on an unrouted path `404`. Validation rejects both in `routes[].methods` (#202).
- An upstream connect that exceeds `upstream_connect` is answered `504 upstream_timeout` (log outcome `upstream_connect_timeout`) instead of `502` (#201).
- `limits.max_header_count` and `limits.max_header_bytes` are enforced; a request over either limit is answered `431`. They were validated but never applied (#198).

### Breaking

- Validation rejects four settings that were accepted and could not work: a method with a lower-case letter (`"post"` is not `POST`, so the route answered every request `405`), a non-ASCII character in a route path (it could never match; percent-encode it), `queue_wait` without `max_in_flight` on the same upstream (it was ignored), and port `0` in a listener address, the admin address, or an upstream URL (#293).
- `limits.max_header_bytes` below `8192` is rejected by validation: the HTTP layer cannot use a smaller request-head buffer (#198).
- Validation enforces ceilings: in-flight limits at most `1000000`, `max_header_bytes` at most 16 MiB, `max_header_count` at most `10000`, and timeouts and `queue_wait` at most `24h`. A larger in-flight limit used to pass `validate` and then panic at startup (#199).

## [0.1.0] - 2026-12-02

### Breaking

- Configuration schema is now `version = 2`. A `version = 1` file is rejected with a pointer to `docs/operations/migration-v0.0.1-to-v0.1.0.md`; there is no automatic migration (ADR-0005).
- The admin listener is a separate listener. It binds loopback by default; a non-loopback address requires `admin.allow_remote = true` (#121).
- Windows is no longer a release target. CI still builds `x86_64-pc-windows-msvc` as a portability signal, but no Windows artefact is published (ADR-0006, D2).

### Added

- Path normalization exactly once, with dot-segment resolution, preserved repeated slashes, and rejection of `%2F`, `%5C`, NUL, and invalid percent encoding (#101).
- Exact and prefix route matching with exact-first precedence; `strip_prefix` rewriting (#102, #103).
- Request IDs generated per request, honoured only from trusted proxies, and repeated in the response and log (#105).
- Header contract: hop-by-hop removal, `Host` rewrite with per-upstream `preserve_host`, and generated `X-Forwarded-*` metadata (#106).
- Split deadlines for client headers, upstream connect, upstream TTFB, read idle, and write idle (#111, #112).
- Global and per-upstream in-flight capacity with `503 capacity_exceeded` and `Retry-After` (#113).
- Request-body cap enforced before forwarding and mid-stream (#114).
- One stale-connection retry for bodyless requests, counted (#116).
- Admin listener with `/livez`, `/readyz`, `/stats`; readiness flips before drain (#117).
- Bounded counters for requests, outcomes, retries, capacity refusals, and log drops (#118).
- `Dockerfile` for a distroless container image, and a container smoke test (#122). No image is published.
- npm launcher (`@connduit/connduit`) and four Tier-1 platform packages (#124, #125).
- Release artefacts for four targets with `SHA256SUMS` and build provenance (#123).
- Published on crates.io: `cargo install connduit` builds the proxy from source.
- Property tests for config, paths, and routing; fuzz targets for config, paths, router, and headers (#104).

### Fixed

- Duplicate `Host` headers are refused instead of forwarded (#97).
- TOML diagnostics keep the parser's line and column instead of dropping them (#100).
- A request that fails mid-response truncates instead of receiving a JSON error (#109).

### Changed

- The npm launcher is published as `@connduit/connduit`: the registry refuses the unscoped `connduit` name for this account.
- The server owns its HTTP/1 connection loop so Hyper's header deadline is configurable (ADR-0010).
- The npm launcher selects musl on Alpine and glibc otherwise.

## [0.0.1] - 2026-11-29

First functional developer preview. Narrow by design; see the README for the
excluded features.

### Added

- Engineering governance, threat model, LLMOps policies, and repository
  configuration committed with the baseline.
- Configuration: strict TOML loading with distinct errors for a missing file,
  malformed TOML, unknown fields, and schema violations; semantic validation of
  all 14 rules with every failure reported in one pass.
- Routing: longest-prefix matching on the raw encoded path at a segment
  boundary, case-sensitive, with an explicit method allowlist and a `405`
  `Allow` header.
- Server: one HTTP/1.1 listener, graceful Ctrl+C shutdown, and a non-zero exit
  on bind failure.
- Forwarding: one shared HTTP client with redirects disabled, origin-only target
  construction that preserves the raw path, hop-by-hop and `Connection`-nominated
  header removal, `Via` appending, streamed request and response bodies, and a
  10-second response-header deadline mapping to `504`/`502`.
- Errors: six stable codes with a JSON body.
- Observability: one structured log event per request with route, method,
  status, duration, and outcome; no credentials, cookies, or query strings.

### Changed

- `README.md` re-encoded from UTF-16LE to UTF-8 and rewritten to describe what
  v0.0.1 actually does, including its limits.

### Security

- No production security claims. The gateway does not terminate TLS, authenticate
  clients, or rate limit.


[Unreleased]: https://github.com/salmanwnl44/connduit/compare/v0.2.1...HEAD
[0.2.1]: https://github.com/salmanwnl44/connduit/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/salmanwnl44/connduit/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/salmanwnl44/connduit/compare/v0.0.1...v0.1.0
[0.0.1]: https://github.com/salmanwnl44/connduit/releases/tag/v0.0.1
