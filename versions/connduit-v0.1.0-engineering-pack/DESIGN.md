# CONNDUIT

## Final Engineering Design

### Streaming-first, self-hosted HTTP gateway written in Rust

**Document status:** Final baseline design\
**Design version:** 1.0\
**Supersedes:** Nexus Gateway plan and Connduit engineering plans v2 and
v3\
**Project name:** CONNDUIT\
**Package name:** `connduit`\
**Implementation model:** One Rust package, one executable, one process\
**Product scope:** General-purpose HTTP gateway with first-class
streaming support

------------------------------------------------------------------------

## 1. Executive decision

CONNDUIT is a self-hosted HTTP gateway. It accepts HTTP requests,
matches configured routes, forwards requests to configured upstreams,
and streams responses back to clients. It provides one controlled point
for routing, resource limits, access control, and operational
visibility.

The product is not an AI-only gateway. It is a general-purpose gateway
designed to handle ordinary HTTP services as well as long-lived
streaming workloads such as Server-Sent Events and AI inference.

The product's differentiation is developer experience:

-   Install and run the gateway with minimal setup.
-   Validate configuration before activation and report precise error
    locations.
-   Provide predictable HTTP behavior and explicit failure semantics.
-   Stream request and response bodies without implicit full-body
    buffering.
-   Keep resource use bounded and operational behavior observable.

CONNDUIT will not compete on unverified performance claims. Performance
claims require reproducible benchmarks against a direct backend and
established proxies.

### 1.1 Product promise

Route configured HTTP requests to configured backends while preserving
documented streaming behavior, HTTP semantics, and resource limits.

### 1.2 Core principles

1.  Correctness before feature count.
2.  Streaming by default; buffering must be explicit and bounded.
3.  Reject ambiguous or malformed requests rather than guessing.
4.  Bound connections, in-flight requests, queues, bodies, and
    telemetry.
5.  Validate configuration before activation.
6.  Preserve compatible runtime state across configuration reloads.
7.  Make operational behavior observable from the first release.
8.  A feature is supported only when it is implemented, tested,
    documented, and operationally understood.

### 1.3 Explicit non-goals through v1.0

The following are outside the v1.0 commitment:

-   Service mesh or Kubernetes control plane
-   Distributed control plane
-   WebSocket, gRPC, HTTP/2, and HTTP/3
-   Plugin marketplace or third-party extension API
-   Distributed rate limiting
-   Dynamic service discovery
-   Response caching
-   Request-body schema validation or transformation
-   Automatic certificate management / ACME

These may be reconsidered after v1.0 based on demonstrated demand and a
separate design decision.

------------------------------------------------------------------------

## 2. System architecture

### 2.1 Deployment shape

The initial system is a modular monolith:

-   One Cargo package
-   One Rust executable
-   One process
-   One `lib.rs` containing reusable application logic
-   One thin `main.rs` responsible for process startup and CLI wiring

Do not split the project into multiple crates until a real reuse,
ownership, or dependency boundary justifies it.

### 2.2 Proposed source layout

``` text
connduit/
├── Cargo.toml
├── Cargo.lock
├── src/
│   ├── main.rs
│   ├── lib.rs
│   ├── cli/
│   ├── config/
│   ├── listener/
│   ├── request/
│   ├── routing/
│   ├── proxy/
│   ├── upstream/
│   ├── runtime/
│   ├── limits/
│   ├── errors/
│   ├── admin/
│   └── telemetry/
├── testkit/
│   └── mock_upstream/
├── tests/
│   ├── integration/
│   └── security/
├── fuzz/
├── benches/
└── docs/
    ├── configuration.md
    ├── operations.md
    ├── security.md
    └── decisions/
```

Create a module when its first behavior is implemented. Avoid empty
architectural scaffolding.

### 2.3 Component responsibilities

  -----------------------------------------------------------------------
  Component                           Responsibility
  ----------------------------------- -----------------------------------
  CLI                                 Parse commands, select config,
                                      validate, run, reload, report
                                      version

  Config                              Parse, validate, normalize, and
                                      build immutable configuration
                                      snapshots

  Listener                            Accept client connections and
                                      enforce connection/header limits

  Request                             Parse and validate HTTP framing;
                                      build request context

  Routing                             Normalize paths, match routes, and
                                      apply method rules

  Proxy                               Forward headers and stream
                                      request/response bodies

  Upstream                            Resolve targets, connect, pool
                                      connections, and represent target
                                      state

  Runtime                             Own active snapshots and stateful
                                      runtime registries

  Limits                              Manage global and per-upstream
                                      permits and bounded queues

  Errors                              Map failures to stable HTTP
                                      responses and machine-readable
                                      codes

  Admin                               Serve liveness, readiness, and
                                      read-only runtime statistics

  Telemetry                           Emit bounded, non-blocking logs and
                                      counters
  -----------------------------------------------------------------------

### 2.4 Runtime architecture

The runtime has two distinct layers:

**Immutable configuration snapshot**

