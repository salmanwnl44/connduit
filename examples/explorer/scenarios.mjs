// Every connduit feature, as something that can be run and checked.
//
// A scenario says what it shows, which configuration enables it, and how to
// try it. Running one sends real requests to the gateway and returns what was
// sent, what came back, and a list of checks. The page (page.html) and the
// command-line check (check.mjs) both run scenarios from this list.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import tls from "node:tls";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const CRLF = "\r\n";

/** The explored gateway (TLS, trusts nobody) and the one serving the page. */
export const EDGE = { secure: true, host: "localhost", port: 8446, admin: "http://127.0.0.1:9932" };
export const SITE = { secure: false, host: "127.0.0.1", port: 8088, admin: "http://127.0.0.1:9931" };

// --- clients ---------------------------------------------------------------

/** One request with Node's HTTP client. Never rejects. */
function call(ctx, target, { method = "GET", path, headers = {}, body, chunked = false, timeoutMs = 15000 }) {
  return new Promise((resolve) => {
    const started = performance.now();
    const result = { status: 0, headers: {}, text: "", bytes: 0, arrivals: [], error: null, ms: 0 };
    let settled = false;
    const finish = (error = null) => {
      if (settled) return;
      settled = true;
      result.error = error;
      result.ms = Math.round(performance.now() - started);
      resolve(result);
    };
    const sendHeaders = body === undefined || chunked ? headers : { "content-length": body.length, ...headers };
    result.sent = [`${method} ${path} HTTP/1.1`, `Host: ${target.host}:${target.port}`, ...Object.entries(sendHeaders).map(([name, value]) => `${name}: ${value}`)].join("\n") + (body === undefined ? "" : `\n\n(${body.length} bytes of body)`);
    const options = { host: target.host, port: target.port, method, path, headers: sendHeaders, agent: false };
    if (target.secure) options.ca = ctx.ca;
    const request = (target.secure ? https : http).request(options, (response) => {
      result.status = response.statusCode;
      result.headers = response.headers;
      response.on("data", (chunk) => {
        result.arrivals.push(Math.round(performance.now() - started));
        result.bytes += chunk.length;
        if (result.text.length < 8192) result.text += chunk.toString("latin1");
      });
      response.on("end", () => finish());
      response.on("error", (error) => finish(error.code ?? String(error)));
      response.on("aborted", () => finish("the connection was cut"));
    });
    request.setTimeout(timeoutMs, () => request.destroy(new Error("client timeout")));
    request.on("error", (error) => {
      if (result.status === 0) finish(error.code ?? error.message);
    });
    request.end(body);
  });
}

/** Raw bytes on a socket: `steps` are strings, or `[delayMs, string]` pairs. */
function raw(ctx, target, steps, { timeoutMs = 6000, tlsOptions = {}, plain = false } = {}) {
  return new Promise((resolve) => {
    const started = performance.now();
    let text = "";
    let settled = false;
    let details = {};
    const finish = (error = null) => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve({ text, status: Number(text.match(/^HTTP\/1\.[01] (\d{3})/)?.[1] ?? 0), error, ms: Math.round(performance.now() - started), ...details });
    };
    const begin = async () => {
      details = { alpn: socket.alpnProtocol ?? null, tlsVersion: socket.getProtocol?.() ?? null };
      for (const step of steps) {
        const [delay, data] = Array.isArray(step) ? step : [0, step];
        if (delay > 0) await sleep(delay);
        if (settled || socket.destroyed) return;
        socket.write(Buffer.from(data, "latin1"));
      }
    };
    const socket = target.secure && !plain
      ? tls.connect({ host: target.host, port: target.port, ca: ctx.ca, servername: "localhost", ...tlsOptions }, begin)
      : net.connect({ host: target.host, port: target.port }, begin);
    socket.on("data", (chunk) => (text += chunk.toString("latin1")));
    socket.on("close", () => finish());
    socket.on("error", (error) => finish(error.code ?? String(error)));
    socket.setTimeout(timeoutMs, () => finish("still open"));
  });
}

const head = (lines) => `${lines.join(CRLF)}${CRLF}${CRLF}`;
const HOST = "Host: localhost";
const shown = (bytes) => bytes.replaceAll(CRLF, "\n").trimEnd();

/** What the client received, in a form a person can read. */
function received(response) {
  if (response.error && response.status === 0) return `no response: ${response.error}`;
  const names = ["content-type", "content-length", "allow", "retry-after", "location", "x-request-id", "via", "x-backend"];
  const lines = [`HTTP/1.1 ${response.status}`, ...names.filter((name) => response.headers[name] !== undefined).map((name) => `${name}: ${response.headers[name]}`)];
  const body = response.text.length > 600 ? `${response.text.slice(0, 600)}…` : response.text;
  return `${lines.join("\n")}\n\n${body}${response.error ? `\n\n(${response.error})` : ""}`;
}
const rawReceived = (response) => (response.text === "" ? `no response; the connection ${response.error === "still open" ? "stayed open" : "was closed"} after ${response.ms} ms` : response.text.replaceAll(CRLF, "\n").slice(0, 900));
const parse = (text) => {
  try {
    return JSON.parse(text);
  } catch {
    return {};
  }
};

