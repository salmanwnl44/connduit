// Runs the storefront end to end and checks what the gateway does.
//
//   node check.mjs [path-to-connduit]
//
// The binary is taken from the argument, then $CONNDUIT, then `connduit` on
// PATH. The script starts the backend services and the gateway itself, so
// nothing else may be listening on ports 3001-3004, 8080, 8443, or 9901.
//
// Every check prints one line. The exit code is the number of failed checks.

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import tls from "node:tls";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

import { EXPORT_BYTES, startServices } from "./services.mjs";

const here = dirname(fileURLToPath(import.meta.url));
process.chdir(here);

const binary = process.argv[2] ?? process.env.CONNDUIT ?? "connduit";
const windows = process.platform === "win32";

if (!existsSync("certs/ca.pem")) {
  console.error("certs/ca.pem is missing: run `sh make-certs.sh` first");
  process.exit(1);
}
const ca = readFileSync("certs/ca.pem");

// --- reporting -------------------------------------------------------------

let failed = 0;
let passed = 0;

function group(name) {
  console.log(`\n${name}`);
}

function check(name, condition, detail = "") {
  if (condition) {
    passed += 1;
    console.log(`  ok    ${name}`);
  } else {
    failed += 1;
    console.log(`  FAIL  ${name}${detail === "" ? "" : `\n          ${detail}`}`);
  }
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// --- HTTP helpers ----------------------------------------------------------

const EDGE = { host: "localhost", port: 8443 };
const ADMIN = { host: "127.0.0.1", port: 9901 };

/** One request on its own connection. Resolves even for error statuses. */
function request(options, body) {
  const secure = options.secure ?? true;
  const transport = secure ? https : http;
  const target = options.target ?? EDGE;

  return new Promise((resolve, reject) => {
    const outgoing = transport.request(
      {
        host: target.host,
        port: target.port,
        method: options.method ?? "GET",
        path: options.path,
        headers: options.headers ?? {},
        agent: options.agent ?? false,
        ca,
        servername: secure ? "localhost" : undefined,
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => {
          const raw = Buffer.concat(chunks);
          let parsed = null;
          try {
            parsed = JSON.parse(raw.toString());
          } catch {
            // Not JSON: the caller reads `raw`.
          }
          resolve({
            status: response.statusCode,
            headers: response.headers,
            rawHeaders: response.rawHeaders,
            raw,
            json: parsed,
            complete: response.complete,
          });
        });
        response.on("error", (error) =>
          resolve({ status: response.statusCode, headers: response.headers, error, raw: Buffer.concat(chunks), complete: false }),
        );
      },
    );
    outgoing.on("error", reject);
    if (options.timeout) outgoing.setTimeout(options.timeout, () => outgoing.destroy(new Error("client timeout")));
    if (body !== undefined) outgoing.write(body);
    outgoing.end();
  });
}

const get = (path, headers) => request({ path, headers });
const admin = (path, method = "GET") => request({ path, method, target: ADMIN, secure: false });

/** Writes raw bytes on a TLS (or plain) socket and returns everything read. */
function raw(bytes, { secure = true, port = EDGE.port, wait = 4000, tlsOptions = {} } = {}) {
  return new Promise((resolve) => {
    const chunks = [];
    const started = Date.now();
    let settled = false;
    const done = (how) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      resolve({ text: Buffer.concat(chunks).toString("latin1"), how, elapsed: Date.now() - started });
    };
    const socket = secure
      ? tls.connect({ host: "localhost", port, ca, servername: "localhost", ...tlsOptions }, () => bytes && socket.write(bytes))
      : net.connect({ host: "127.0.0.1", port }, () => bytes && socket.write(bytes));
    const timer = setTimeout(() => done("timeout"), wait);
    socket.on("data", (chunk) => chunks.push(chunk));
    socket.on("end", () => done("closed"));
    socket.on("close", () => done("closed"));
    socket.on("error", (error) => done(`error:${error.code ?? error.message}`));
  });
}

const statusOf = (text) => Number(text.match(/^HTTP\/1\.[01] (\d{3})/)?.[1] ?? 0);

// --- the gateway process ---------------------------------------------------

class Gateway {
  constructor(config, env = {}) {
    this.lines = [];
    this.stderr = "";
    this.child = spawn(binary, ["--config", config], {
      stdio: ["ignore", "ignore", "pipe"],
      env: { ...process.env, ...env },
    });
    this.exited = new Promise((resolve) => this.child.on("exit", (code, signal) => resolve({ code, signal })));
    this.child.stderr.setEncoding("utf8");
    let pending = "";
    this.child.stderr.on("data", (text) => {
      this.stderr += text;
      pending += text;
      const lines = pending.split("\n");
      pending = lines.pop();
      for (const line of lines) {
        try {
          this.lines.push(JSON.parse(line));
        } catch {
          // A non-JSON line is kept in `stderr` and reported by a check.
        }
      }
    });
  }