Contains listeners, routes, route matching rules, upstream definitions,
timeout policies, limit policies, and request/response policies. A
snapshot is built and validated before it is made active. Each request
captures one `Arc` to the snapshot and uses it for its entire lifetime.

**Stateful runtime components**

Contains connection pools, target health, circuit state when introduced,
rate-limit buckets when introduced, and permit semaphores. These
components are stored in registries and keyed by stable component
identity plus a compatibility fingerprint.

This separation prevents a configuration reload from accidentally
resetting runtime state or mutating the behavior of requests already in
progress.

------------------------------------------------------------------------

## 3. Authoritative request lifecycle

The following order is the implementation contract.

  ------------------------------------------------------------------------
                          Step Operation             Failure behavior
  ---------------------------- --------------------- ---------------------
                             1 Accept connection and 408 or close when
                               acquire connection    over connection limit
                               permit; start
                               client-header         
                               deadline              

                             2 Parse request and     400, 414, 431, or 501
                               validate framing,     
                               header limits, and    
                               request-target size   

                             3 Create request        Internal error if
                               context and capture   context creation
                               one immutable         fails
                               snapshot reference    

                             4 Normalize request     400
                               path                  

                             5 Match route by path,  404 or 405 with
                               then check method;    `Allow`
                               apply the CORS        
                               preflight exception   

                             6 Apply pre-auth        403 or 429
                               policy, cheap IP      
                               limit, and CORS       
                               preflight handling    

                             7 Acquire global        503
                               in-flight permit      

                             8 Authenticate and      401 or 403
                               authorize when        
                               enabled               

                             9 Apply identity-based  429
                               rate limits when      
                               enabled               

                            10 Acquire the selected  503 with
                               upstream's permit     `Retry-After`
                               using its bounded     
                               queue policy          

                            11 Select an eligible    503
                               target                

                            12 Connect, send request 502 or 504
                               headers, and stream   
                               request body          

                            13 Receive upstream      502 or 504
                               response headers      

                            14 Stream response body; Abort connection
                               retain permits until  after headers have
                               completion or         been sent
                               cancellation          

                            15 Record final outcome, Telemetry failure
                               access log, and       must not block
                               counters              request completion
  ------------------------------------------------------------------------

Retries introduced in a later release wrap only target selection,
connection, request-header send, and response-header acquisition. They
do not replay arbitrary streamed request bodies.

All permits are RAII guards and must be released on every exit path,
including task cancellation. Dropping the request future closes the
upstream connection; a connection involved in a cancelled or incomplete
exchange must not be returned to the pool.

### 3.1 Request context

Each request context contains:

-   Generated request ID
-   Start time and deadline state
-   Captured snapshot reference and generation
-   Route ID
-   Peer address
-   Client IP derived from trusted proxy rules
-   Selected upstream and target
-   Request and response byte counters
-   Final outcome classification

Credentials, cookies, authorization values, and sensitive query values
must never be written to logs.

------------------------------------------------------------------------

## 4. Routing and path contract

Routing must be deterministic. Path matching and method matching are
separate operations.

### 4.1 Route structure

Every route has:

-   A stable route ID
-   An explicit list of allowed methods
-   A path match object
-   A referenced upstream ID
-   An optional rewrite policy
-   Optional timeout and limit overrides
-   Optional request and response policies

Every route must declare its methods. There is no implicit all-methods
route. `HEAD` and `OPTIONS` are not implicitly enabled.

### 4.2 Matching rules

-   Match the normalized path first.
-   Evaluate the method only after a path route is identified.
-   Return 404 when no path route matches.
-   Return 405 with an `Allow` header when the path matches but the
    method is not allowed.
-   Prefix matching uses segment boundaries. `/api/users` matches
    `/api/users` and `/api/users/123`, but not `/api/usersX`.
-   A prefix route also matches its bare prefix.
-   Exact routes distinguish `/a` from `/a/`.
-   Prefix routes do not distinguish a trailing slash.
-   No automatic redirects are performed.

### 4.3 Path normalization

The gateway normalizes the path once before matching and forwards that
same normalized path upstream.

-   Resolve `.` and `..` segments.
-   Reject encoded slash `%2F` and encoded backslash `%5C`.
-   Reject NUL bytes and invalid percent encoding.
-   Do not merge repeated slashes by default.
-   Do not decode reserved separators into path separators.
-   Do not allow the matcher and upstream to interpret different path
    strings.

`strip_prefix` defaults to `false`. When enabled, strip the matched
route prefix and then join the remaining path to the target base path
using the documented joining rules.

The path normalizer must have unit, property, integration, and fuzz
tests before the routing behavior is considered supported.

------------------------------------------------------------------------

## 5. HTTP protocol and header contract

### 5.1 Request framing

-   Reject a request containing both `Content-Length` and
    `Transfer-Encoding`.
-   Reject conflicting or duplicate `Content-Length` values.
-   Reject duplicate `Host` headers.
-   Reject NUL bytes and obsolete line folding.
-   Reject unsupported transfer codings.
-   The HTTP library owns outbound framing. The gateway must not blindly
    forward inbound framing headers after changing the message.