/** A scenario that is one ordinary request. */
function simple(request, checks, target = EDGE) {
  return async (ctx) => {
    const response = await call(ctx, target, request);
    return { sent: response.sent, received: received(response), requestId: response.headers["x-request-id"], checks: checks(response, parse(response.text)) };
  };
}
/** A scenario that is bytes on a socket. */
function bytes(steps, checks, options) {
  return async (ctx) => {
    const response = await raw(ctx, EDGE, steps, options);
    const sent = steps.map((step) => (Array.isArray(step) ? `(after ${step[0]} ms)\n${shown(step[1])}` : shown(step))).join("\n");
    return { sent, received: rawReceived(response), requestId: response.text.match(/x-request-id: (\S+)/)?.[1], checks: checks(response) };
  };
}

const stats = async (target) => (await fetch(`${target.admin}/stats`)).json();

// --- the catalogue ---------------------------------------------------------

export const SCENARIOS = [
  // Routing
  {
    id: "route-prefix", group: "Routing", title: "Prefix route",
    what: "A request whose path begins with /api goes to the echo service, which answers with what it received.",
    config: '[[routes]]\nid = "api"\nmethods = ["GET", "HEAD", "POST"]\nupstream = "echo"\n[routes.match]\npath_type = "prefix"\npath = "/api"',
    run: simple({ path: "/api/orders/7?expand=items" }, (r, body) => [
      ["the gateway answers 200", r.status === 200, r.status],
      ["the echo service received the same path and query", body.url === "/api/orders/7?expand=items", body.url],
    ]),
  },
  {
    id: "route-boundary", group: "Routing", title: "Prefixes stop at a segment boundary",
    what: "/api matches /api and /api/…, but not /apiary: a prefix is whole path segments.",
    config: 'path_type = "prefix"\npath = "/api"',
    run: simple({ path: "/apiary" }, (r, body) => [
      ["/apiary is not routed to /api", r.status === 404 && body.error?.code === "route_not_found", `${r.status} ${r.text.slice(0, 80)}`],
    ]),
  },
  {
    id: "route-exact", group: "Routing", title: "Exact route",
    what: "/status matches only /status. /status/more is a different path and has no route.",
    config: '[[routes]]\nid = "status"\n[routes.match]\npath_type = "exact"\npath = "/status"',
    run: async (ctx) => {
      const exact = await call(ctx, EDGE, { path: "/status" });
      const longer = await call(ctx, EDGE, { path: "/status/more" });
      return {
        sent: `${exact.sent}\n\nthen\n\n${longer.sent}`, received: `${received(exact)}\n\nthen\n\n${received(longer)}`, requestId: exact.headers["x-request-id"],
        checks: [["/status is 200", exact.status === 200, exact.status], ["/status/more is 404", longer.status === 404, longer.status]],
      };
    },
  },
  {
    id: "route-404", group: "Routing", title: "No route: 404 from the gateway",
    what: "There is no catch-all. A path no route matches is answered by the gateway itself, with a JSON error and a request ID.",
    config: "# no route for /nowhere",
    run: simple({ path: "/nowhere" }, (r, body) => [
      ["status 404", r.status === 404, r.status],
      ["the error names the request", body.error?.code === "route_not_found" && body.error?.request_id === r.headers["x-request-id"], r.text.slice(0, 120)],
    ]),
  },
  {
    id: "route-405", group: "Routing", title: "Wrong method: 405 with Allow",
    what: "The path is matched first, then the method. /status allows only GET, so DELETE is refused and the answer lists what is allowed.",
    config: '[[routes]]\nid = "status"\nmethods = ["GET"]',
    run: simple({ method: "DELETE", path: "/status" }, (r) => [
      ["status 405", r.status === 405, r.status],
      ["Allow lists GET", r.headers.allow === "GET", r.headers.allow],
    ]),
  },
  {
    id: "route-strip", group: "Routing", title: "strip_prefix",
    what: "/old/api/ping is routed by its /old prefix, and the prefix is removed before the request is forwarded. The query is kept.",
    config: '[[routes]]\nid = "legacy"\n[routes.match]\npath_type = "prefix"\npath = "/old"\n[routes.rewrite]\nstrip_prefix = true',
    run: simple({ path: "/old/api/ping?x=1" }, (r, body) => [
      ["the service received /api/ping?x=1", body.url === "/api/ping?x=1", body.url],
    ]),
  },
  {
    id: "route-normalise", group: "Routing", title: "Paths are normalised before routing",
    what: "Dot segments, encoded or not, are resolved first; the result is what gets matched and forwarded. So /api/%2e%2e/status is the /status route, not the /api route.",
    config: "# always on",
    run: async (ctx) => {
      const response = await call(ctx, EDGE, { path: "/api/%2e%2e/status" });
      const event = await ctx.eventFor(response.headers["x-request-id"]);
      return {
        sent: response.sent, received: received(response), requestId: response.headers["x-request-id"],
        checks: [["routed as /status", event?.route_id === "status", `route ${event?.route_id}`], ["the service received /status", parse(response.text).url === "/status", parse(response.text).url]],
      };
    },
  },
  {
    id: "route-encoded-slash", group: "Routing", title: "Encoded slashes are refused",
    what: "%2F in a path means different things to different servers, so the gateway refuses it rather than guess.",
    config: "# always on",
    run: simple({ path: "/api/a%2Fb" }, (r) => [["status 400", r.status === 400, r.status]]),
  },

  // Headers
  {
    id: "header-forwarded", group: "Headers", title: "Forwarding headers are written by the gateway",
    what: "This gateway trusts no proxy, so what a client says about its own address is replaced with what the gateway saw. X-Forwarded-Proto says https because this listener uses TLS.",
    config: '[[listeners]]\ntrusted_proxies = []',
    run: simple({ path: "/api/whoami", headers: { "x-forwarded-for": "203.0.113.9", "x-forwarded-proto": "http", "x-forwarded-host": "spoofed.example" } }, (r, body) => [
      ["X-Forwarded-For is the real peer", body.headers?.["x-forwarded-for"] === "127.0.0.1", body.headers?.["x-forwarded-for"]],
      ["X-Forwarded-Proto is https", body.headers?.["x-forwarded-proto"] === "https", body.headers?.["x-forwarded-proto"]],
      ["X-Forwarded-Host is the Host the client used", body.headers?.["x-forwarded-host"] === "localhost:8446", body.headers?.["x-forwarded-host"]],
    ]),
  },
  {
    id: "header-request-id", group: "Headers", title: "Every request gets a request ID",
    what: "The gateway makes an ID, sends it to the service, returns it to the client, and writes it in the log. An ID supplied by an untrusted client is not used.",
    config: "# always on",
    run: async (ctx) => {
      const response = await call(ctx, EDGE, { path: "/api/whoami", headers: { "x-request-id": "chosen-by-the-client" } });
      const id = response.headers["x-request-id"];
      const event = await ctx.eventFor(id);
      return {
        sent: response.sent, received: received(response), requestId: id,
        checks: [
          ["the client's ID was not used", typeof id === "string" && id !== "chosen-by-the-client", id],
          ["the service received the same ID", parse(response.text).headers?.["x-request-id"] === id, parse(response.text).headers?.["x-request-id"]],
          ["the log line has the same ID", event?.request_id === id, event?.request_id],
        ],
      };
    },
  },
  {
    id: "header-trusted", group: "Headers", title: "A trusted proxy is believed",
    what: "The gateway that serves this page trusts 127.0.0.1. From there, X-Forwarded-For is extended instead of replaced, and the proxy's request ID and scheme are kept.",
    config: '# connduit.site.toml\n[[listeners]]\ntrusted_proxies = ["127.0.0.1/32"]',
    run: simple({ path: "/api/whoami", headers: { "x-forwarded-for": "198.51.100.7", "x-forwarded-proto": "https", "x-request-id": "lb-42" } }, (r, body) => [
      ["X-Forwarded-For is extended", body.headers?.["x-forwarded-for"] === "198.51.100.7, 127.0.0.1", body.headers?.["x-forwarded-for"]],
      ["the proxy's scheme is kept", body.headers?.["x-forwarded-proto"] === "https", body.headers?.["x-forwarded-proto"]],
      ["the proxy's request ID is kept", r.headers["x-request-id"] === "lb-42", r.headers["x-request-id"]],
    ], SITE),
  },
  {
    id: "header-hop", group: "Headers", title: "Hop-by-hop headers stop at the gateway",
    what: "Headers that describe one connection are not passed to the next, in either direction. A header the client names in Connection is removed too. Everything else, including Authorization, passes through.",
    config: "# always on",
    run: async (ctx) => {
      const request = await call(ctx, EDGE, { path: "/api/whoami", headers: { connection: "x-internal-hint", "x-internal-hint": "1", "x-app": "kept", authorization: "Bearer demo" } });
      const response = await call(ctx, EDGE, { path: "/api/hop" });
      const seen = parse(request.text).headers ?? {};
      return {
        sent: `${request.sent}\n\nthen\n\n${response.sent}`, received: `${received(request)}\n\nthen\n\n${received(response)}`, requestId: request.headers["x-request-id"],
        checks: [
          ["the header named in Connection was removed", seen["x-internal-hint"] === undefined, seen["x-internal-hint"]],
          ["other request headers passed", seen["x-app"] === "kept" && seen.authorization === "Bearer demo", JSON.stringify(seen)],
          ["the service's Proxy-Authenticate did not reach the client", response.headers["proxy-authenticate"] === undefined, response.headers["proxy-authenticate"]],
          ["the service's own header did", response.headers["x-backend"] === "echo", response.headers["x-backend"]],
        ],
      };
    },
  },
  {
    id: "header-host", group: "Headers", title: "Host: rewritten, or preserved",
    what: "By default the service sees its own address as Host. The partner upstream sets preserve_host, so it sees the Host the client used.",
    config: '[[upstreams]]\nid = "secure"\npreserve_host = true',
    run: async (ctx) => {
      const rewritten = await call(ctx, EDGE, { path: "/api/whoami" });
      const preserved = await call(ctx, EDGE, { path: "/partner/whoami" });
      return {
        sent: `${rewritten.sent}\n\nthen\n\n${preserved.sent}`, received: `${received(rewritten)}\n\nthen\n\n${received(preserved)}`, requestId: preserved.headers["x-request-id"],
        checks: [
          ["echo sees its own address", parse(rewritten.text).headers?.host === "127.0.0.1:6002", parse(rewritten.text).headers?.host],
          ["the partner sees the client's Host", parse(preserved.text).host === "localhost:8446", parse(preserved.text).host],
        ],
      };
    },
  },
  {
    id: "pass-through", group: "Headers", title: "The service's answers pass through unchanged",
    what: "A redirect is relayed, not followed, and the service's own error status reaches the client as it is.",
    config: "# always on",
    run: async (ctx) => {
      const redirect = await call(ctx, EDGE, { path: "/api/redirect" });
      const teapot = await call(ctx, EDGE, { path: "/api/teapot" });
      return {
        sent: `${redirect.sent}\n\nthen\n\n${teapot.sent}`, received: `${received(redirect)}\n\nthen\n\n${received(teapot)}`, requestId: redirect.headers["x-request-id"],
        checks: [
          ["the 307 and its Location are relayed", redirect.status === 307 && redirect.headers.location === "https://elsewhere.example/next", `${redirect.status} ${redirect.headers.location}`],
          ["the service's 418 is relayed", teapot.status === 418, teapot.status],
        ],
      };
    },
  },

  // TLS
  {
    id: "tls-listener", group: "TLS", title: "TLS on the listener",
    what: "The gateway serves its own certificate. TLS 1.3 is negotiated, and HTTP/1.1 is chosen even when the client also offers HTTP/2.",
    config: '[listeners.tls]\ncertificate = "certs/edge.pem"\nprivate_key = "certs/edge.key"',
    run: bytes([head(["GET /status HTTP/1.1", HOST, "Connection: close"])], (r) => [
      ["the request is answered over TLS", r.status === 200, r.status],
      ["TLS 1.3", r.tlsVersion === "TLSv1.3", r.tlsVersion],
      ["ALPN chose http/1.1", r.alpn === "http/1.1", r.alpn],
    ], { tlsOptions: { ALPNProtocols: ["h2", "http/1.1"] } }),
  },
  {
    id: "tls-old", group: "TLS", title: "Old TLS versions are refused",
    what: "TLS 1.2 and 1.3 are accepted. A client that can only speak TLS 1.1 does not get a connection.",
    config: "# always on",
    run: async (ctx) => {
      const request = head(["GET /status HTTP/1.1", HOST, "Connection: close"]);
      const v12 = await raw(ctx, EDGE, [request], { tlsOptions: { maxVersion: "TLSv1.2" } });
      const v11 = await raw(ctx, EDGE, [request], { tlsOptions: { minVersion: "TLSv1.1", maxVersion: "TLSv1.1" } });
      return {
        sent: "the same GET /status, once with TLS 1.2 and once with TLS 1.1", received: `TLS 1.2: ${v12.status || v12.error}\nTLS 1.1: ${v11.status || v11.error}`, requestId: undefined,
        checks: [["TLS 1.2 is accepted", v12.status === 200, v12.error], ["TLS 1.1 is refused", v11.status === 0 && v11.error !== null, v11.status]],
      };
    },
  },
  {
    id: "tls-upstream", group: "TLS", title: "TLS to an upstream, verified",
    what: "The partner service is https with a certificate from a private CA. ca_file tells the gateway which CA to accept for that upstream.",
    config: '[[upstreams]]\nid = "secure"\n[[upstreams.targets]]\nurl = "https://localhost:6004"\nca_file = "certs/ca.pem"',
    run: simple({ path: "/partner/list" }, (r, body) => [["the https upstream answered", r.status === 200 && body.service === "secure", `${r.status} ${r.text.slice(0, 80)}`]]),
  },
  {
    id: "tls-unverified", group: "TLS", title: "An upstream that cannot be verified is not used",
    what: "The same service without ca_file: its certificate is not from a public CA, so the gateway refuses to talk to it. Verification cannot be switched off.",
    config: '[[upstreams]]\nid = "secure-unverified"\n[[upstreams.targets]]\nurl = "https://localhost:6004"\n# no ca_file',
    run: simple({ path: "/unverified/list" }, (r) => [["status 502", r.status === 502, r.status]]),
  },

  // Limits
  {
    id: "limit-header-bytes", group: "Limits", title: "max_header_bytes",
    what: "A request head larger than 16 KiB is refused with 431.",
    config: "[limits]\nmax_header_bytes = 16384",
    run: bytes([head(["GET /status HTTP/1.1", HOST, `X-Big: ${"a".repeat(20000)}`])], (r) => [["status 431", r.status === 431, r.status || r.error]]),
  },
  {
    id: "limit-header-count", group: "Limits", title: "max_header_count",
    what: "More than 64 headers is refused with 431.",
    config: "[limits]\nmax_header_count = 64",
    run: bytes([head(["GET /status HTTP/1.1", HOST, ...Array.from({ length: 80 }, (_, index) => `X-H${index}: 1`)])], (r) => [["status 431", r.status === 431, r.status || r.error]]),
  },
  {
    id: "limit-body", group: "Limits", title: "max_request_body",
    what: "An upload over 1 MiB is refused with 413: at once when its length is declared, and when the limit is crossed when it is not.",
    config: '[limits]\nmax_request_body = "1MiB"',
    run: async (ctx) => {
      const big = Buffer.alloc(2 * 1024 * 1024, 1);
      const declared = await call(ctx, EDGE, { method: "POST", path: "/api/upload", body: big });
      const streamed = await call(ctx, EDGE, { method: "POST", path: "/api/upload", body: big, chunked: true });
      const small = Buffer.alloc(512 * 1024, 2);
      const fits = await call(ctx, EDGE, { method: "POST", path: "/api/upload", body: small });
      return {
        sent: `${declared.sent}\n\nthen the same without a declared length\n\nthen 512 KiB`, received: `${received(declared)}\n\nthen\n\n${received(streamed)}\n\nthen\n\n${received(fits)}`, requestId: declared.headers["x-request-id"],
        checks: [
          ["2 MiB with a declared length is 413", declared.status === 413, declared.status || declared.error],
          ["2 MiB without one is 413", streamed.status === 413, streamed.status || streamed.error],
          ["512 KiB arrives intact", parse(fits.text).sha256 === createHash("sha256").update(small).digest("hex"), fits.status],
        ],
      };
    },
  },
  {
    id: "limit-upstream", group: "Limits", title: "Per-upstream max_in_flight and queue_wait",
    what: "A report takes 600 ms and two may run at once. Six arrive together: two run, and the other four wait 100 ms for a slot, do not get one, and are told 503 with Retry-After.",
    config: '[[upstreams]]\nid = "reports"\nmax_in_flight = 2\nqueue_wait = "100ms"',
    run: async (ctx) => {
      ctx.reportsPeak();
      const all = await Promise.all(Array.from({ length: 6 }, () => call(ctx, EDGE, { path: "/reports/monthly" })));
      const served = all.filter((r) => r.status === 200);
      const refused = all.filter((r) => r.status === 503);
      const peak = ctx.reportsPeak();
      return {
        sent: `6 × at the same moment:\n${all[0].sent}`, received: all.map((r) => `${r.status}${r.headers["retry-after"] ? ` retry-after: ${r.headers["retry-after"]}` : ""} after ${r.ms} ms`).join("\n"), requestId: refused[0]?.headers["x-request-id"],
        checks: [
          ["two were served", served.length === 2, served.length],
          ["four got 503 with Retry-After", refused.length === 4 && refused.every((r) => r.headers["retry-after"] !== undefined), refused.length],
          ["the refusals came after the queue wait, not after the report", refused.every((r) => r.ms < 500), Math.max(0, ...refused.map((r) => r.ms))],
          ["the service never ran more than two", peak === 2, peak],
        ],
      };
    },
  },
  {
    id: "limit-connections", group: "Limits", title: "max_connections",
    what: "The gateway holds at most 100 client connections. 130 are opened and left silent: the extra ones are not served until others leave, and the silent ones are closed when client_header runs out.",
    config: "[limits]\nmax_connections = 100\n\n[timeouts]\nclient_header = \"2s\"",
    run: async (ctx) => {
      let closed = 0;
      const sockets = Array.from({ length: 130 }, () => {
        const socket = net.connect({ host: EDGE.host, port: EDGE.port });
        socket.on("error", () => {});
        socket.on("close", () => (closed += 1));
        return socket;
      });
      await sleep(3200);
      const closedByGateway = closed;
      for (const socket of sockets) socket.destroy();
      await sleep(200);
      const after = await call(ctx, EDGE, { path: "/status" });
      return {
        sent: "130 TCP connections, opened and left silent", received: `${closedByGateway} had been closed by the gateway after 3.2 s\nthen GET /status: ${after.status || after.error}`, requestId: after.headers["x-request-id"],
        checks: [
          ["the gateway closed the silent connections it had accepted", closedByGateway >= 100, closedByGateway],
          ["it serves normally afterwards", after.status === 200, after.status || after.error],
        ],
      };
    },
  },

  // Deadlines
  {
    id: "time-client-header", group: "Deadlines", title: "client_header",
    what: "A client has 2 s to send its request head. One that sends half a head and stops is disconnected.",
    config: '[timeouts]\nclient_header = "2s"',
    run: bytes([`GET /status HTTP/1.1${CRLF}Host: loc`], (r) => [
      ["the connection was closed by the gateway", r.error !== "still open", r.error],
      ["after about 2 s", r.ms > 1500 && r.ms < 3500, `${r.ms} ms`],
    ]),
  },
  {
    id: "time-connect", group: "Deadlines", title: "An upstream that is not there",
    what: "Nothing listens on the retired upstream's port. The connection fails within upstream_connect and the client gets 502.",
    config: '[timeouts]\nupstream_connect = "3s"\n\n[[upstreams]]\nid = "retired"\n[[upstreams.targets]]\nurl = "http://127.0.0.1:6999"',
    run: async (ctx) => {
      const response = await call(ctx, EDGE, { path: "/retired/anything" });
      const event = await ctx.eventFor(response.headers["x-request-id"]);
      return {
        sent: response.sent, received: received(response), requestId: response.headers["x-request-id"],
        checks: [["status 502", response.status === 502, response.status || response.error], ["logged as upstream_connect", event?.outcome === "upstream_connect", event?.outcome]],
      };
    },
  },
  {
    id: "time-ttfb", group: "Deadlines", title: "upstream_ttfb",
    what: "The service takes 5 s to start answering. The gateway waits 3 s and answers 504 itself.",
    config: '[timeouts]\nupstream_ttfb = "3s"',
    run: simple({ path: "/api/slow-start" }, (r) => [
      ["status 504", r.status === 504, r.status || r.error],
      ["after about 3 s, not 5", r.ms > 2500 && r.ms < 4500, `${r.ms} ms`],
    ]),
  },
  {
    id: "time-read-idle", group: "Deadlines", title: "read_idle on a response that goes silent",
    what: "The service starts a stream, sends two events, and then nothing. After 3 s of silence the gateway ends the response; the 200 has already been sent, so the connection is cut.",
    config: '[timeouts]\nread_idle = "3s"',
    run: async (ctx) => {
      const response = await call(ctx, EDGE, { path: "/api/stall" });
      const event = await ctx.eventFor(response.headers["x-request-id"]);
      return {
        sent: response.sent, received: received(response), requestId: response.headers["x-request-id"],
        checks: [
          ["the two events arrived", (response.text.match(/"seq"/g) ?? []).length === 2, response.text],
          ["the response was cut, not ended cleanly", response.error !== null, response.error],
          ["about 3 s after the last event", response.ms > 2800 && response.ms < 5000, `${response.ms} ms`],
          ["logged as upstream_abort", event?.outcome === "upstream_abort", event?.outcome],
        ],
      };
    },
  },
  {
    id: "time-write-idle", group: "Deadlines", title: "write_idle",
    what: "A client asks for 8 MiB and never reads it. After 3 s without being able to write, the gateway gives up on that client while the client is still connected. A socket that is not being read does not see the close, so the proof is the gateway's log line.",
    config: '[timeouts]\nwrite_idle = "3s"',
    run: async (ctx) => {
      const before = ctx.eventCount();
      await new Promise((resolve) => {
        const socket = tls.connect({ host: EDGE.host, port: EDGE.port, ca: ctx.ca, servername: "localhost" }, () => {
          socket.write(head(["GET /api/download HTTP/1.1", HOST]));
          socket.pause();
        });
        socket.on("error", () => {});
        // Wait for the gateway's log line. Closing a connection whose socket
        // is full can take one more deadline, so allow for two.
        const started = Date.now();
        const timer = setInterval(() => {
          const logged = ctx.eventsSince(before).some((entry) => entry.route_id === "api");
          if (logged || Date.now() - started > 7500) {
            clearInterval(timer);
            socket.destroy();
            resolve();
          }
        }, 100);
      });
      const event = ctx.eventsSince(before).find((entry) => entry.route_id === "api");
      return {
        sent: "GET /api/download HTTP/1.1\nHost: localhost\n\n(and then the client reads nothing)", received: "nothing was read", requestId: event?.request_id,
        checks: [
          ["the gateway ended the response itself", event?.outcome === "client_abort", event?.outcome],
          ["after 3 s, and within two deadlines", event?.duration_ms > 2500 && event?.duration_ms < 7400, `${event?.duration_ms} ms`],
          ["having sent only part of the 8 MiB", event?.bytes_out < 8 * 1024 * 1024, event?.bytes_out],
        ],
      };
    },
  },

  // Streaming
  {
    id: "stream-events", group: "Streaming", title: "Responses are streamed, not buffered",
    what: "The service sends five events 150 ms apart. They reach the client one at a time, as they are produced.",
    config: "# always on",
    run: simple({ path: "/api/events" }, (r) => [
      ["all five events arrived", (r.text.match(/"seq"/g) ?? []).length === 5, r.text],
      ["the first arrived well before the last", r.arrivals.length >= 3 && r.arrivals.at(-1) - r.arrivals[0] > 300, r.arrivals.join(", ")],
    ]),
  },
  {
    id: "stream-upload", group: "Streaming", title: "Uploads are streamed, with or without a length",
    what: "A body sent with chunked encoding is forwarded as it arrives. The service reports the size and hash of what it received.",
    config: "# always on",
    run: bytes([head(["POST /api/upload HTTP/1.1", HOST, "Transfer-Encoding: chunked", "Connection: close"]), [150, `5${CRLF}hello${CRLF}`], [150, `6${CRLF} world${CRLF}`], [150, `0${CRLF}${CRLF}`]], (r) => [
      ["status 201", r.status === 201, r.status || r.error],
      ["11 bytes arrived with the right hash", r.text.includes('"bytes":11') && r.text.includes(createHash("sha256").update("hello world").digest("hex")), r.text.slice(-160)],
    ]),
  },
  {
    id: "stream-continue", group: "Streaming", title: "Expect: 100-continue",
    what: "A client that asks before sending its body is told to continue, and then gets the final answer.",
    config: "# always on",
    run: bytes([head(["POST /api/upload HTTP/1.1", HOST, "Content-Length: 5", "Expect: 100-continue", "Connection: close"]), [300, "hello"]], (r) => [
      ["100 Continue was sent first", r.text.startsWith("HTTP/1.1 100"), r.text.slice(0, 40)],
      ["then 201", /HTTP\/1\.1 201/.test(r.text), r.text.slice(0, 200)],
    ]),
  },
  {
    id: "stream-keepalive", group: "Streaming", title: "Keep-alive and pipelining",
    what: "Two requests are written on one connection without waiting. Both are answered, in order.",
    config: "# always on",
    run: bytes([head(["GET /api/first HTTP/1.1", HOST]) + head(["GET /api/second HTTP/1.1", HOST, "Connection: close"])], (r) => [
      ["two responses", (r.text.match(/HTTP\/1\.1 200/g) ?? []).length === 2, r.text.slice(0, 120)],
      ["in the order asked", r.text.indexOf("/api/first") < r.text.indexOf("/api/second") && r.text.indexOf("/api/first") > 0, "order"],
    ]),
  },

  // Protocol safety
  {
    id: "safe-smuggling", group: "Protocol safety", title: "Content-Length together with Transfer-Encoding",
    what: "The classic request-smuggling input. The gateway uses the chunked framing alone, removes Content-Length before forwarding, and closes the connection afterwards, so a second request hidden behind it is never read.",
    config: "# always on (ADR-0014)",
    run: bytes([head(["POST /api/echo HTTP/1.1", HOST, "Content-Length: 4", "Transfer-Encoding: chunked"]) + `4${CRLF}abcd${CRLF}0${CRLF}${CRLF}` + head(["GET /api/hidden HTTP/1.1", HOST])], (r) => [
      ["the service did not receive Content-Length", r.status === 200 && !/"content-length"/.test(r.text) && r.text.includes('"transfer-encoding":"chunked"'), r.text.slice(0, 300)],
      ["it received exactly the four chunked bytes", r.text.includes('"bytes":4'), r.text.slice(-140)],
      ["the request hidden behind it was not answered", !r.text.includes("/api/hidden"), "a second response arrived"],
    ]),
  },
  {
    id: "safe-malformed", group: "Protocol safety", title: "Malformed requests are refused",
    what: "Two Host headers, two different Content-Length values, a folded header line, and an absolute URL in the request line each get 400.",
    config: "# always on",
    run: async (ctx) => {
      const cases = [
        ["two Host headers", head(["GET /status HTTP/1.1", HOST, "Host: other"])],
        ["conflicting Content-Length", head(["POST /api/upload HTTP/1.1", HOST, "Content-Length: 4", "Content-Length: 5"]) + "abcd"],
        ["a folded header", `GET /status HTTP/1.1${CRLF}Host: localhost${CRLF}X-Folded: a${CRLF} b${CRLF}${CRLF}`],
        ["an absolute URL", head(["GET http://other.example/status HTTP/1.1", HOST])],
        ["no Host", head(["GET /status HTTP/1.1"])],
      ];
      const results = [];
      for (const [name, request] of cases) results.push([name, await raw(ctx, EDGE, [request])]);
      return {
        sent: cases.map(([name]) => name).join("\n"), received: results.map(([name, r]) => `${name}: ${r.status || r.error}`).join("\n"), requestId: undefined,
        checks: results.map(([name, r]) => [`${name}: 400`, r.status === 400, r.status || r.error]),
      };
    },
  },
  {
    id: "safe-upgrade", group: "Protocol safety", title: "Upgrades are refused cleanly",
    what: "WebSocket and other protocol upgrades are not supported. The client gets 501 rather than a half-working tunnel.",
    config: "# always on",
    run: bytes([head(["GET /api/socket HTTP/1.1", HOST, "Connection: Upgrade", "Upgrade: websocket"])], (r) => [["status 501", r.status === 501, r.status || r.error]]),
  },
  {
    id: "safe-retry", group: "Protocol safety", title: "A stale pooled connection is retried once",
    what: "The pooled service closes idle connections after 300 ms. The gateway keeps connections for reuse, so the next request may find a dead one. An idempotent request is then sent again on a fresh connection, and the client never notices.",
    config: '[[upstreams]]\nid = "pooled"',
    run: async (ctx) => {
      const before = (await stats(EDGE)).retries_total;
      const results = [];
      for (let index = 0; index < 8; index += 1) {
        results.push(await call(ctx, EDGE, { path: "/pooled/ping" }));
        await sleep(300 + index * 4);
      }
      const retries = (await stats(EDGE)).retries_total - before;
      return {
        sent: "8 × GET /pooled/ping, about 300 ms apart", received: `${results.map((r) => r.status || r.error).join(", ")}\nretries_total rose by ${retries}`, requestId: results.at(-1).headers["x-request-id"],
        checks: [["every request succeeded", results.every((r) => r.status === 200), results.map((r) => r.status).join(",")]],
      };
    },
  },

  // Observability
  {
    id: "obs-admin", group: "Observability", title: "Health endpoints on a separate port",
    what: "/livez, /readyz and /stats are served on the admin address only. The public listener does not have them, and the admin port does not serve routes.",
    config: '[admin]\naddress = "127.0.0.1:9932"',
    run: async (ctx) => {
      const live = await fetch(`${EDGE.admin}/livez`);
      const ready = await fetch(`${EDGE.admin}/readyz`);
      const onPublic = await call(ctx, EDGE, { path: "/stats" });
      const routeOnAdmin = await fetch(`${EDGE.admin}/status`);
      return {
        sent: "GET /livez and /readyz on the admin port\nGET /stats on the public port\nGET /status on the admin port", received: `/livez ${live.status} ${await live.text()}\n/readyz ${ready.status} ${await ready.text()}\npublic /stats: ${onPublic.status}\nadmin /status: ${routeOnAdmin.status}`, requestId: onPublic.headers["x-request-id"],
        checks: [
          ["/livez and /readyz are 200", live.status === 200 && ready.status === 200, `${live.status} ${ready.status}`],
          ["/stats is not on the public port", onPublic.status === 404, onPublic.status],
          ["routes are not on the admin port", routeOnAdmin.status === 404, routeOnAdmin.status],
        ],
      };
    },
  },
  {
    id: "obs-stats", group: "Observability", title: "/stats counts every request by outcome",
    what: "One forwarded request and one unknown path are sent. requests_total rises by two, and the forwarded and route_not_found outcomes by one each.",
    config: '[admin]\naddress = "127.0.0.1:9932"',
    run: async (ctx) => {
      const count = (snapshot, name) => snapshot.outcomes.find((entry) => entry.outcome === name)?.count ?? 0;
      const before = await stats(EDGE);
      const ok = await call(ctx, EDGE, { path: "/status" });
      await call(ctx, EDGE, { path: "/nowhere" });
      await sleep(150);
      const after = await stats(EDGE);
      return {
        sent: "GET /status\nGET /nowhere\nthen GET /stats on the admin port", received: JSON.stringify({ ...after, outcomes: after.outcomes.filter((entry) => entry.count > 0) }, null, 2), requestId: ok.headers["x-request-id"],
        checks: [
          ["requests_total rose by 2", after.requests_total - before.requests_total === 2, after.requests_total - before.requests_total],
          ["forwarded rose by 1", count(after, "forwarded") - count(before, "forwarded") === 1, count(after, "forwarded") - count(before, "forwarded")],
          ["route_not_found rose by 1", count(after, "route_not_found") - count(before, "route_not_found") === 1, count(after, "route_not_found") - count(before, "route_not_found")],
          ["the gateway reports ready", after.ready === true, after.ready],
        ],
      };
    },
  },
  {
    id: "obs-log", group: "Observability", title: "One access-log line per request, without secrets",
    what: "Each request produces one JSON line with the route, upstream, status, timings, sizes and outcome. The path, the query and the headers are never written, so a token in any of them stays out of the log.",
    config: "# always on",
    run: async (ctx) => {
      const marker = `token-${Date.now().toString(36)}`;
      const response = await call(ctx, EDGE, { method: "POST", path: `/api/login?key=${marker}`, headers: { authorization: `Bearer ${marker}`, cookie: `session=${marker}` }, body: Buffer.from(marker) });
      const event = await ctx.eventFor(response.headers["x-request-id"]);
      const fields = ["request_id", "route_id", "upstream_id", "method", "status", "duration_ms", "upstream_ttfb_ms", "bytes_in", "bytes_out", "outcome"];
      return {
        sent: response.sent, received: received(response), requestId: response.headers["x-request-id"],
        checks: [
          ["the line has every documented field", event !== undefined && fields.every((name) => name in event), event ? fields.filter((name) => !(name in event)).join(",") : "no line"],
          ["route api, upstream echo, status 200, outcome forwarded", event?.route_id === "api" && event?.upstream_id === "echo" && event?.status === 200 && event?.outcome === "forwarded", JSON.stringify(event)],
          ["the token appears nowhere in the gateway's output", !ctx.logText().includes(marker), "the marker was found in the log"],
        ],
      };
    },
  },
  {
    id: "obs-abort", group: "Observability", title: "A client that leaves is logged as 499",
    what: "The client asks for the slow endpoint and hangs up after 500 ms. No response exists, so the log records status 499 and outcome client_abort. 499 is never sent to anyone.",
    config: "# always on",
    run: async (ctx) => {
      const before = ctx.eventCount();
      await raw(ctx, EDGE, [head(["GET /api/slow-start HTTP/1.1", HOST])], { timeoutMs: 500 });
      await sleep(400);
      const event = ctx.eventsSince(before).find((entry) => entry.route_id === "api");
      return {
        sent: "GET /api/slow-start HTTP/1.1\nHost: localhost\n\n(the client disconnects after 500 ms)", received: "nothing: the client had left", requestId: event?.request_id,
        checks: [["logged with status 499", event?.status === 499, event?.status], ["outcome client_abort", event?.outcome === "client_abort", event?.outcome]],
      };
    },
  },

  // Command line
  {
    id: "cli-version", group: "Command line", title: "--version and --help",
    what: "The binary reports its version and documents its options.",
    config: "# connduit --version",
    run: async (ctx) => {
      const version = spawnSync(ctx.binary, ["--version"], { encoding: "utf8" });
      const help = spawnSync(ctx.binary, ["--help"], { encoding: "utf8" });
      return {
        sent: "connduit --version\nconnduit --help", received: `${version.stdout.trim()}\n\n${help.stdout.trim()}`, requestId: undefined,
        checks: [
          ["--version prints a version and exits 0", version.status === 0 && /^connduit \d+\.\d+\.\d+/.test(version.stdout), version.stdout],
          ["--help mentions --config and validate", help.status === 0 && help.stdout.includes("--config") && help.stdout.includes("validate"), help.status],
        ],
      };
    },
  },
  {
    id: "cli-validate", group: "Command line", title: "validate",
    what: "A configuration can be checked without starting anything. A mistake is reported with the place it was found; here a route names an upstream that does not exist.",
    config: "# connduit validate --config connduit.toml",
    run: async (ctx) => {
      const good = spawnSync(ctx.binary, ["validate", "--config", "connduit.toml"], { encoding: "utf8" });
      const scratch = mkdtempSync(join(tmpdir(), "connduit-explorer-"));
      let bad;
      try {
        const file = join(scratch, "broken.toml");
        writeFileSync(file, readFileSync("connduit.toml", "utf8").replace('upstream = "reports"', 'upstream = "reprots"'));
        bad = spawnSync(ctx.binary, ["validate", "--config", file], { encoding: "utf8" });
      } finally {
        rmSync(scratch, { recursive: true, force: true });
      }
      const message = `${bad.stdout}${bad.stderr}`.trim().split("\n").slice(1).join("\n");
      return {
        sent: "connduit validate --config connduit.toml\nconnduit validate --config broken.toml", received: `${good.stdout.trim()}\n\nexit ${bad.status}:\n${message}`, requestId: undefined,
        checks: [
          ["the real configuration is valid", good.status === 0, `${good.stdout}${good.stderr}`],
          ["the broken one is refused", bad.status !== 0, bad.status],
          ["the message names the unknown upstream", message.includes("reprots"), message],
        ],
      };
    },
  },
];

/** What the page needs to list the scenarios, without the functions. */
export const CATALOGUE = SCENARIOS.map(({ id, group, title, what, config }) => ({ id, group, title, what, config }));