  async ready(target = ADMIN) {
    for (let attempt = 0; attempt < 100; attempt += 1) {
      try {
        const response = await request({ path: "/readyz", target, secure: false });
        if (response.status === 200) return true;
      } catch {
        // Not listening yet.
      }
      await sleep(50);
    }
    return false;
  }

  /** The `request completed` event for a request ID, once it is written. */
  async event(requestId) {
    for (let attempt = 0; attempt < 60; attempt += 1) {
      const found = this.lines.filter((line) => line.fields?.request_id === requestId);
      if (found.length > 0) return found;
      await sleep(50);
    }
    return [];
  }

  async outcome(requestId) {
    return (await this.event(requestId))[0]?.fields?.outcome;
  }

  kill() {
    this.child.kill();
    return this.exited;
  }
}

function cli(args, env = {}) {
  const result = spawnSync(binary, args, { encoding: "utf8", env: { ...process.env, ...env } });
  return { code: result.status, stdout: result.stdout ?? "", stderr: result.stderr ?? "" };
}

// ===========================================================================

const services = await startServices();
let gateway;
const scratch = mkdtempSync(join(tmpdir(), "storefront-"));

try {
  // -------------------------------------------------------------------------
  group("Command line");
  {
    const version = cli(["--version"]);
    check("--version prints the version and exits 0", version.code === 0 && /^connduit \d+\.\d+\.\d+/.test(version.stdout), JSON.stringify(version));

    const help = cli(["--help"]);
    check("--help exits 0 and documents --config and validate", help.code === 0 && help.stdout.includes("--config") && help.stdout.includes("validate"));

    const none = cli([]);
    check("no --config is a usage error (exit 2)", none.code === 2, JSON.stringify(none));

    const valid = cli(["validate", "--config", "connduit.toml"]);
    check("validate accepts the edge config (exit 0)", valid.code === 0, valid.stderr);
    check("validate accepts the internal config (exit 0)", cli(["validate", "--config", "connduit.internal.toml"]).code === 0);

    const missing = cli(["validate", "--config", "does-not-exist.toml"]);
    check("a missing file is exit 3 and names the file", missing.code === 3 && missing.stderr.includes("does-not-exist.toml"), JSON.stringify(missing));

    const broken = join(scratch, "broken.toml");
    writeFileSync(
      broken,
      readFileSync("connduit.toml", "utf8")
        .replace('max_request_body = "1MiB"', 'max_request_body = "1 megabyte"')
        .replace('upstream_ttfb = "3s"', 'upstream_ttfb = "soon"')
        .replace('url = "http://127.0.0.1:3003"', 'url = "ftp://127.0.0.1:3003/files"'),
    );
    const invalid = cli(["validate", "--config", broken]);
    check(
      "an invalid file is exit 3 and reports every problem at once",
      invalid.code === 3 &&
        invalid.stderr.includes("limits.max_request_body") &&
        invalid.stderr.includes("timeouts.upstream_ttfb") &&
        invalid.stderr.includes("upstreams[4].targets[0].url"),
      invalid.stderr,
    );

    const wrongKey = join(scratch, "wrong-key.toml");
    writeFileSync(wrongKey, readFileSync("connduit.toml", "utf8").replace('private_key = "certs/edge.key"', 'private_key = "certs/catalog.key"'));
    const mismatch = cli(["validate", "--config", wrongKey]);
    check("a key that does not belong to the certificate is caught by validate", mismatch.code === 3 && mismatch.stderr.includes("listeners[0].tls.private_key"), mismatch.stderr);

    const lowercase = join(scratch, "lowercase.toml");
    writeFileSync(lowercase, readFileSync("connduit.toml", "utf8").replace('methods = ["POST"]', 'methods = ["post"]'));
    const cased = cli(["validate", "--config", lowercase]);
    check("a lower-case method is refused, with the upper-case spelling suggested", cased.code === 3 && cased.stderr.includes("routes[4].methods") && cased.stderr.includes('"POST"'), cased.stderr);

    const logsOnValidate = valid.stderr.trim();
    check("validate writes nothing to stderr on success", logsOnValidate === "", logsOnValidate);
  }

  // -------------------------------------------------------------------------
  gateway = new Gateway("connduit.toml");
  group("Start-up and the admin listener");
  {
    check("the gateway becomes ready", await gateway.ready(), gateway.stderr);

    const live = await admin("/livez");
    check("/livez answers 200", live.status === 200, `${live.status}`);

    const stats = await admin("/stats");
    check("/stats is JSON with counters", stats.status === 200 && typeof stats.json?.requests_total === "number", stats.raw.toString());

    const unknown = await admin("/api/users");
    check("the admin listener does not proxy", unknown.status === 404, `${unknown.status}`);

    const write = await admin("/stats", "POST");
    check("the admin listener is read-only (POST is 405)", write.status === 405, `${write.status}`);

    const viaEdge = await get("/readyz");
    check("admin paths are not served on the public listener", viaEdge.status === 404, `${viaEdge.status}`);

    const startup = gateway.lines.find((line) => line.fields?.message === "listening");
    check("start-up is logged as one JSON event", startup?.fields?.address === "127.0.0.1:8443", gateway.stderr);

    const second = cli(["--config", "connduit.toml"]);
    check("a second instance fails to bind and exits 1", second.code === 1 && /8443|address/i.test(second.stderr), JSON.stringify(second));
  }

  // -------------------------------------------------------------------------
  group("Routing");
  {
    const list = await get("/api/users");
    check("GET /api/users reaches the users service", list.status === 200 && Array.isArray(list.json), list.raw.toString());
    check("the response carries X-Request-Id", typeof list.headers["x-request-id"] === "string");
    check("the response carries Via: 1.1 connduit", list.headers.via === "1.1 connduit", `${list.headers.via}`);

    const one = await get("/api/users/1");
    check("a prefix route matches descendants", one.status === 200 && one.json?.name === "Ada");

    const boundary = await get("/api/usersX");
    check("a prefix matches only at a segment boundary", boundary.status === 404 && boundary.json?.error?.code === "route_not_found", boundary.raw.toString());

    const home = await get("/");
    check("the exact route `/` serves the home page", home.status === 200 && home.raw.toString().includes("Storefront"));

    const unknown = await get("/checkout");
    check("no catch-all: an unknown path is the gateway's 404", unknown.status === 404 && unknown.json?.error?.code === "route_not_found");
    check("the error body repeats the request ID", unknown.json?.error?.request_id === unknown.headers["x-request-id"]);

    const exact = await request({ path: "/api/uploads/extra", method: "POST" }, "x");
    check("an exact route does not match a longer path", exact.status === 404, `${exact.status}`);

    const stripped = await get("/api/catalog/items");
    check("strip_prefix: /api/catalog/items reaches the catalog as /items", stripped.status === 200 && stripped.json?.path === "/items", stripped.raw.toString());

    const root = await get("/api/catalog");
    check("strip_prefix on the prefix itself forwards `/`", root.status === 200 && root.json?.path === "/", root.raw.toString());

    const query = await get("/api/catalog/items?q=tea%20pot&sort=price&empty=");
    check("the query string is forwarded unchanged", query.json?.path === "/items?q=tea%20pot&sort=price&empty=", query.raw.toString());

    const method = await request({ path: "/api/users/1", method: "PATCH" }, "{}");
    check("a method outside the allowlist is 405", method.status === 405 && method.json?.error?.code === "method_not_allowed", `${method.status}`);
    check("405 lists the allowed methods", method.headers.allow === "GET, HEAD, POST, PUT, DELETE", `${method.headers.allow}`);
  }

  // -------------------------------------------------------------------------
  group("Path normalization");
  {
    const dots = await raw("GET /api/users/../users/2 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("dot segments are resolved before routing", statusOf(dots.text) === 200 && dots.text.includes("Grace"), dots.text.slice(0, 200));

    const escape = await raw("GET /api/users/%2e%2e/%2e%2e/admin HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("encoded dot segments cannot climb out of a route", statusOf(escape.text) === 404, escape.text.slice(0, 200));

    const slash = await raw("GET /api/users/a%2Fb HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("an encoded slash is refused with 400", statusOf(slash.text) === 400, slash.text.slice(0, 200));

    const nul = await raw("GET /api/users/%00 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("an encoded NUL is refused with 400", statusOf(nul.text) === 400, nul.text.slice(0, 200));

    const percent = await raw("GET /api/users/%zz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("invalid percent encoding is refused with 400", statusOf(percent.text) === 400, percent.text.slice(0, 200));
  }

  // -------------------------------------------------------------------------
  group("Header policy (what the users service receives)");
  {
    const seen = await request({
      path: "/api/users/_debug/request",
      headers: {
        host: "shop.example",
        "x-forwarded-for": "203.0.113.9",
        "x-forwarded-proto": "http",
        "x-forwarded-host": "evil.example",
        forwarded: "for=203.0.113.9",
        "x-request-id": "chosen-by-the-client",
        connection: "close, x-internal-debug",
        "x-internal-debug": "1",
        "keep-alive": "timeout=5",
        te: "trailers",
        authorization: "Bearer demo-token",
        cookie: "session=demo",
      },
    });
    const h = seen.json?.headers ?? {};
    check("Host is rewritten to the upstream authority", h.host === "127.0.0.1:3001", `${h.host}`);
    check("X-Forwarded-For is the real peer, not the client's claim", h["x-forwarded-for"] === "127.0.0.1", `${h["x-forwarded-for"]}`);
    check("X-Forwarded-Proto is what the gateway observed (https)", h["x-forwarded-proto"] === "https", `${h["x-forwarded-proto"]}`);
    check("X-Forwarded-Host is the Host the client addressed", h["x-forwarded-host"] === "shop.example", `${h["x-forwarded-host"]}`);
    check("an untrusted Forwarded header is removed", h.forwarded === undefined, `${h.forwarded}`);
    check("hop-by-hop headers are not forwarded", h["keep-alive"] === undefined && h.te === undefined && h.connection !== "close, x-internal-debug", JSON.stringify(h));
    check("headers named by Connection are not forwarded", h["x-internal-debug"] === undefined);
    check("end-to-end headers pass (Authorization, Cookie)", h.authorization === "Bearer demo-token" && h.cookie === "session=demo");
    check("Via is added on the way in", h.via === "1.1 connduit", `${h.via}`);
    check("a bodyless GET is not sent with a body framing", h["transfer-encoding"] === undefined && h["content-length"] === undefined, JSON.stringify(h));
    check(
      "the upstream receives the gateway's request ID, not the client's",
      h["x-request-id"] === seen.headers["x-request-id"],
      `upstream saw ${h["x-request-id"]}, response says ${seen.headers["x-request-id"]}`,
    );

    const cookies = await get("/api/users/_cookies");
    check("repeated response headers survive (two Set-Cookie)", cookies.headers["set-cookie"]?.length === 2, JSON.stringify(cookies.headers["set-cookie"]));
    check("a 204 has no body and no Content-Length", cookies.status === 204 && cookies.raw.length === 0 && cookies.headers["content-length"] === undefined, JSON.stringify(cookies.headers));
  }

  // -------------------------------------------------------------------------
  group("Bodies");
  {
    const created = await request(
      { path: "/api/users", method: "POST", headers: { "content-type": "application/json" } },
      JSON.stringify({ name: "Linus" }),
    );
    check("POST creates a user (201 and Location pass through)", created.status === 201 && created.headers.location === `/api/users/${created.json?.id}`, created.raw.toString());

    const updated = await request({ path: `/api/users/${created.json?.id}`, method: "PUT" }, JSON.stringify({ name: "Linus T" }));
    check("PUT updates it", updated.status === 200 && updated.json?.name === "Linus T");

    const removed = await request({ path: `/api/users/${created.json?.id}`, method: "DELETE" });
    check("DELETE removes it (204)", removed.status === 204);

    const head = await request({ path: "/api/users", method: "HEAD" });
    check("HEAD returns headers and no body", head.status === 200 && head.raw.length === 0 && Number(head.headers["content-length"]) > 0, JSON.stringify(head.headers));

    const payload = Buffer.alloc(300 * 1024, "u");
    const digest = createHash("sha256").update(payload).digest("hex");
    const sized = await request({ path: "/api/uploads", method: "POST", headers: { "content-length": payload.length } }, payload);
    check("an upload with Content-Length arrives intact", sized.json?.sha256 === digest && sized.json?.contentLength === String(payload.length), sized.raw.toString());

    const chunked = await request({ path: "/api/uploads", method: "POST", headers: { "transfer-encoding": "chunked" } }, payload);
    check("a chunked upload arrives intact", chunked.json?.sha256 === digest && chunked.json?.transferEncoding === "chunked", chunked.raw.toString());

    const expect = await raw(
      `POST /api/uploads HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nExpect: 100-continue\r\nConnection: close\r\n\r\nhello`,
    );
    check("Expect: 100-continue is answered and the upload completes", /HTTP\/1\.1 201/.test(expect.text), expect.text.slice(0, 300));

    const tooBig = await request({ path: "/api/uploads", method: "POST", headers: { "content-length": 2 * 1024 * 1024 } }).catch((error) => ({ error }));
    check("a declared body over the cap is 413 before anything is forwarded", tooBig.status === 413 && tooBig.json?.error?.code === "payload_too_large", JSON.stringify(tooBig.status ?? String(tooBig.error)));

    const stream = await new Promise((resolve) => {
      const outgoing = https.request({ ...EDGE, ca, agent: false, method: "POST", path: "/api/uploads", headers: { "transfer-encoding": "chunked" } }, (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => resolve({ status: response.statusCode, text: Buffer.concat(chunks).toString() }));
      });
      outgoing.on("error", (error) => resolve({ error }));
      const piece = Buffer.alloc(256 * 1024, "x");
      let written = 0;
      const pump = () => {
        if (written >= 8 || outgoing.destroyed) return outgoing.end();
        written += 1;
        outgoing.write(piece, () => setTimeout(pump, 20));
      };
      pump();
    });
    check("a chunked body that grows past the cap is 413", stream.status === 413, JSON.stringify(stream.status ?? String(stream.error)));

    const download = await get("/api/catalog/export");
    check("a 5 MiB chunked download is relayed completely", download.status === 200 && download.raw.length === EXPORT_BYTES && download.complete, `${download.raw.length} bytes`);
    const event = await gateway.event(download.headers["x-request-id"]);
    check("the log event for a download counts its bytes", event[0]?.fields?.bytes_out === EXPORT_BYTES && event[0]?.fields?.outcome === "forwarded", JSON.stringify(event[0]?.fields));

    const asset = await get("/assets/app.js", { "accept-encoding": "gzip" });
    check("compressed content is relayed as is", asset.headers["content-encoding"] === "gzip" && gunzipSync(asset.raw).toString().startsWith("console.log"), JSON.stringify(asset.headers));

    const redirect = await get("/assets/old.js");
    check("a redirect is relayed, not followed", redirect.status === 302 && redirect.headers.location === "/assets/app.js", `${redirect.status}`);

    const failure = await get("/api/users/_fail");
    check("an upstream 500 is relayed with its body", failure.status === 500 && failure.json?.error === "the users service failed", failure.raw.toString());
  }

  // -------------------------------------------------------------------------
  group("Upstream failures");
  {
    const unverified = await get("/api/catalog-unverified/items");
    check("an upstream certificate that cannot be verified is 502", unverified.status === 502 && unverified.json?.error?.code === "upstream_error", unverified.raw.toString());
    const tlsEvent = await gateway.event(unverified.headers["x-request-id"]);
    check("…and is logged as upstream_tls", tlsEvent[0]?.fields?.outcome === "upstream_tls", JSON.stringify(tlsEvent[0]?.fields));
    check("…with the upstream it was meant for", tlsEvent[0]?.fields?.upstream_id === "catalog-unverified", JSON.stringify(tlsEvent[0]?.fields));
    check("the error body does not leak upstream details", !/localhost:3002|certificate|3002/.test(unverified.raw.toString()), unverified.raw.toString());

    const dead = await get("/api/legacy/orders");
    const deadOutcome = await gateway.outcome(dead.headers["x-request-id"]);
    check(
      "a refused connection is 502 (upstream_connect)",
      dead.status === 502 && deadOutcome === "upstream_connect",
      `${dead.status} ${deadOutcome}`,
    );

    const slow = await get("/api/catalog/slow?ms=4000");
    check("headers later than upstream_ttfb are 504", slow.status === 504 && slow.json?.error?.code === "upstream_timeout", `${slow.status}`);
    check("…logged as upstream_timeout", (await gateway.outcome(slow.headers["x-request-id"])) === "upstream_timeout");

    const quick = await get("/api/catalog/slow?ms=500");
    check("headers within upstream_ttfb are fine", quick.status === 200, `${quick.status}`);

    const started = Date.now();
    const stall = await get("/api/catalog/stall");
    const took = Date.now() - started;
    check("a response body that stalls is cut after read_idle", stall.complete === false && took >= 2500 && took < 8000, `complete=${stall.complete} after ${took} ms`);
    check("…logged as upstream_abort", (await gateway.outcome(stall.headers["x-request-id"])) === "upstream_abort");

    const truncated = await get("/api/catalog/truncated");
    check("a response shorter than its Content-Length is not passed off as complete", truncated.complete === false, `complete=${truncated.complete}, ${truncated.raw.length} bytes`);
    check("…logged as upstream_abort", (await gateway.outcome(truncated.headers["x-request-id"])) === "upstream_abort");

    // The users service closes idle connections after 300 ms; the gateway's
    // pooled connection is then stale. The next request must still succeed.
    await get("/api/users");
    await sleep(600);
    const afterIdle = await Promise.all([get("/api/users"), get("/api/users/1"), get("/api/users/2")]);
    check("requests succeed after the upstream closed idle pooled connections", afterIdle.every((response) => response.status === 200), afterIdle.map((response) => response.status).join(","));
  }

  // -------------------------------------------------------------------------
  group("Capacity");
  {
    const both = await Promise.all([get("/api/reports/slow?ms=800"), sleep(100).then(() => get("/api/reports/slow?ms=800"))]);
    const statuses = both.map((response) => response.status).sort();
    check("a second report while one is running is 503", statuses[0] === 200 && statuses[1] === 503, statuses.join(","));
    const rejected = both.find((response) => response.status === 503);
    check("503 says when to retry", rejected?.headers["retry-after"] !== undefined && rejected?.json?.error?.code === "capacity_exceeded", JSON.stringify(rejected?.headers));

    const users = await get("/api/users");
    check("another upstream on the same service is unaffected", users.status === 200);

    const after = await get("/api/reports/slow?ms=10");
    check("the permit is released when the report is done", after.status === 200, `${after.status}`);
  }

  // -------------------------------------------------------------------------
  group("Protocol edges");
  {
    const upgrade = await raw("GET /api/users HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n");
    check("a WebSocket upgrade is 501", statusOf(upgrade.text) === 501, upgrade.text.slice(0, 120));

    const connect = await raw("CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n");
    check("CONNECT is 405", statusOf(connect.text) === 405, connect.text.slice(0, 120));

    const trace = await raw("TRACE /api/users HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("TRACE is 405", statusOf(trace.text) === 405, trace.text.slice(0, 120));

    const absolute = await raw("GET http://127.0.0.1:3003/api/users HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    check("an absolute-form target is 400", statusOf(absolute.text) === 400, absolute.text.slice(0, 120));

    const twoHosts = await raw("GET /api/users HTTP/1.1\r\nHost: localhost\r\nHost: other\r\nConnection: close\r\n\r\n");
    check("two Host headers are 400", statusOf(twoHosts.text) === 400, twoHosts.text.slice(0, 120));

    const noHost = await raw("GET /api/users HTTP/1.1\r\nConnection: close\r\n\r\n");
    check("HTTP/1.1 without Host is 400", statusOf(noHost.text) === 400, noHost.text.slice(0, 160));

    const http10 = await raw("GET /api/users HTTP/1.0\r\n\r\n");
    check("an HTTP/1.0 client gets an answer and the connection closes", statusOf(http10.text) === 200 && http10.how === "closed", `${http10.how}: ${http10.text.slice(0, 120)}`);

    const smuggle = await raw("POST /api/uploads HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde");
    check("conflicting Content-Length headers are 400", statusOf(smuggle.text) === 400, smuggle.text.slice(0, 120));

    const big = await raw(`GET /api/users HTTP/1.1\r\nHost: localhost\r\nX-Big: ${"a".repeat(20000)}\r\nConnection: close\r\n\r\n`);
    check("a request head over max_header_bytes is 431", statusOf(big.text) === 431, `${big.how}: ${big.text.slice(0, 120)}`);

    const many = await raw(`GET /api/users HTTP/1.1\r\nHost: localhost\r\n${Array.from({ length: 80 }, (_, i) => `X-H${i}: 1\r\n`).join("")}Connection: close\r\n\r\n`);
    check("more headers than max_header_count is 431", statusOf(many.text) === 431, `${many.how}: ${many.text.slice(0, 120)}`);

    const slowloris = await raw("GET /api/users HTTP/1.1\r\nHost: loc", { wait: 6000 });
    check("a request head that never finishes is dropped after client_header", slowloris.how === "closed" && slowloris.elapsed >= 1500 && slowloris.elapsed < 5000, `${slowloris.how} after ${slowloris.elapsed} ms: ${slowloris.text.slice(0, 80)}`);

    const agent = new https.Agent({ keepAlive: true, maxSockets: 1 });
    const first = await request({ path: "/api/users/1", agent });
    const second = await request({ path: "/api/users/2", agent });
    const reused = Object.values(agent.sockets).concat(Object.values(agent.freeSockets)).flat().length === 1;
    agent.destroy();
    check("a client connection is kept alive across requests", first.status === 200 && second.status === 200 && reused);

    const pipelined = await raw(
      "GET /api/users/1 HTTP/1.1\r\nHost: localhost\r\n\r\nGET /api/users/2 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    check("pipelined requests are answered in order", pipelined.text.indexOf("Ada") > 0 && pipelined.text.indexOf("Grace") > pipelined.text.indexOf("Ada"), pipelined.text.slice(0, 200));
  }

  // -------------------------------------------------------------------------
  group("TLS on the public listener");
  {
    const plain = await raw("GET /api/users HTTP/1.1\r\nHost: localhost\r\n\r\n", { secure: false, wait: 5000 });
    check("plaintext HTTP on the TLS port gets no HTTP answer", statusOf(plain.text) === 0 && plain.how !== "timeout", `${plain.how} after ${plain.elapsed} ms: ${plain.text.slice(0, 80)}`);

    const negotiated = await new Promise((resolve) => {
      const socket = tls.connect({ host: "localhost", port: 8443, ca, servername: "localhost", ALPNProtocols: ["h2", "http/1.1"] }, () => {
        resolve({ protocol: socket.getProtocol(), alpn: socket.alpnProtocol });
        socket.destroy();
      });
      socket.on("error", (error) => resolve({ error: String(error) }));
    });
    check("ALPN selects http/1.1 even when h2 is offered", negotiated.alpn === "http/1.1", JSON.stringify(negotiated));
    check("TLS 1.3 is negotiated by a modern client", negotiated.protocol === "TLSv1.3", JSON.stringify(negotiated));

    const tls12 = await raw("GET /api/users/1 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", { tlsOptions: { maxVersion: "TLSv1.2" } });
    check("TLS 1.2 is accepted", statusOf(tls12.text) === 200, `${tls12.how}: ${tls12.text.slice(0, 80)}`);

    const tls11 = await raw("GET /api/users/1 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", { tlsOptions: { minVersion: "TLSv1", maxVersion: "TLSv1.1", ciphers: "DEFAULT@SECLEVEL=0" } });
    check("TLS 1.1 is refused", statusOf(tls11.text) === 0, `${tls11.how}: ${tls11.text.slice(0, 80)}`);

    const silent = await raw(null, { secure: false, wait: 6000 });
    check("a connection that never starts the handshake is dropped after client_header", silent.how === "closed" && silent.elapsed >= 1500 && silent.elapsed < 5000, `${silent.how} after ${silent.elapsed} ms`);

    const untrusting = await new Promise((resolve) => {
      const socket = tls.connect({ host: "localhost", port: 8443, servername: "localhost" }, () => resolve("connected"));
      socket.on("error", (error) => resolve(error.code));
    });
    check("a client that does not trust the demo CA refuses the certificate", untrusting !== "connected", `${untrusting}`);

    const still = await get("/api/users");
    check("the gateway still serves after the failed handshakes", still.status === 200);
  }

  // -------------------------------------------------------------------------
  group("Logs and counters");
  {
    const probe = await get("/api/users/1?token=never-log-this", { authorization: "Bearer never-log-this-either", cookie: "sid=nor-this" });
    const events = await gateway.event(probe.headers["x-request-id"]);
    check("exactly one event per request", events.length === 1, `${events.length}`);
    const fields = events[0]?.fields ?? {};
    check(
      "the event names the route, upstream, status, and outcome",
      fields.route_id === "users-api" && fields.upstream_id === "users" && fields.status === 200 && fields.outcome === "forwarded" && fields.method === "GET",
      JSON.stringify(fields),
    );
    check("no path, query, credential, or cookie reaches the log", !/never-log-this|nor-this|\/api\/users/.test(gateway.stderr), "a secret or a path appeared in the log");
    check("every stderr line is a JSON object", gateway.stderr.trim().split("\n").every((line) => line.startsWith("{") && line.endsWith("}")), gateway.stderr.split("\n").find((line) => line && !line.startsWith("{")) ?? "");

    await sleep(300);
    const stats = (await admin("/stats")).json;
    const completed = gateway.lines.filter((line) => line.fields?.message === "request completed");
    const counted = stats.outcomes.reduce((sum, entry) => sum + entry.count, 0);
    check("requests_total equals the number of log events", stats.requests_total === completed.length, `${stats.requests_total} counted, ${completed.length} logged`);
    check("the outcome counters add up to requests_total", counted === stats.requests_total, `${counted} vs ${stats.requests_total}`);
    const byOutcome = Object.fromEntries(stats.outcomes.map((entry) => [entry.outcome, entry.count]));
    check("capacity_rejections_total matches the capacity_exceeded outcome", stats.capacity_rejections_total === byOutcome.capacity_exceeded, JSON.stringify(stats));
    check("no log line was dropped", stats.log_drops_total === 0, `${stats.log_drops_total}`);
    const matched = completed.filter((line) => ["upstream_connect", "upstream_tls", "upstream_timeout", "upstream_connect_timeout", "capacity_exceeded"].includes(line.fields.outcome));
    check("a failed forward still names its upstream in the log", matched.length > 0 && matched.every((line) => line.fields.upstream_id !== "-"), JSON.stringify(matched[0]?.fields));
  }

  // -------------------------------------------------------------------------
  group("Shutdown");
  if (windows) {
    // Node cannot send a console control event, and child.kill() terminates.
    // The drain on Ctrl+Break is covered by tests/windows_process_tests.rs.
    console.log("  skip  graceful drain (needs a console control event on Windows; see the README)");
    await gateway.kill();
  } else {
    const inFlight = get("/api/reports/slow?ms=1500");
    await sleep(300);
    gateway.child.kill("SIGTERM");
    await sleep(200);
    const ready = await admin("/readyz").catch(() => ({ status: 0 }));
    check("/readyz is 503 while draining", ready.status === 503, `${ready.status}`);
    const refused = await get("/api/users").then((response) => response.status).catch((error) => error.code);
    check("no new connection is accepted while draining", refused === "ECONNREFUSED", `${refused}`);
    const response = await inFlight.catch((error) => ({ error }));
    check("the in-flight request is completed", response.status === 200, JSON.stringify(response.status ?? String(response.error)));
    const exit = await gateway.exited;
    check("the process exits 0 after the drain", exit.code === 0, JSON.stringify(exit));
    const last = await gateway.event(response.headers?.["x-request-id"]);
    check("the last request's log event is written before exit", last.length === 1);
  }

  // -------------------------------------------------------------------------
  group("The environment does not change where requests go");
  {
    // Nothing listens on port 9: if the gateway honoured these variables,
    // every upstream request would fail.
    const proxied = new Gateway("connduit.toml", {
      HTTP_PROXY: "http://127.0.0.1:9",
      http_proxy: "http://127.0.0.1:9",
      HTTPS_PROXY: "http://127.0.0.1:9",
      https_proxy: "http://127.0.0.1:9",
      ALL_PROXY: "http://127.0.0.1:9",
      all_proxy: "http://127.0.0.1:9",
    });
    gateway = proxied;
    await proxied.ready();
    const plainUpstream = await get("/api/users");
    check("HTTP_PROXY is ignored for an http upstream", plainUpstream.status === 200, `${plainUpstream.status}`);
    const tlsUpstream = await get("/api/catalog/items");
    check("HTTPS_PROXY is ignored for an https upstream", tlsUpstream.status === 200, `${tlsUpstream.status}`);
    await proxied.kill();
  }

  // -------------------------------------------------------------------------
  group("Behind a load balancer (connduit.internal.toml)");
  {
    const internal = new Gateway("connduit.internal.toml");
    gateway = internal;
    const target = { host: "127.0.0.1", port: 8080 };
    check("the internal gateway becomes ready", await internal.ready());

    const seen = await request({
      path: "/api/users/_debug/request",
      secure: false,
      target,
      headers: {
        host: "shop.example",
        "x-forwarded-for": "203.0.113.9",
        "x-forwarded-proto": "https",
        "x-forwarded-host": "www.shop.example",
        "x-request-id": "lb-7f3a",
      },
    });
    const h = seen.json?.headers ?? {};
    check("a trusted proxy's X-Forwarded-For is extended", h["x-forwarded-for"] === "203.0.113.9, 127.0.0.1", `${h["x-forwarded-for"]}`);
    check("a trusted proxy's X-Forwarded-Proto is kept", h["x-forwarded-proto"] === "https", `${h["x-forwarded-proto"]}`);
    check("a trusted proxy's X-Forwarded-Host is kept", h["x-forwarded-host"] === "www.shop.example", `${h["x-forwarded-host"]}`);
    check("a trusted proxy's request ID is honoured", seen.headers["x-request-id"] === "lb-7f3a" && h["x-request-id"] === "lb-7f3a", `${seen.headers["x-request-id"]} / ${h["x-request-id"]}`);
    check("preserve_host keeps the client's Host", h.host === "shop.example", `${h.host}`);

    const unsafe = await request({ path: "/api/users/1", secure: false, target, headers: { "x-request-id": "not a safe id; drop=1" } });
    check("an unsafe request ID is replaced even from a trusted proxy", /^[0-9a-f]+-[0-9a-f]+$/.test(unsafe.headers["x-request-id"] ?? ""), `${unsafe.headers["x-request-id"]}`);

    const plainProto = await request({ path: "/api/users/_debug/request", secure: false, target });
    check("without a claim, X-Forwarded-Proto is http on a plaintext listener", plainProto.json?.headers?.["x-forwarded-proto"] === "http");

    await internal.kill();
  }
} finally {
  if (gateway && gateway.child.exitCode === null) await gateway.kill();
  await services.stop();
  rmSync(scratch, { recursive: true, force: true });
}

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(Math.min(failed, 255));