-   The gateway removes inbound hop-by-hop headers and headers named by
    the `Connection` header.

### 5.2 Header forwarding

-   By default, rewrite upstream `Host` to the target authority.
-   Support `preserve_host = true` as an explicit route/upstream option.
-   Always generate its own forwarding metadata.
-   Overwrite inbound `Forwarded` and `X-Forwarded-*` values unless the
    immediate peer is in `trusted_proxies`.
-   Append or preserve trusted proxy information only according to the
    documented trusted-proxy policy.
-   Strip identity-style headers that CONNDUIT itself uses for
    downstream identity or authorization decisions.

The standard hop-by-hop header set and all headers nominated by
`Connection` are removed.

### 5.3 Protocol exclusions

-   `CONNECT` and `TRACE` are rejected with 405.
-   Upgrade requests receive 501 with a documented error body. WebSocket
    is not partially supported.
-   Upstream redirects are passed through. The gateway never follows
    redirects.
-   `Expect: 100-continue` is answered only after an upstream connection
    has been established.
-   HTTP/1.1 is the only supported client and upstream protocol in the
    initial releases.

### 5.4 Request IDs

CONNDUIT always generates a request ID. An inbound request ID is honored
only when supplied by a configured trusted proxy. The request ID is
returned in a response header and included in structured logs and error
bodies.

------------------------------------------------------------------------

## 6. Streaming, deadlines, and cancellation

### 6.1 Streaming behavior

Request and response bodies stream in both directions. The gateway does
not buffer a complete body before forwarding it. Each received response
chunk is forwarded without waiting for the complete response.

Backpressure is end to end: a slow client slows upstream reads. This
means a slow client can hold an upstream connection for a long time.
Per-upstream concurrency limits, write-idle deadlines, and later
minimum-throughput protection bound this cost.

### 6.2 Timeout defaults

These are initial defaults and must be validated through tests and
operational measurements. Every value may be overridden per route where
supported.

  ------------------------------------------------------------------------
  Timeout               Meaning                                    Default
  --------------------- --------------------- ----------------------------
  `client_header`       Time to receive                               10 s
                        complete client       
                        request headers       

  `upstream_connect`    Time to establish                              5 s
                        upstream connection   

  `upstream_ttfb`       Time from sending                             60 s
                        request to receiving  
                        upstream response     
                        headers               

  `read_idle`           Maximum gap between                           60 s
                        received body chunks  
                        in either direction   

  `write_idle`          Maximum period                                30 s
                        without progress      
                        writing to a peer     

  `total`               Optional overall                              None
                        request deadline      
  ------------------------------------------------------------------------

`write_idle` must be enforced at the I/O layer. A body-frame-only
timeout is insufficient. The implementation must prove that read and
write idle deadlines behave correctly under partial writes,
backpressure, and cancellation.

### 6.3 Mid-stream failure

After response headers have been sent to the client, the gateway cannot
replace the response with a new JSON error. If the upstream resets, an
idle deadline expires, or a body limit is breached, CONNDUIT aborts the
client connection. The client observes a truncated stream, not a
successful EOF.

The gateway must never inject an error document into an already-started
response body.

### 6.4 Body limits

The default request body cap is 10 MiB.

-   If `Content-Length` is known and exceeds the limit, reject with 413
    before forwarding.
-   For chunked or otherwise streaming bodies, stop forwarding when the
    limit is exceeded, abort the upstream request, and close the client
    connection.
-   Per-route overrides are supported.
-   An explicit unlimited setting may be configured, but must be
    deliberate and documented.

### 6.5 Outcome recording

The final outcome is recorded when the body completes or the exchange is
cancelled, not when response headers arrive. Outcomes distinguish
successful completion, client abort, upstream abort, timeout, capacity
rejection, and gateway failure.

------------------------------------------------------------------------

## 7. Capacity and bulkheads

Every resource that can grow or remain occupied must have a bound.

  -----------------------------------------------------------------------
  Control                             Purpose
  ----------------------------------- -----------------------------------
  `max_connections`                   Maximum accepted client connections

  `max_in_flight`                     Maximum concurrent proxied requests
                                      globally

  `upstream.max_in_flight`            Maximum concurrent requests for one
                                      upstream

  `upstream.queue_wait`               Maximum time waiting for an
                                      upstream permit

  Header byte/count limits            Bound parser and header memory use

  Request body limit                  Bound accepted request body size

  Bounded telemetry queue             Prevent logging/metrics
                                      backpressure from blocking requests
  -----------------------------------------------------------------------

Defaults:

-   Upstream queue wait is zero: fail fast with 503 and `Retry-After`.
-   A small bounded wait may be enabled explicitly.
-   Lowering a limit on reload takes effect as existing permits drain.
-   Raising a limit takes effect immediately.
-   A per-upstream cap isolates one upstream from others, but does not
    isolate individual targets inside a multi-target upstream.
    Per-target limits are deferred to traffic-management work.

`max_connections` must be validated against the operating system
file-descriptor limit. A proxied request can consume at least two
sockets, one client-side and one upstream-side.

The per-upstream permit is acquired only after pre-auth protection,
global capacity checks, and authentication/authorization where enabled.
Unauthenticated traffic must not be able to exhaust a backend's
bulkhead.

------------------------------------------------------------------------

## 8. Upstreams, DNS, pooling, and health

### 8.1 Upstream model

An upstream has a stable ID and one or more target objects. Targets are
objects from the initial schema, even though v0.1 supports exactly one
target per upstream. This avoids a breaking schema change when
multi-target routing is introduced.

A target object can later hold URL, weight, TLS configuration, health
configuration, and target-specific limits. Only fields that work in a
given release are accepted by that release's schema.

### 8.2 v0.1 target behavior

-   One target per upstream.
-   HTTP target URLs.
-   Hostnames are supported and resolved at connect time using the
    system resolver.
-   Multiple targets are rejected by validation with a precise error.
-   No active health checks or load balancing in v0.1.

### 8.3 Connection reuse and stale connections

Some backends close idle keep-alive connections silently. Reusing such a
connection can produce avoidable 502 responses.

-   Default pool idle timeout: 4 seconds per upstream.
-   The timeout is configurable.
-   If a reused connection fails before any response byte arrives, and
    the request body has not been consumed (or the method has no body),
    retry once on a fresh connection.
-   This is the only transparent retry in v0.1.
-   The HTTP client spike must establish what the selected client
    already retries. CONNDUIT must not duplicate or contradict built-in
    behavior.

### 8.4 DNS evolution

v0.1 resolves hostnames at connect time using the system resolver. DNS
TTL policy, multiple A/AAAA records, IPv6 fallback, and defined behavior
for resolution failures and changed records under pooled connections are
v0.2 work.

### 8.5 Health model in v0.2

One state machine exists per target:

`Healthy → Suspect → Ejected → Probing`

Inputs include active probes and passive outcomes such as connection
failures, timeouts, and 5xx rates. If no target is eligible, the default
behavior is fail-closed with 503. An explicit operator-controlled
`panic_mode` may permit fail-open behavior.

------------------------------------------------------------------------

## 9. Configuration contract

### 9.1 Format and compatibility

-   Configuration format: TOML.
-   Unknown fields are rejected.
-   Configuration schema version is explicit.
-   A JSON Schema is generated for editor support.
-   Configuration is parsed and fully validated before activation.
-   Pre-1.0 releases may make breaking configuration changes, but must
    provide release notes and a `connduit config migrate` command when
    migration is practical.
-   After 1.0, version-1 configurations remain supported throughout the
    1.x line.

### 9.2 Initial configuration example

``` toml
version = 1

[[listeners]]
name = "public"
address = "0.0.0.0:8080"
trusted_proxies = []

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "10MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "60s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "127.0.0.1:9901"

[[upstreams]]
id = "users"
max_in_flight = 200
queue_wait = "0s"

[[upstreams.targets]]
url = "http://users:3001"

[[routes]]
id = "users-api"
methods = ["GET", "POST"]
upstream = "users"

[routes.match]
path_type = "prefix"
path = "/api/users"

[routes.rewrite]
strip_prefix = false
```

This example represents the v0.1 supported contract. Later-release
fields must not be accepted before they are implemented.

### 9.3 Validation requirements

Validation must check:

-   Required fields and supported schema version
-   Unknown fields
-   Duplicate listener, route, upstream, and target IDs
-   Route-to-upstream references
-   URL scheme and authority validity
-   Route conflicts and unsupported combinations
-   Method token validity
-   Timeout and limit ranges
-   Listener and admin address conflicts
-   File-descriptor budget
-   Body and header limits
-   Trusted proxy CIDR syntax
-   Target fields supported by the current release

Errors should identify the configuration file, table/field path, and
useful source location where the parser supports it.

------------------------------------------------------------------------

## 10. Snapshot activation and reload

### 10.1 State continuity

Stateful components are keyed by stable ID and a compatibility
fingerprint.

-   Same ID and same fingerprint: reuse the existing component.
-   Same ID but changed fingerprint: create a new component and retire
    the old one after no request references it.
-   A display-name change does not reset runtime state.
-   Changing a stable ID does reset the corresponding state.

The fingerprint includes behaviorally significant properties such as
target URL, TLS/CA settings, and relevant bucket configuration.

### 10.2 Activation sequence

1.  Read configuration.
2.  Parse.
3.  Validate schema and unknown fields.
4.  Validate references, conflicts, URLs, limits, and file-descriptor
    budget.
5.  Build new runtime objects.
6.  Reuse compatible state.
7.  Acquire the update lock.
8.  Verify the active generation has not changed.
9.  Publish the new snapshot atomically.
10. Retire old resources when no request references them.

Any failure before publication leaves the current configuration active.
At process startup, an invalid configuration is fatal; there is no
silent fallback to an older file.

### 10.3 Reload policy

Hot reload in v0.2:

-   Routes
-   Upstream targets
-   Timeouts
-   Policies
-   Per-upstream limits

Restart required:

-   Listener addresses
-   Admin address
-   `max_connections`
-   Worker-thread configuration

Reload triggers are SIGHUP and a local Unix socket command. File
watching is excluded because editors often write files non-atomically.

Long-lived streams can retain old snapshots. The gateway must expose
live generation count and warn when an old generation remains active
beyond a configurable age or count.

------------------------------------------------------------------------

## 11. Error model

All gateway-generated error bodies use JSON with a stable
machine-readable code and request ID. Responses must not reveal stack
traces, secrets, filesystem paths, or internal implementation details.

  -----------------------------------------------------------------------
  Condition                           Response
  ----------------------------------- -----------------------------------
  Invalid request, framing, or path   400

  Client header timeout               408

  No matching route                   404

  Route exists but method is not      405 with `Allow`
  allowed                             

  Request body exceeds limit before   413
  forwarding                          

  Request target too long             414

  Headers too large or too numerous   431

  Unsupported transfer coding or      501
  protocol upgrade                    

  Upstream refused/reset connection,  502
  protocol error, or DNS failure      

  Capacity exhausted, no eligible     503, optionally `Retry-After`
  target, or gateway draining         

  Timeout before response headers,    504
  including connect timeout           

  Gateway internal failure            500

  Failure after response headers were Abort connection
  sent                                
  -----------------------------------------------------------------------

A client disconnect produces no response. It is recorded as a
client-abort outcome.

A 405 response must include the allowed methods. A 503 response includes
`Retry-After` when a meaningful retry delay is known.

------------------------------------------------------------------------

## 12. Security model

### 12.1 Network and target security

-   Private-network targets are legitimate. There is no blanket
    private-IP ban.
-   Optional host and CIDR allowlists provide egress policy.
-   When a CIDR policy is enabled, enforce it against the resolved IP at
    connect time through the connector. Validation-time checks alone are
    insufficient.
-   Never select an upstream from request-controlled host or URL data.
-   Never follow upstream redirects.
-   Verify upstream TLS certificates by default. Any verification bypass
    must be explicit and loudly logged.

### 12.2 HTTP parsing and trust

-   Strict request framing.
-   Reject conflicting `Content-Length` and `Transfer-Encoding`.
-   Reject duplicate `Host`, NUL bytes, and obsolete folding.
-   Trust forwarded metadata only from configured proxies.
-   Strip identity headers that could be spoofed by untrusted clients.
-   Remove hop-by-hop headers before forwarding.

### 12.3 Admin surface

The admin listener is separate from traffic and binds to `127.0.0.1` by
default. Localhost is not treated as an authentication boundary:
containers and shared hosts can expose local services to other
workloads.

The v0.1 admin interface is read-only. Any future mutating admin
operation requires an authentication token or a Unix socket protected by
filesystem permissions. Documentation must warn operators not to publish
the admin port.

### 12.4 Credentials and future authentication

-   API keys, introduced in v0.3, are stored as hashes and compared in
    constant time.
-   JWT support, if added, must use an algorithm allowlist and validate
    issuer, audience, expiry, not-before, and key ID.
-   JWKS retrieval must have timeouts, bounded caching, and
    stale-on-error behavior.
-   Secret values come from environment or file references.
-   Secrets are redacted from logs and diagnostics.

### 12.5 Rate limiting

Rate-limit state must be bounded and support eviction. IPv6 client
identity aggregation uses `/64`. The design must define the key source,
scope, and `Retry-After` behavior before rate limiting is declared
supported.

------------------------------------------------------------------------

## 13. Administration and observability

### 13.1 v0.1 admin endpoints

Separate admin listener, localhost by default:

-   `GET /livez`: process is alive.
-   `GET /readyz`: process can accept and serve traffic; false while
    draining or unable to serve.
-   Read-only JSON runtime statistics.

In containers, operators must explicitly configure the admin bind
address. Documentation must warn against publishing the port.

### 13.2 Initial counters

Track from v0.1:

-   Active connections
-   In-flight requests
-   Requests by route and status class
-   Upstream connection failures
-   Timeouts by type
-   Per-upstream in-flight requests and rejections
-   Request and upstream duration using fixed buckets
-   Live configuration generations
-   Dropped telemetry events

Metric labels are restricted to route ID, upstream ID, and status class.
Never use raw URLs, request IDs, user IDs, or headers as metric labels.

### 13.3 Logging

Use structured JSON logs through a non-blocking writer and bounded
queue. When the queue is full, drop telemetry events and increment a
counter rather than blocking request processing.

Access log fields:

-   Timestamp
-   Request ID
-   Route ID
-   Upstream ID and target
-   Method
-   Normalized path
-   Status
-   Bytes in and out
-   Final outcome
-   Durations
-   Configuration generation

Redact authorization values, cookies, and sensitive query parameters.

Prometheus, OpenTelemetry, authenticated admin APIs, route inspection,
rollback, and diagnostics are later operations milestones.

------------------------------------------------------------------------

## 14. Policy pipeline and extensibility

The policy pipeline is:

`normalize → route → pre-auth protection → CORS preflight → authentication/authorization → identity rate limits → request policy → proxy → response policy`

### 14.1 CORS

A request using `OPTIONS` with `Access-Control-Request-Method` may match
a route by path regardless of that route's ordinary method list, but
only when that route has CORS configured. This is the sole
method-matching exception.

### 14.2 Composition

Built-in policies are compiled per route during snapshot construction
into an ordered list of boxed policy objects with explicit hooks for:

-   Request processing
-   Response headers
-   Body completion

Tower may be used at the HTTP adapter layer if useful. The per-route
runtime chain remains a concrete compiled pipeline unless the
composition spike proves a better approach.

### 14.3 Extensions

Native Rust extensions are trusted code, not a sandbox, and would create
a public semver API. No third-party extension interface is committed
before 1.0. WASM or process isolation is considered only when a
demonstrated use case justifies the complexity.

------------------------------------------------------------------------

## 15. Release scope

### v0.1 --- Working HTTP gateway

-   HTTP/1.1 plaintext listener
-   One listener entry supported
-   Structured routes and deterministic matching
-   Path normalization and rewrite contract
-   Header forwarding and trusted proxy contract
-   Static upstreams; one target per upstream
-   Hostname resolution at connect time
-   Request and response streaming
-   Split timeouts
-   Global and per-upstream in-flight limits
-   Narrow stale-connection recovery; no general retries
-   Error taxonomy and request IDs
-   Structured non-blocking logs
-   Initial counters
-   Separate localhost admin listener with liveness/readiness
-   Configuration validation with useful error locations
-   `connduit validate`
-   Graceful shutdown and bounded draining
-   Mock upstream harness
-   Docker image and GitHub release binaries
-   npm developer-channel release after the binary release path works

**v0.1 promise:** Route configured HTTP requests to configured backends
while preserving documented streaming and HTTP behavior.

### v0.2 --- Safe to expose

-   HTTPS listener with bring-your-own certificates
-   Upstream HTTPS, custom CA bundle, and optional client certificate
-   ALPN advertises HTTP/1.1 only
-   DNS re-resolution policy, multiple targets, and round-robin
-   One health state machine per target using active and passive signals
-   Safe reload through SIGHUP and local Unix socket
-   Runtime state continuity across compatible reloads
-   Slow-client minimum-throughput protection
-   Old-generation monitoring

ACME is out of scope. Documentation may describe placing a dedicated TLS
terminator in front of CONNDUIT.

### v0.3 --- Access control

-   API keys and route access policies
-   Pre-auth IP and post-auth identity rate limiting
-   CORS
-   Environment and file secret references
-   Audit events
-   Windows support, including shutdown semantics

### v0.4 --- Traffic management

-   Power-of-two-choices least-in-flight target selection
-   Optional target weights
-   Retry rules with retry budgets
-   Outlier ejection and circuit limits
-   Route-level traffic policy
-   Per-target capacity limits

### v0.5 --- Operations

-   Prometheus endpoint
-   OpenTelemetry
-   Authenticated admin API
-   Route and upstream inspection
-   Configuration generation history and rollback
-   Diagnostics

### v0.6 --- Hardening and release candidate

-   Load, stress, and soak tests
-   Extended fuzzing
-   Security and dependency review
-   Configuration migration tests
-   Build provenance and checksums
-   Compatibility matrix
-   Complete operational documentation

### v1.0 --- Stable

Ship only behavior that is implemented, tested, documented, and
operationally understood. All non-goals remain out of scope unless
explicitly promoted through a new design decision.

------------------------------------------------------------------------

## 16. Distribution and packaging

### 16.1 Distribution priorities

  Channel                   Role
  ------------------------- -------------------------------------
  GitHub release binaries   Primary direct installation channel
  Container image           Primary server deployment channel
  npm                       Developer convenience channel

### 16.2 Rust and npm responsibilities

Rust is the gateway engine. The npm package is a thin launcher, not a
JavaScript reimplementation of the gateway.

The root npm package is `connduit`. Platform packages are optional
dependencies, for example:

-   `@connduit/linux-x64-gnu`
-   `@connduit/linux-arm64-gnu`
-   `@connduit/linux-x64-musl`
-   `@connduit/darwin-arm64`

The exact package naming and install behavior must be proven by the
packaging spike before publication.

The JavaScript shim:

-   Locates the platform binary.
-   Supports `CONNDUIT_BINARY` as an explicit override.
-   Spawns the Rust binary with inherited standard streams.
-   Forwards SIGINT, SIGTERM, and SIGHUP.
-   Returns the binary's exit code.
-   Checks that binary and package versions match.
-   Reports a clear unsupported-platform error.

Do not download binaries from a `postinstall` script. Installation must
work with `--ignore-scripts` and package managers that block install
scripts. Node remains resident while the Rust child runs; document the
extra memory cost.

### 16.3 Initial platform matrix

v0.1 Tier 1:

-   Linux x64 GNU
-   Linux ARM64 GNU
-   Linux x64 musl
-   macOS ARM64

Windows and macOS x64 follow in v0.3 or earlier only if demand and CI
support justify it.

### 16.4 Release security

-   Build and publish through CI.
-   Use npm trusted publishing/provenance where supported.
-   Enforce two-factor authentication.
-   Publish root and platform packages in lockstep.
-   Attach checksums and build provenance to GitHub releases.
-   Published package versions are immutable.
-   Pre-1.0 releases use the `next` dist-tag.
-   A checksum stored beside a binary in the same package is not an
    independent trust mechanism.

Every release includes README, license, issue tracker, SECURITY.md,
package files allowlist, `npm pack --dry-run` inspection, and
clean-environment install tests for each supported platform.

The TLS crypto-provider choice must cross-compile for every Tier 1
target before v0.1 packaging is considered complete.

------------------------------------------------------------------------

## 17. Testing and performance evidence

### 17.1 Mock upstream harness

Build the mock upstream early. It must support:

-   Normal responses
-   Delayed response headers
-   Never-responding requests
-   Slow chunked bodies
-   SSE streams
-   Connection refused
-   Reset before response headers
-   Reset during response body
-   Silent idle keep-alive close
-   Large request and response bodies
-   Malformed and unusual headers

### 17.2 Required test areas

  -----------------------------------------------------------------------
  Area                                Required coverage
  ----------------------------------- -----------------------------------
  Routing and paths                   Precedence, conflicts, method
                                      mismatch, CORS preflight, encoded
                                      separators, dot segments, repeated
                                      slashes, invalid encoding

  Headers                             Hop-by-hop removal, Host policy,
                                      forwarded-header spoofing, framing
                                      conflicts

  Streaming                           Large bodies, chunked bodies, SSE,
                                      client disconnect during
                                      upload/download, mid-stream reset

  Timeouts                            Every timeout, including I/O-level
                                      write-idle

  Capacity                            Global/per-upstream caps,
                                      slow-backend isolation,
                                      cancellation at every lifecycle
                                      step, no permit leaks

  Connection reuse                    Idle backend close and the single
                                      permitted transparent retry

  Configuration                       Invalid syntax, unknown fields, bad
                                      references, failed reload,
                                      concurrent reloads

  Runtime state                       State preserved across compatible
                                      reload; reset on fingerprint change

  Shutdown                            Stop accepting, drain, deadline
                                      abort, repeated start/stop

  Security                            Framing, connect-time egress
                                      policy, secret redaction

  Packaging                           Clean npm install, platform binary
                                      selection, signals, exit codes,
                                      version check
  -----------------------------------------------------------------------

Fuzz the path normalizer and configuration parser from the early
implementation phase, not only during hardening. Use property tests for
routing precedence. Evaluate Loom for snapshot publication and
concurrency-sensitive state.

### 17.3 Performance methodology

Compare:

1.  Direct backend
2.  CONNDUIT
3.  An established baseline proxy such as NGINX or Envoy

Run the load generator, gateway, and backend on separate cores or
otherwise isolate their resource use. Use a fixed-rate load mode that
avoids coordinated omission.

Record:

-   p50, p95, and p99 latency
-   Throughput
-   CPU usage
-   Peak RSS
-   Error rate
-   Binary size
-   Idle RSS
-   Memory per connection

Track regressions from v0.1. Do not publish performance claims without
reproducible measurements and test environment details.

### 17.4 Developer experience measures

Track:

-   Time from clean install to first successful proxied request.
-   Quality and precision of configuration validation errors.

------------------------------------------------------------------------

## 18. Implementation milestones

  -----------------------------------------------------------------------
  Milestone               Deliverable             Target
  ----------------------- ----------------------- -----------------------
  M00                     Confirm design          Before implementation
                          defaults; run technical freeze
                          spikes S1--S7           

  M01                     CI, lint, tests,        v0.1
                          `lib.rs` foundation,    
                          thin CLI                

  M02                     Mock upstream harness   v0.1
                          and HTTP listener       

  M03                     Config parser,          v0.1
                          validator, router, path 
                          normalizer, fuzz        
                          targets                 

  M04                     Reverse proxy, header   v0.1
                          contract, first         
                          end-to-end streamed     
                          request                 

  M05                     Timeouts, caps,         v0.1
                          bulkheads,              
                          cancellation,           
                          stale-connection        
                          behavior                

  M06                     Error model, graceful   v0.1
                          shutdown, counters,     
                          admin listener, logging 

  M07                     Docker, release         v0.1 release
                          binaries, npm channel,  
                          documentation, support  
                          matrix                  

  M08                     Listener TLS, upstream  v0.2
                          TLS, DNS policy         

  M09                     State registry, safe    v0.2
                          reload, generation      
                          monitoring              

  M10                     Health state machine,   v0.2 release
                          multiple targets,       
                          slow-client protection  

  M11+                    Access control, traffic v0.3--v0.6
                          management, operations, 
                          hardening               
  -----------------------------------------------------------------------

Each milestone must end with demonstrable behavior, tests, and
documentation. If M00 takes longer than expected, build a deliberately
small end-to-end streaming proxy in parallel. Working code should settle
questions that documents cannot.

------------------------------------------------------------------------

## 19. Technical spikes and architecture decisions

Run these time-boxed spikes before freezing the relevant implementation
choices.

  -----------------------------------------------------------------------
  Spike                   Question                Exit criterion
  ----------------------- ----------------------- -----------------------
  S1                      HTTP client pooling,    Written behavior table
                          per-host limits, stale  and passing tests
                          reuse, cancellation     

  S2                      I/O-level read-idle and Working wrapper with no
                          write-idle enforcement  unacceptable throughput
                                                  regression

  S3                      Policy composition and  Chosen design handles
                          router choice           precedence and boxed
                                                  hooks

  S4                      TOML versus YAML        Parser decision
                          error-span quality      recorded; TOML remains
                                                  default unless evidence
                                                  overturns it

  S5                      Semaphore resize and    Limit changes and
                          permit behavior under   permit release
                          cancellation            semantics proven

  S6                      TLS provider and        CI builds all Tier 1
                          cross-compilation       targets

  S7                      npm shim signals, exit  Packaging test matrix
                          codes,                  passes
                          `--ignore-scripts`, and 
                          pnpm                    
  -----------------------------------------------------------------------

### 19.1 Architecture decisions to record

Record these as short ADRs when the corresponding implementation begins:

1.  Request lifecycle, body ownership, and streaming
2.  Routing and path normalization
3.  HTTP headers and trusted proxy behavior
4.  Immutable snapshots and stateful runtime components
5.  Timeouts, errors, and capacity controls
6.  Binary and npm distribution

Do not create speculative ADRs for features that are not yet being
implemented.

------------------------------------------------------------------------

## 20. Final owner decisions and project policy

The technical baseline is defined above. The following owner-level
choices are not safely inferable from the engineering plan and must be
confirmed before public release.

  -----------------------------------------------------------------------
  Decision                Recommended baseline    Status
  ----------------------- ----------------------- -----------------------
  Product name            CONNDUIT, spelled with  Owner confirmation;
                          double `n`              check
                                                  npm/trademark/search
                                                  confusion before public
                                                  launch

  npm package             `connduit`              Selected working
                                                  package identity;
                                                  verify registry
                                                  availability before
                                                  publish

  License                 MIT if the owner wants  Requires owner
                          permissive open source; confirmation
                          otherwise choose before 
                          first public release    

  Contribution policy     Public issues and pull  Recommended
                          requests with a         
                          maintainer review       
                          requirement             

  ACME                    Out of scope through    Baseline decision
                          v1.0; use               
                          bring-your-own          
                          certificates or an      
                          external TLS terminator 

  Windows                 Target v0.3, not v0.1   Baseline decision

  Audience                Developers operating    Recommended positioning
                          HTTP services,          
                          including Node and AI   
                          application developers  

  Differentiation         Installation            Product commitment
                          experience,             
                          configuration           
                          diagnostics,            
                          predictable streaming   
                          and operational         
                          behavior                

  Calendar                Do not promise dates    Requires owner input
                          until effort and        
                          contributor capacity    
                          are known               
  -----------------------------------------------------------------------

No license should be declared in package metadata or release artifacts
until the owner confirms it. No public npm package should be published
until the package name, license, binary installation path, and
clean-install matrix have been verified.

------------------------------------------------------------------------

## 21. Definition of done

A feature is complete only when all of the following are true:

-   Its behavior and edge cases are defined.
-   Configuration is validated before activation.
-   Failure behavior is documented.
-   Resource use is bounded.
-   Unit and integration tests pass.
-   Security review is proportional to the feature's risk.
-   Compatibility and migration implications are documented.
-   Operational limits are understood.
-   Documentation matches the behavior demonstrated by tests.

Use these support states consistently:

1.  **Planned** --- designed but not implemented.
2.  **Implemented** --- code exists, but support is not yet established.
3.  **Tested** --- automated tests cover the documented behavior.
4.  **Supported** --- tested, documented, operationally understood, and
    included in the support matrix.

A roadmap item must never be described as an existing capability.

------------------------------------------------------------------------

## 22. Immediate execution order

Start implementation in this order:

1.  Confirm the owner decisions in section 20, especially the license
    and public naming.
2.  Create the Rust project with `lib.rs`, a thin `main.rs`, CI,
    formatting, linting, and test commands.
3.  Run S1 and S2 first because HTTP client behavior and I/O deadlines
    affect the proxy's core correctness.
4.  Build the mock upstream harness.
5.  Implement the smallest vertical slice: accept one HTTP request,
    match one route, connect to one upstream, stream the response, and
    return it to the client.
6.  Add path normalization, strict framing, and header behavior.
7.  Add timeouts, capacity permits, cancellation, and final outcome
    recording.
8.  Add errors, logs, counters, health endpoints, and graceful shutdown.
9.  Prove release binaries and the npm launcher in clean environments.
10. Release v0.1 only when its promise is fully demonstrated.

**The first engineering goal is not a large feature set. It is one
correct, observable, bounded, end-to-end streaming request.**

------------------------------------------------------------------------

*This document defines the intended design and release contract. It does
not claim that any listed capability has already been implemented.*
