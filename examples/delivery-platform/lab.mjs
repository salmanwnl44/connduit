// A load and fault lab for connduit, around a food-delivery platform.
//
//   node lab.mjs [path-to-connduit] [--quick]
//
// It starts seven backend services, the gateway twice (a TLS edge and a
// plaintext instance behind a "load balancer"), and then works through:
//
//   1. the command line            4. a realistic traffic mix
//   2. HTTP behaviour and limits   5. abuse: floods, slow clients, big bodies
//   3. throughput and latency      6. faults: a backend restart, stale pools
//                                  7. whether counters, log and memory agree
//
// Every line is a measurement, a check, or a finding. A check is something the
// gateway must do; a finding (`!!`) is something worth a human's attention that
// is not a pass/fail matter. The exit code is the number of failed checks. The
// results are also written to report.json and report.md.
//
// `--quick` shortens the load phases; CI uses it. Ports 5001-5007, 8085, 8445,
// 9921 and 9922 must be free.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import tls from "node:tls";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
process.chdir(here);

const args = process.argv.slice(2);
const quick = args.includes("--quick");
const binary = args.find((arg) => !arg.startsWith("--")) ?? process.env.CONNDUIT ?? "connduit";
const windows = process.platform === "win32";
const MIB = 1024 * 1024;

if (!existsSync("certs/ca.pem")) {
  console.error("certs/ca.pem is missing: run `sh make-certs.sh` first");
  process.exit(1);
}
const ca = readFileSync("certs/ca.pem");

const EDGE = { secure: true, host: "localhost", port: 8445, admin: "http://127.0.0.1:9921" };
const INTERNAL = { secure: false, host: "127.0.0.1", port: 8085, admin: "http://127.0.0.1:9922" };
const API = { secure: false, host: "127.0.0.1", port: 5001 };
const PRICING = { secure: false, host: "127.0.0.1", port: 5002 };
const TRACKING = { secure: false, host: "127.0.0.1", port: 5003 };

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// --- reporting -------------------------------------------------------------

const sections = [];
const findings = [];
let current;
let failed = 0;
let passed = 0;

function section(title) {
  current = { title, rows: [], checks: [] };
  sections.push(current);
  console.log(`\n== ${title}`);
}
function note(label, value) {
  current.rows.push([label, String(value)]);
  console.log(`  ${label}: ${value}`);
}
function check(name, ok, detail = "") {
  current.checks.push({ name, ok, detail: ok ? "" : String(detail) });
  if (ok) passed += 1;
  else failed += 1;
  console.log(`  ${ok ? "ok  " : "FAIL"}  ${name}${ok || detail === "" ? "" : `\n          ${detail}`}`);
}
function finding(severity, title, detail) {
  findings.push({ severity, title, detail, section: current.title });
  console.log(`  !!    [${severity}] ${title}\n          ${detail}`);
}

// --- clients ---------------------------------------------------------------

/** One HTTP request. Never rejects: a broken connection is a result. */
function send(target, { method = "GET", path, body, headers = {}, agent = false, keep = false, chunked = false, timeoutMs = 20000 }) {
  return new Promise((resolve) => {
    const started = performance.now();
    const result = { status: 0, headers: {}, bytes: 0, text: "", firstByteMs: null, ms: 0, error: null };
    let done = false;
    const finish = (error = null) => {
      if (done) return;
      done = true;
      result.error = error;
      result.ms = performance.now() - started;
      resolve(result);
    };
    const options = {
      host: target.host,
      port: target.port,
      method,
      path,
      agent,
      // Without a length Node sends the body chunk-encoded.
      headers: body === undefined || chunked ? headers : { "content-length": body.length, ...headers },
    };
    if (target.secure) options.ca = ca;
    const request = (target.secure ? https : http).request(options, (response) => {
      result.status = response.statusCode;
      result.headers = response.headers;
      response.on("data", (chunk) => {
        result.firstByteMs ??= performance.now() - started;
        result.bytes += chunk.length;
        if (keep && result.text.length < 65536) result.text += chunk.toString("latin1");
      });
      response.on("end", () => finish());
      response.on("error", (error) => finish(error.code ?? String(error)));
      response.on("aborted", () => finish("aborted"));
    });
    request.setTimeout(timeoutMs, () => request.destroy(new Error("client timeout")));
    request.on("error", (error) => {
      if (result.status === 0) finish(error.code ?? error.message);
    });
    request.end(body);
  });
}

const getJson = async (target, path, extra = {}) => {
  const response = await send(target, { path, keep: true, ...extra });
  try {
    return { ...response, json: JSON.parse(response.text) };
  } catch {
    return { ...response, json: null };
  }
};

/**
 * Raw bytes on a socket, for requests no HTTP client will send. `steps` is a
 * list of strings or buffers, or `[delayMs, data]` pairs written in order.
 */
function raw(target, steps, { timeoutMs = 5000, tlsOptions = {}, plainOnTls = false } = {}) {
  return new Promise((resolve) => {
    const started = performance.now();
    let text = "";
    let settled = false;
    const connect = target.secure && !plainOnTls
      ? (ready) => tls.connect({ host: target.host, port: target.port, ca, servername: "localhost", ...tlsOptions }, ready)
      : (ready) => net.connect({ host: target.host, port: target.port }, ready);
    const finish = (error = null) => {
      if (settled) return;
      settled = true;
      const tlsVersion = socket.getProtocol?.() ?? null;
      socket.destroy();
      resolve({ text, status: Number(text.match(/^HTTP\/1\.[01] (\d{3})/)?.[1] ?? 0), ms: performance.now() - started, error, alpn: socket.alpnProtocol, tlsVersion });
    };
    const socket = connect(async () => {
      for (const step of steps) {
        const [delay, data] = Array.isArray(step) ? step : [0, step];
        if (delay > 0) await sleep(delay);
        if (settled || socket.destroyed) return;
        socket.write(data);
      }
    });
    socket.on("data", (chunk) => (text += chunk.toString("latin1")));
    socket.on("close", () => finish());
    socket.on("error", (error) => finish(error.code ?? String(error)));
    socket.setTimeout(timeoutMs, () => finish("still open"));
  });
}

const head = (lines) => `${lines.join("\r\n")}\r\n\r\n`;
const HOST = "Host: localhost";

function percentile(sorted, fraction) {
  if (sorted.length === 0) return 0;
  return sorted[Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1)];
}

/**
 * Closed-loop load: `concurrency` workers, each sending the next request as
 * soon as its last one finished, for `durationMs`. `pick` returns the request.
 */
async function load(target, { concurrency, durationMs, pick, keepAlive = true }) {
  const Agent = target.secure ? https.Agent : http.Agent;
  const agent = keepAlive ? new Agent({ keepAlive: true, maxSockets: concurrency }) : false;
  const byClass = new Map();
  const end = performance.now() + durationMs;
  const started = performance.now();

  await Promise.all(
    Array.from({ length: concurrency }, async () => {
      while (performance.now() < end) {
        const request = pick();
        const response = await send(target, { ...request, agent });
        const entry = byClass.get(request.klass) ?? { latencies: [], statuses: new Map(), errors: new Map(), bytes: 0 };
        entry.latencies.push(response.ms);
        entry.bytes += response.bytes;
        if (response.error) entry.errors.set(response.error, (entry.errors.get(response.error) ?? 0) + 1);
        else entry.statuses.set(response.status, (entry.statuses.get(response.status) ?? 0) + 1);
        byClass.set(request.klass, entry);
      }
    }),
  );
  const seconds = (performance.now() - started) / 1000;
  if (agent) agent.destroy();

  const summarise = (entries) => {
    const latencies = entries.flatMap((entry) => entry.latencies).sort((a, b) => a - b);
    const statuses = new Map();
    const errors = new Map();
    for (const entry of entries) {
      for (const [status, count] of entry.statuses) statuses.set(status, (statuses.get(status) ?? 0) + count);
      for (const [error, count] of entry.errors) errors.set(error, (errors.get(error) ?? 0) + count);
    }
    return {
      requests: latencies.length,
      rps: Math.round(latencies.length / seconds),
      p50: percentile(latencies, 0.5),
      p95: percentile(latencies, 0.95),
      p99: percentile(latencies, 0.99),
      max: latencies.at(-1) ?? 0,
      statuses: Object.fromEntries([...statuses].sort()),
      errors: Object.fromEntries(errors),
      errorCount: [...errors.values()].reduce((sum, count) => sum + count, 0),
    };
  };
  return {
    total: summarise([...byClass.values()]),
    classes: Object.fromEntries([...byClass].map(([klass, entry]) => [klass, summarise([entry])])),
  };
}

const ms = (value) => `${value.toFixed(value < 10 ? 2 : 0)} ms`;
const line = (s) =>
  `${s.requests} requests, ${s.rps}/s, p50 ${ms(s.p50)}, p95 ${ms(s.p95)}, p99 ${ms(s.p99)}, max ${ms(s.max)}, statuses ${JSON.stringify(s.statuses)}${s.errorCount ? `, errors ${JSON.stringify(s.errors)}` : ""}`;

// --- processes -------------------------------------------------------------

const children = new Set();

function startNode(script, scriptArgs = []) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [script, ...scriptArgs], { stdio: ["ignore", "pipe", "inherit"] });
    children.add(child);
    child.once("exit", () => children.delete(child));
    child.once("error", reject);
    createInterface({ input: child.stdout }).on("line", (text) => {
      if (text.startsWith("ready")) resolve(child);
    });
  });
}

/** Starts a gateway and reads its access log. */
async function startGateway(config, target) {
  const child = spawn(binary, ["--config", config], { stdio: ["ignore", "pipe", "pipe"] });
  children.add(child);
  const gateway = { child, events: [], lines: 0, exit: new Promise((resolve) => child.once("exit", (code, signal) => resolve({ code, signal }))) };
  child.once("exit", () => children.delete(child));
  child.once("error", (error) => console.error(`could not start ${binary}: ${error.message}`));
  for (const stream of [child.stdout, child.stderr]) {
    createInterface({ input: stream }).on("line", (text) => {
      gateway.lines += 1;
      try {
        const entry = JSON.parse(text);
        if (entry.fields?.message === "request completed") gateway.events.push(entry.fields);
      } catch {
        // Not a JSON line; nothing to record.
      }
    });
  }
  const deadline = Date.now() + 15000;
  for (;;) {
    try {
      if ((await fetch(`${target.admin}/readyz`)).ok) break;
    } catch {
      // Not listening yet.
    }
    if (Date.now() > deadline) throw new Error(`${config}: the gateway did not become ready (binary path? ports free?)`);
    await sleep(50);
  }
  return gateway;
}

/** The access-log line for a request ID; the line is written after the response ends. */
async function eventFor(gateway, requestId) {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    const event = gateway.events.findLast((entry) => entry.request_id === requestId);
    if (event) return event;
    await sleep(25);
  }
  return undefined;
}

const stats = async (target) => (await fetch(`${target.admin}/stats`)).json();
const outcome = (snapshot, code) => snapshot.outcomes.find((entry) => entry.outcome === code)?.count ?? 0;

/** Resident memory of a process in MiB, or null when it cannot be read. */
function memory(pid) {
  try {
    if (windows) {
      const out = execFileSync("tasklist", ["/FI", `PID eq ${pid}`, "/FO", "CSV", "/NH"], { encoding: "utf8" });
      const kib = Number(out.trim().split('","').at(-1).replace(/[^0-9]/g, ""));
      return kib / 1024;
    }
    if (existsSync(`/proc/${pid}/status`)) {
      const kib = Number(readFileSync(`/proc/${pid}/status`, "utf8").match(/VmRSS:\s+(\d+)/)?.[1]);
      return kib / 1024;
    }
    return Number(execFileSync("ps", ["-o", "rss=", "-p", String(pid)], { encoding: "utf8" }).trim()) / 1024;
  } catch {
    return null;
  }
}

/** Open file descriptors of a process (Linux only), or null. */
function descriptors(pid) {
  try {
    return readdirSync(`/proc/${pid}/fd`).length;
  } catch {
    return null;
  }
}

const mib = (value) => (value === null ? "unknown" : `${value.toFixed(1)} MiB`);

function stopAll() {
  for (const child of children) child.kill();
}
process.on("exit", stopAll);

// ===========================================================================
// 1. Command line
// ===========================================================================

function cli(argv) {
  const result = spawnSync(binary, argv, { encoding: "utf8", timeout: 10000 });
  return { code: result.status, out: `${result.stdout ?? ""}${result.stderr ?? ""}` };
}

function commandLine() {
  section("1. Command line");
  const version = cli(["--version"]);
  check("--version prints a version and exits 0", version.code === 0 && /^connduit \d+\.\d+\.\d+/.test(version.out), version.out);
  note("version", version.out.trim());
  check("--help exits 0", cli(["--help"]).code === 0);
  check("validate accepts the edge config", cli(["validate", "--config", "connduit.toml"]).code === 0);
  check("validate accepts the internal config", cli(["validate", "--config", "connduit.internal.toml"]).code === 0);

  const missing = cli(["validate", "--config", "no-such-file.toml"]);
  check("a missing config file is an error that names the file", missing.code !== 0 && missing.out.includes("no-such-file.toml"), `exit ${missing.code}: ${missing.out.slice(0, 200)}`);
  const none = cli([]);
  check("starting without --config is an error", none.code !== 0, `exit ${none.code}`);
  check("an unknown flag is an error", cli(["--nonsense"]).code !== 0);

  // Each broken config must be refused, and the message must point at the
  // setting. `needle` is a word the operator needs to see.
  const good = readFileSync("connduit.internal.toml", "utf8");
  const broken = [
    ["an unknown setting", good.replace("[limits]", "[limits]\nmax_conections = 5"), "max_conections"],
    ["a route to an upstream that does not exist", good.replace('upstream = "kitchen"', 'upstream = "kitchn"'), "kitchn"],
    ["a duration without a unit", good.replace('client_header = "2s"', 'client_header = "2"'), "client_header"],
    ["a size that is not a size", good.replace('max_request_body = "8MiB"', 'max_request_body = "big"'), "max_request_body"],
    ["two routes with the same id", good.replace('id = "legacy"\nmethods', 'id = "kitchen"\nmethods'), "kitchen"],
    ["two routes for the same path", good.replace('path = "/legacy"', 'path = "/quote"'), "/quote"],
    ["a lowercase method", good.replace('methods = ["GET"]\nupstream = "pricing"', 'methods = ["get"]\nupstream = "pricing"'), "get"],
    ["an unsupported config version", good.replace("version = 2", "version = 9"), "version"],
    ["a trusted proxy that is not a network", good.replace('"127.0.0.1/32"', '"localhost"'), "trusted_proxies"],
    ["an upstream URL with a path", good.replace("http://127.0.0.1:5006", "http://127.0.0.1:5006/base"), "targets"],
    ["a listener on the admin port", good.replace("127.0.0.1:9922", "127.0.0.1:8085"), "admin"],
    ["a certificate file that does not exist", good.replace('trusted_proxies = ["127.0.0.1/32"]', 'trusted_proxies = []\n[listeners.tls]\ncertificate = "certs/nope.pem"\nprivate_key = "certs/edge.key"'), "nope.pem"],
    ["queue_wait without a limit", good.replace("max_in_flight = 8\n", ""), "queue_wait"],
  ];
  const scratch = mkdtempSync(join(tmpdir(), "connduit-lab-"));
  try {
    for (const [name, text, needle] of broken) {
      if (text === good) {
        check(`config with ${name} was prepared`, false, "the lab's replacement did not apply");
        continue;
      }
      const file = join(scratch, "bad.toml");
      writeFileSync(file, text);
      const result = cli(["validate", "--config", file]);
      check(`validate refuses ${name}`, result.code !== 0, `exit ${result.code}`);
      if (result.code !== 0 && !result.out.includes(needle)) {
        finding("low", `The message for ${name} does not mention "${needle}"`, result.out.trim().slice(0, 300));
      }
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// ===========================================================================
// 2. HTTP behaviour and limits
// ===========================================================================

async function behaviour(edge) {
  section("2. HTTP behaviour and limits");

  // Routing and rewriting.
  const menu = await getJson(EDGE, "/v1/restaurants");
  check("a routed GET is 200 with the backend's body", menu.status === 200 && menu.json?.restaurants.length === 24);
  check("the response carries a request ID", typeof menu.headers["x-request-id"] === "string");
  check("an unknown path is the gateway's 404", (await send(EDGE, { path: "/nowhere" })).status === 404);
  const wrong = await send(EDGE, { method: "DELETE", path: "/quote" });
  check("a method the route does not list is 405 with Allow", wrong.status === 405 && wrong.headers.allow === "GET", `${wrong.status} ${wrong.headers.allow}`);
  check("an exact route does not match a longer path", (await send(EDGE, { path: "/kitchen/status/extra" })).status === 404);
  const partner = await getJson(EDGE, "/partner/list?region=north");
  check("strip_prefix removes the prefix and keeps the query", partner.json?.path === "/list?region=north", partner.text.slice(0, 120));
  check("preserve_host sends the client's Host to the upstream", partner.json?.host === "localhost:8445", partner.json?.host);
  const escaped = await send(EDGE, { path: "/v1/%2e%2e/kitchen/status" });
  const escapedEvent = await eventFor(edge, escaped.headers["x-request-id"]);
  check("encoded dot segments are resolved before routing", escaped.status === 200 && escapedEvent?.route_id === "kitchen", `${escaped.status} route ${escapedEvent?.route_id}`);
  check("an encoded slash is refused", (await send(EDGE, { path: "/v1/orders%2f7" })).status === 400);
  check("an invalid percent escape is refused", (await raw(EDGE, [head(["GET /v1/%zz HTTP/1.1", HOST])])).status === 400);

  // Methods and pass-through.
  check("HEAD has the length and no body", await (async () => {
    const response = await send(EDGE, { method: "HEAD", path: "/media/photo" });
    return response.status === 200 && response.headers["content-length"] === String(2 * MIB) && response.bytes === 0;
  })());
  check("DELETE is forwarded (204)", (await send(EDGE, { method: "DELETE", path: "/v1/orders/7" })).status === 204);
  const redirect = await send(EDGE, { path: "/v1/_redirect" });
  check("a redirect is relayed, not followed", redirect.status === 307 && redirect.headers.location === "https://elsewhere.example/v1/orders");
  check("an upstream 500 is relayed", (await send(EDGE, { path: "/v1/_status/500" })).status === 500);
  check("an upstream 503 is relayed", (await send(EDGE, { path: "/v1/_status/503" })).status === 503);
  const reset = await send(EDGE, { path: "/v1/_reset" });
  check("an upstream that drops the connection is 502", reset.status === 502, `${reset.status} ${reset.error ?? ""}`);
  const hop = await send(EDGE, { path: "/v1/_hop" });
  check("hop-by-hop response headers are not relayed", hop.headers["proxy-authenticate"] === undefined && hop.headers["x-backend"] === "api", JSON.stringify(hop.headers));

  // What the backend receives.
  const received = await getJson(EDGE, "/v1/_received", {
    headers: { "x-forwarded-for": "203.0.113.9", "x-request-id": "client-id", connection: "x-drop-me", "x-drop-me": "1", "x-keep-me": "1", authorization: "Bearer lab" },
  });
  const seen = received.json?.headers ?? {};
  check("an untrusted client's X-Forwarded-For is replaced", seen["x-forwarded-for"] === "127.0.0.1", seen["x-forwarded-for"]);
  check("an untrusted client's request ID is replaced", seen["x-request-id"] !== "client-id" && seen["x-request-id"] === received.headers["x-request-id"], seen["x-request-id"]);
  check("X-Forwarded-Proto is https on the TLS listener", seen["x-forwarded-proto"] === "https");
  check("a header named in Connection is removed", seen["x-drop-me"] === undefined && seen["x-keep-me"] === "1");
  check("Authorization passes through", seen.authorization === "Bearer lab");
  const trusted = await getJson(INTERNAL, "/v1/_received", { headers: { "x-forwarded-for": "198.51.100.7", "x-forwarded-proto": "https", "x-request-id": "lb-7" } });
  const viaLb = trusted.json?.headers ?? {};
  check("a trusted proxy's X-Forwarded-For is extended", viaLb["x-forwarded-for"] === "198.51.100.7, 127.0.0.1", viaLb["x-forwarded-for"]);
  check("a trusted proxy's request ID is kept", viaLb["x-request-id"] === "lb-7" && trusted.headers["x-request-id"] === "lb-7");
  check("a trusted proxy's X-Forwarded-Proto is kept", viaLb["x-forwarded-proto"] === "https", viaLb["x-forwarded-proto"]);

  // Protocol edges, on a raw socket.
  const pipelined = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST]) + head(["GET /v1/orders/2 HTTP/1.1", HOST, "Connection: close"])]);
  check("two pipelined requests get two responses, in order", (pipelined.text.match(/HTTP\/1\.1 200/g) ?? []).length === 2 && pipelined.text.indexOf('"id":"1"') < pipelined.text.indexOf('"id":"2"'), pipelined.text.slice(0, 200));
  const old = await raw(EDGE, ["GET /v1/orders/1 HTTP/1.0\r\n\r\n"]);
  check("HTTP/1.0 without Host is served and the connection closes", old.status === 200 && old.error === null, `${old.status} ${old.error}`);
  const chunked = await raw(EDGE, [head(["POST /media/upload HTTP/1.1", HOST, "Transfer-Encoding: chunked", "Connection: close"]) + "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"]);
  check("a chunked upload arrives whole", chunked.status === 201 && chunked.text.includes('"bytes":11'), chunked.text.slice(-200));
  const expect = await raw(EDGE, [head(["POST /v1/orders HTTP/1.1", HOST, "Content-Length: 2", "Expect: 100-continue", "Connection: close"]), [300, "{}"]]);
  check("Expect: 100-continue ends in the final response", /HTTP\/1\.1 201/.test(expect.text), expect.text.slice(0, 160));
  note("Expect: 100-continue interim response", expect.text.startsWith("HTTP/1.1 100") ? "100 Continue sent" : "none sent; the client's body arrived anyway");

  const refused = [
    ["two different Content-Length values", head(["POST /v1/orders HTTP/1.1", HOST, "Content-Length: 4", "Content-Length: 5"]) + "abcd"],
    ["a negative Content-Length", head(["POST /v1/orders HTTP/1.1", HOST, "Content-Length: -1"])],
    ["a folded header line", "GET /v1/orders/1 HTTP/1.1\r\nHost: localhost\r\nX-Folded: a\r\n b\r\n\r\n"],
    ["a space before the header colon", head(["GET /v1/orders/1 HTTP/1.1", HOST, "X-Bad : 1"])],
    ["two Host headers", head(["GET /v1/orders/1 HTTP/1.1", HOST, "Host: other"])],
    ["no Host header on HTTP/1.1", head(["GET /v1/orders/1 HTTP/1.1"])],
    ["an absolute-form target", head(["GET http://evil.example/v1/orders/1 HTTP/1.1", HOST])],
    ["an unknown transfer coding", head(["POST /v1/orders HTTP/1.1", HOST, "Transfer-Encoding: gzip"])],
  ];
  for (const [name, bytes] of refused) {
    const response = await raw(EDGE, [bytes]);
    check(`${name} is refused with 400`, response.status === 400, `status ${response.status}, ${response.error ?? "closed"}`);
  }
  // Both framings at once is the classic smuggling input. The gateway may
  // refuse it, or use the chunked framing alone and close the connection
  // (ADR-0014); what it must never do is hand both to the backend.
  const both = await raw(EDGE, [head(["POST /v1/_received HTTP/1.1", HOST, "Content-Length: 4", "Transfer-Encoding: chunked"]) + "4\r\nabcd\r\n0\r\n\r\n" + head(["GET /v1/orders/99 HTTP/1.1", HOST])]);
  const bothSeen = both.status === 200 ? JSON.parse(both.text.slice(both.text.indexOf("{"), both.text.lastIndexOf("}") + 1).split("HTTP/1.1")[0]) : null;
  note("Content-Length together with Transfer-Encoding", both.status === 400 ? "refused with 400" : `accepted (${both.status}); the backend saw content-length ${bothSeen?.headers["content-length"] ?? "none"}, transfer-encoding ${bothSeen?.headers["transfer-encoding"] ?? "none"}, ${bothSeen?.body.bytes} body bytes`);
  check(
    "Content-Length with Transfer-Encoding never reaches the backend as two framings",
    both.status === 400 || (bothSeen !== null && !(bothSeen.headers["content-length"] && bothSeen.headers["transfer-encoding"]) && bothSeen.body.bytes === 4),
    both.text.slice(0, 300),
  );
  check("and the connection is closed afterwards, so nothing after it is read", !both.text.includes('"id":"99"'), "a second request on the same connection was answered");

  for (const [name, bytes, status] of [
    ["a WebSocket upgrade", head(["GET /v1/orders/1 HTTP/1.1", HOST, "Connection: Upgrade", "Upgrade: websocket"]), 501],
    ["CONNECT", head(["CONNECT example.com:443 HTTP/1.1", "Host: example.com:443"]), 405],
    ["TRACE", head(["TRACE /v1/orders/1 HTTP/1.1", HOST]), 405],
  ]) {
    const response = await raw(EDGE, [bytes]);
    check(`${name} is ${status}`, response.status === status, `status ${response.status}`);
  }

  // Limits on the request head and body.
  const bigHeader = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST, `X-Big: ${"a".repeat(20000)}`])]);
  check("a 20 KB header is 431", bigHeader.status === 431, `status ${bigHeader.status} ${bigHeader.error ?? ""}`);
  const manyHeaders = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST, ...Array.from({ length: 80 }, (_, index) => `X-H${index}: 1`)])]);
  check("80 headers (limit 64) is 431", manyHeaders.status === 431, `status ${manyHeaders.status}`);
  const longUrl = await raw(EDGE, [head([`GET /v1/orders/1?q=${"a".repeat(20000)} HTTP/1.1`, HOST])]);
  check("a 20 KB URL is refused (414 or 431)", longUrl.status === 414 || longUrl.status === 431, `status ${longUrl.status}`);
  note("status for an oversized URL", longUrl.status);
  const declared = await send(EDGE, { method: "POST", path: "/media/upload", body: Buffer.alloc(9 * MIB, 1) });
  check("a 9 MiB upload with a declared length is 413", declared.status === 413, `${declared.status} ${declared.error ?? ""}`);
  const streamed = await send(EDGE, { method: "POST", path: "/media/upload", chunked: true, body: Buffer.alloc(9 * MIB, 1) });
  check("a 9 MiB chunked upload is 413", streamed.status === 413, `${streamed.status} ${streamed.error ?? ""}`);
  const fits = Buffer.alloc(7 * MIB, 7);
  const upload = await getJson(EDGE, "/media/upload", { method: "POST", body: fits });
  check("a 7 MiB upload arrives intact", upload.status === 201 && upload.json?.sha256 === createHash("sha256").update(fits).digest("hex"));

  // TLS.
  const alpn = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST, "Connection: close"])], { tlsOptions: { ALPNProtocols: ["h2", "http/1.1"] } });
  check("ALPN selects http/1.1 when the client also offers h2", alpn.alpn === "http/1.1" && alpn.status === 200, `alpn ${alpn.alpn}`);
  note("TLS version negotiated by default", alpn.tlsVersion);
  const tls12 = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST, "Connection: close"])], { tlsOptions: { maxVersion: "TLSv1.2" } });
  check("TLS 1.2 is accepted", tls12.status === 200, `${tls12.status} ${tls12.error}`);
  const tls11 = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST])], { tlsOptions: { minVersion: "TLSv1.1", maxVersion: "TLSv1.1" } });
  check("TLS 1.1 is refused", tls11.status === 0 && tls11.error !== null, `${tls11.status} ${tls11.error}`);
  const plain = await raw(EDGE, [head(["GET /v1/orders/1 HTTP/1.1", HOST])], { plainOnTls: true });
  check("plain HTTP on the TLS port gets no HTTP answer", plain.status === 0, plain.text.slice(0, 60));

  // Admin.
  check("/livez and /readyz answer on the admin port", (await fetch(`${EDGE.admin}/livez`)).ok && (await fetch(`${EDGE.admin}/readyz`)).ok);
  check("the admin endpoints are not on the public port", (await send(EDGE, { path: "/stats" })).status === 404);
  check("the public routes are not on the admin port", (await fetch(`${EDGE.admin}/v1/restaurants`)).status === 404);
}

// ===========================================================================
// 3. Throughput and latency
// ===========================================================================

async function performanceBaseline(edge, internal) {
  section("3. Throughput and latency (one small GET, keep-alive)");
  const duration = quick ? 2000 : 6000;
  const concurrency = 64;
  const menu = () => ({ path: "/v1/restaurants", klass: "menu" });

  // Warm every path first, so connection setup is not in the numbers.
  for (const target of [API, INTERNAL, EDGE]) await load(target, { concurrency, durationMs: 500, pick: menu });

  const direct = (await load(API, { concurrency, durationMs: duration, pick: menu })).total;
  const viaPlain = (await load(INTERNAL, { concurrency, durationMs: duration, pick: menu })).total;
  const viaTls = (await load(EDGE, { concurrency, durationMs: duration, pick: menu })).total;
  note("direct to the backend", line(direct));
  note("through the gateway, plaintext", line(viaPlain));
  note("through the gateway, TLS", line(viaTls));
  note("added latency at p50, plaintext", ms(viaPlain.p50 - direct.p50));
  note("added latency at p99, plaintext", ms(viaPlain.p99 - direct.p99));
  note("throughput kept, plaintext", `${Math.round((viaPlain.rps / direct.rps) * 100)}% of direct`);
  note("throughput kept, TLS", `${Math.round((viaTls.rps / direct.rps) * 100)}% of direct`);
  note("caveat", "the load generator is single-threaded Node on the same machine; treat the numbers as relative");
  check("no request failed in the baseline runs", direct.errorCount + viaPlain.errorCount + viaTls.errorCount === 0 && Object.keys(viaTls.statuses).join() === "200" && Object.keys(viaPlain.statuses).join() === "200", `${line(viaPlain)} | ${line(viaTls)}`);
  if (viaPlain.p99 > Math.max(direct.p99 * 10, 50)) {
    finding("medium", "Tail latency through the gateway is far above the backend's", `p99 ${ms(viaPlain.p99)} through the gateway against ${ms(direct.p99)} direct`);
  }

  // A new connection for every request: the cost of accept and handshake.
  const fresh = (await load(EDGE, { concurrency: 16, durationMs: quick ? 1500 : 4000, keepAlive: false, pick: menu })).total;
  const freshPlain = (await load(INTERNAL, { concurrency: 16, durationMs: quick ? 1500 : 4000, keepAlive: false, pick: menu })).total;
  note("a new TLS connection per request", line(fresh));
  note("a new plaintext connection per request", line(freshPlain));
  check("connection churn loses no request", fresh.errorCount === 0 && freshPlain.errorCount === 0 && Object.keys(fresh.statuses).join() === "200", `${line(fresh)} | ${line(freshPlain)}`);

  note("gateway memory after the baseline", `edge ${mib(memory(edge.child.pid))}, internal ${mib(memory(internal.child.pid))}`);
  return { direct, viaPlain, viaTls, fresh };
}

// ===========================================================================
// 4. A realistic traffic mix
// ===========================================================================

async function mixedLoad(edge) {
  section("4. A realistic traffic mix on the TLS edge");
  const photo = Buffer.alloc(200 * 1024, 3);
  const order = Buffer.from(JSON.stringify({ restaurant: "r-3", items: [{ sku: "pad-thai", qty: 2 }] }));
  const mix = [
    [55, () => ({ path: "/v1/restaurants", klass: "browse menus" })],
    [15, () => ({ path: `/v1/orders/${1 + Math.floor(Math.random() * 500)}`, klass: "order status" })],
    [10, () => ({ method: "POST", path: "/v1/orders", body: order, headers: { "content-type": "application/json" }, klass: "place order" })],
    [8, () => ({ path: "/quote?basket=42", klass: "price quote" })],
    [5, () => ({ path: "/partner/menu", klass: "partner API (TLS upstream)" })],
    [4, () => ({ path: "/media/small", klass: "thumbnail download" })],
    [3, () => ({ method: "POST", path: "/media/upload", body: photo, klass: "photo upload (200 KiB)" })],
  ];
  const wheel = mix.flatMap(([weight, make]) => Array.from({ length: weight }, () => make));
  const pick = () => wheel[Math.floor(Math.random() * wheel.length)]();

  await send(PRICING, { path: "/quote/_peak" });
  const before = await stats(EDGE);
  const eventsBefore = edge.events.length;
  const memoryBefore = memory(edge.child.pid);

  // Thirty couriers are being tracked while the rest of the traffic runs.
  const streams = Promise.all(Array.from({ length: 30 }, () => send(EDGE, { path: "/track/trip", keep: true, timeoutMs: 30000 })));
  const result = await load(EDGE, { concurrency: 100, durationMs: quick ? 3000 : 10000, pick });
  const tracked = await streams;
  await sleep(500);

  note("all traffic", line(result.total));
  for (const [klass, summary] of Object.entries(result.classes)) note(`  ${klass}`, line(summary));
  const complete = tracked.filter((stream) => stream.status === 200 && (stream.text.match(/"seq":/g) ?? []).length === 40 && stream.text.includes("event: done")).length;
  check("all 30 tracking streams delivered every event during the load", complete === 30, `${complete} of 30 complete`);

  for (const [klass, summary] of Object.entries(result.classes)) {
    const allowed = klass === "price quote" ? ["200", "503"] : klass === "place order" || klass.startsWith("photo") ? ["201"] : ["200"];
    const unexpected = Object.keys(summary.statuses).filter((status) => !allowed.includes(status));
    check(`${klass}: only ${allowed.join(" or ")}, no transport errors`, unexpected.length === 0 && summary.errorCount === 0, line(summary));
  }
  const peak = (await getJson(PRICING, "/quote/_peak")).json?.peak;
  check("pricing never ran more than its 8 slots", peak <= 8, `peak ${peak}`);
  note("pricing peak concurrency", peak);
  const quotes = result.classes["price quote"];
  if (quotes) note("quotes turned away at capacity", `${quotes.statuses["503"] ?? 0} of ${quotes.requests}`);

  const after = await stats(EDGE);
  const sent = result.total.requests + tracked.length;
  const counted = after.requests_total - before.requests_total;
  const logged = edge.events.length - eventsBefore;
  check("the gateway counted exactly the requests the clients sent", counted === sent, `clients sent ${sent}, gateway counted ${counted}`);
  check("there is one access-log line per request", logged === sent, `clients sent ${sent}, log has ${logged} lines`);
  check("no log line was dropped", after.log_drops_total === 0, `log_drops_total ${after.log_drops_total}`);
  const memoryAfter = memory(edge.child.pid);
  note("gateway memory", `${mib(memoryBefore)} before, ${mib(memoryAfter)} after`);
  return result;
}

// ===========================================================================
// 5. Abuse: floods, slow clients, big bodies
// ===========================================================================

async function abuse(edge, internal) {
  section("5. Abuse: floods, slow clients, big bodies");

  // 5a. A burst far above an upstream's capacity.
  await send(PRICING, { path: "/quote/_peak" });
  const burst = await Promise.all(Array.from({ length: 40 }, () => send(EDGE, { path: "/quote?burst" })));
  const served = burst.filter((r) => r.status === 200).length;
  const turnedAway = burst.filter((r) => r.status === 503);
  const peak = (await getJson(PRICING, "/quote/_peak")).json?.peak;
  check("a burst of 40 quotes: exactly 8 run, 32 are 503", served === 8 && turnedAway.length === 32, `${served} served, ${turnedAway.length} turned away, ${burst.filter((r) => r.error).length} errors`);
  check("every 503 has Retry-After and comes back quickly", turnedAway.every((r) => r.headers["retry-after"] !== undefined && r.ms < 1000), `slowest ${ms(Math.max(0, ...turnedAway.map((r) => r.ms)))}`);
  check("the upstream saw at most 8 at once", peak === 8, `peak ${peak}`);

  // 5b. More idle connections than `max_connections`.
  const flood = [];
  let closedByGateway = 0;
  for (let index = 0; index < 600; index += 1) {
    const socket = net.connect({ host: INTERNAL.host, port: INTERNAL.port });
    socket.on("error", () => {});
    socket.on("close", () => (closedByGateway += 1));
    flood.push(socket);
  }
  await sleep(700);
  const during = await send(INTERNAL, { path: "/v1/orders/1", timeoutMs: 1500 });
  note("600 idle connections (limit 400): a real request meanwhile", during.status === 200 ? `served in ${ms(during.ms)}` : `not served (${during.error ?? during.status})`);
  if (during.status !== 200) {
    finding("medium", "Idle connections can occupy every connection slot", `With 600 connections open and silent, a normal request got ${during.error ?? during.status}. Slots come back only when client_header (2 s) expires; there is no per-address limit.`);
  }
  await sleep(2600);
  note("idle connections closed by the gateway after client_header", `${closedByGateway} of 600 within about 3.3 s`);
  const after = await send(INTERNAL, { path: "/v1/orders/1", timeoutMs: 3000 });
  check("the gateway serves again once the idle connections time out", after.status === 200, `${after.status} ${after.error ?? ""}`);
  check("silent connections are closed at client_header", closedByGateway >= 400, `${closedByGateway} closed`);
  for (const socket of flood) socket.destroy();
  await sleep(300);

  // 5c. Request heads that trickle in, one byte at a time.
  const slow = await Promise.all(
    Array.from({ length: 50 }, () =>
      raw(INTERNAL, ["GET /v1/orders/1 HTTP/1.1\r\nHost: localhost\r\nX-Slow: ", ...Array.from({ length: 14 }, () => [400, "a"])], { timeoutMs: 8000 }),
    ),
  );
  const slowest = Math.max(...slow.map((r) => r.ms));
  check("50 trickling request heads are all cut at client_header, however slowly they drip", slow.every((r) => r.error !== "still open") && slowest < 3500, `slowest closed after ${ms(slowest)}`);
  note("trickling heads: what the client got", [...new Set(slow.map((r) => (r.status ? `status ${r.status}` : "connection closed")))].join(", "));
  const handshake = await raw(EDGE, [], { plainOnTls: true, timeoutMs: 6000 });
  check("a TLS handshake that never starts is cut at client_header", handshake.error !== "still open" && handshake.ms < 3500, `closed after ${ms(handshake.ms)}`);

  // 5d. A body that starts and then stalls.
  const stalled = await raw(EDGE, [head(["POST /media/upload HTTP/1.1", HOST, "Content-Length: 100000"]) + "x".repeat(10)], { timeoutMs: 9000 });
  check("an upload that stalls is cut at read_idle (3 s)", stalled.error !== "still open" && stalled.ms > 2500 && stalled.ms < 5500, `closed after ${ms(stalled.ms)}, status ${stalled.status}`);
  note("stalled upload: what the client got", stalled.status ? `status ${stalled.status}` : "connection closed without a response");
  if (stalled.status === 400) {
    finding("low", "An upload that is too slow is answered like a malformed request", "The client got 400 \"the request could not be understood\" and the log says status 400, outcome client_timeout. Nothing tells the client or the operator that read_idle expired; 408 with its own outcome would. The runbook says the request fails before a response.");
  }

  // 5e. A client that asks for 48 MiB and never reads it. A socket that is
  // not being read does not see the other side close it, so the evidence is
  // the gateway's own log line, and what is left to read afterwards.
  const memoryBefore = memory(edge.child.pid);
  const unreadFrom = edge.events.length;
  // 5d's stalled upload shares this route -- `methods` covers GET and POST
  // alike -- and the gateway writes its access-log line when the request
  // finishes, which can be after `unreadFrom` is sampled. Matching the route
  // alone would then pick up that POST instead of this GET. Used by 5e and 5h,
  // both of which are GETs for /media/video. See #440.
  const isMediaGet = (event) => event.route_id === "media" && event.method === "GET";
  const unread = await new Promise((resolve) => {
    let received = 0;
    let peakMemory = memoryBefore;
    const socket = tls.connect({ host: EDGE.host, port: EDGE.port, ca, servername: "localhost" }, () => {
      socket.write(head(["GET /media/video HTTP/1.1", HOST]));
      socket.pause();
    });
    const probe = setInterval(() => (peakMemory = Math.max(peakMemory ?? 0, memory(edge.child.pid) ?? 0)), 400);
    const finish = () => {
      clearInterval(probe);
      socket.destroy();
      resolve({ received, peakMemory });
    };
    socket.on("data", (chunk) => (received += chunk.length));
    socket.on("close", finish);
    socket.on("error", finish);
    // Read again only once the gateway has given up, or after 9 s. Closing a
    // connection whose socket is full can itself wait for write_idle, so the
    // log line may come one deadline after the response stopped.
    const waitForCut = setInterval(() => {
      if (edge.events.slice(unreadFrom).some(isMediaGet)) {
        clearInterval(waitForCut);
        socket.resume();
      }
    }, 100);
    setTimeout(() => {
      clearInterval(waitForCut);
      socket.resume();
    }, 9000);
    setTimeout(finish, 13000);
  });
  const cut = edge.events.slice(unreadFrom).find(isMediaGet);
  check("a client that never reads its download is cut by write_idle (3 s), within two deadlines", cut?.outcome === "client_abort" && cut.duration_ms > 2500 && cut.duration_ms < 7500, JSON.stringify(cut));
  if (cut && cut.duration_ms > 4500) {
    finding("low", "Closing a connection after write_idle can take a second write_idle", `The response stopped after 3 s but the request was not finished until ${cut.duration_ms} ms: the close has to write too, and waits on the same full socket.`);
  }
  // What is left to read is not the gateway's to decide: `pause()` on a Node
  // TLS socket stops the JS stream, not always the reading and decrypting
  // underneath it, so a fast machine can have the whole body sitting in the
  // client's own buffers while the gateway thinks it is blocked. On Linux
  // runners this has gone from a few hundred KiB to the entire 48 MiB between
  // runs. The property that is the gateway's own, that it does not hold the
  // body in memory, is the next check.
  note("left to read after the cut", `${mib(unread.received / MIB)} (the client's buffers, not the gateway's)`);
  if (unread.received > 8 * MIB) {
    finding("low", "The client had buffered most of the download when the gateway was cut off", `${mib(unread.received / MIB)} arrived after the cut. The gateway streamed it: see the memory check below. A client that buffers this much defeats the purpose of pausing, so read this figure as the client's, and the memory figure as the gateway's.`);
  }
  note("unread download", `cut after ${cut?.duration_ms} ms; the gateway logged ${cut?.bytes_out} bytes out of ${48 * MIB}`);
  const grew = unread.peakMemory !== null && memoryBefore !== null ? unread.peakMemory - memoryBefore : null;
  note("memory while 48 MiB waited on a client that does not read", grew === null ? "unknown" : `grew by ${grew.toFixed(1)} MiB (peak ${mib(unread.peakMemory)})`);
  check("an unread download is not buffered in memory", grew === null || grew < 24, `grew ${grew?.toFixed(1)} MiB`);

  // 5f. A large download, read normally.
  const beforeDownload = memory(edge.child.pid);
  const video = await send(EDGE, { path: "/media/video", timeoutMs: 60000 });
  const afterDownload = memory(edge.child.pid);
  check("a 48 MiB download arrives complete", video.status === 200 && video.bytes === 48 * MIB, `${video.status}, ${video.bytes} bytes, ${video.error ?? ""}`);
  note("48 MiB download through TLS", `${ms(video.ms)}, ${((video.bytes / MIB) / (video.ms / 1000)).toFixed(0)} MiB/s, gateway memory ${mib(beforeDownload)} to ${mib(afterDownload)}`);
  const chunkedVideo = await send(EDGE, { path: "/media/video?chunked", timeoutMs: 60000 });
  check("the same download without a length (chunked) arrives complete", chunkedVideo.status === 200 && chunkedVideo.bytes === 48 * MIB, `${chunkedVideo.bytes} bytes`);
  const direct = await send({ secure: false, host: "127.0.0.1", port: 5004 }, { path: "/media/video", timeoutMs: 60000 });
  note("48 MiB download direct from the backend", `${ms(direct.ms)}, ${((direct.bytes / MIB) / (direct.ms / 1000)).toFixed(0)} MiB/s`);

  // 5g. Many event streams at once.
  const many = await Promise.all(Array.from({ length: 200 }, () => send(EDGE, { path: "/track/short", keep: true, timeoutMs: 20000 })));
  const whole = many.filter((r) => r.status === 200 && (r.text.match(/"seq":/g) ?? []).length === 10).length;
  check("200 concurrent event streams all complete", whole === 200, `${whole} of 200; ${JSON.stringify([...new Set(many.map((r) => r.error ?? r.status))])}`);
  const firstEvents = many.map((r) => r.firstByteMs ?? 0).sort((a, b) => a - b);
  note("time to the first event across 200 streams", `p50 ${ms(percentile(firstEvents, 0.5))}, max ${ms(firstEvents.at(-1))}`);
  await sleep(300);
  check("the backend has no stream left open afterwards", (await getJson(TRACKING, "/_open")).json?.open === 0);

  // 5h. A client that leaves in the middle of a download.
  const eventsBefore = edge.events.length;
  await new Promise((resolve) => {
    const request = https.get({ host: EDGE.host, port: EDGE.port, path: "/media/video", ca, agent: false }, (response) => {
      let bytes = 0;
      response.on("data", (chunk) => {
        bytes += chunk.length;
        if (bytes > MIB) request.destroy();
      });
      response.on("close", resolve);
    });
    request.on("error", resolve);
  });
  await sleep(600);
  const abandoned = edge.events.slice(eventsBefore).find(isMediaGet);
  check("a download the client abandons is logged as client_abort", abandoned?.outcome === "client_abort", JSON.stringify(abandoned));
}

// ===========================================================================
// 6. Faults: a backend restart, stale pooled connections
// ===========================================================================

async function faults(edge, kitchenHolder) {
  section("6. Faults: a backend restart, stale pooled connections");

  // 6a. The kitchen service is killed and restarted under load.
  const timeline = [];
  const started = performance.now();
  let running = true;
  const workers = Promise.all(
    Array.from({ length: 6 }, async () => {
      const agent = new https.Agent({ keepAlive: true });
      while (running) {
        const response = await send(EDGE, { path: "/kitchen/status", agent, timeoutMs: 10000 });
        timeline.push({ at: performance.now() - started, status: response.status, ms: response.ms, error: response.error });
        await sleep(20);
      }
      agent.destroy();
    }),
  );
  await sleep(1500);
  const killedAt = performance.now() - started;
  kitchenHolder.child.kill();
  await sleep(2500);
  kitchenHolder.child = await startNode("services.mjs", ["kitchen"]);
  const restartedAt = performance.now() - started;
  await sleep(quick ? 3500 : 5000);
  running = false;
  await workers;

  const before = timeline.filter((t) => t.at < killedAt);
  const down = timeline.filter((t) => t.at >= killedAt + 100 && t.at < restartedAt && t.at - t.ms >= killedAt);
  const firstGood = timeline.filter((t) => t.at > restartedAt && t.status === 200).sort((a, b) => a.at - b.at)[0];
  const lastBad = timeline.filter((t) => t.status !== 200).sort((a, b) => b.at - a.at)[0];
  check("before the restart every request is 200", before.every((t) => t.status === 200), JSON.stringify(before.filter((t) => t.status !== 200).slice(0, 3)));
  const downStatuses = [...new Set(down.map((t) => t.error ?? t.status))];
  check("while the backend is down the answer is 502 or 504, never a hang or a reset", down.length > 0 && down.every((t) => t.status === 502 || t.status === 504), JSON.stringify(downStatuses));
  const failureTimes = down.map((t) => t.ms).sort((a, b) => a - b);
  note("answers while the backend was down", `${down.length} requests, ${JSON.stringify(downStatuses)}, each took p50 ${ms(percentile(failureTimes, 0.5))}, max ${ms(failureTimes.at(-1) ?? 0)}`);
  if (percentile(failureTimes, 0.5) > 1000) {
    finding(windows ? "low" : "medium", "A dead backend is slow to fail", `Each request to the stopped service took about ${ms(percentile(failureTimes, 0.5))} to fail${windows ? " (Windows reports a refused loopback connection after about 2 s)" : ""}. There is no health state: every request tries the dead target again.`);
  }
  check("after the restart requests succeed again", firstGood !== undefined, "no 200 after the restart");
  if (firstGood) note("recovery", `first 200 arrived ${ms(firstGood.at - restartedAt)} after the service was back; last failure ended ${ms(Math.max(0, (lastBad?.at ?? 0) - restartedAt))} after`);

  // 6b. An upstream that closes idle connections after 200 ms.
  const beforeRetries = (await stats(EDGE)).retries_total;
  const agent = new https.Agent({ keepAlive: true });
  const gets = [];
  for (let index = 0; index < 15; index += 1) {
    gets.push(await send(EDGE, { path: "/legacy/ping", agent }));
    await sleep(230 + (index % 4) * 15);
  }
  const posts = [];
  for (let index = 0; index < 15; index += 1) {
    posts.push(await send(EDGE, { method: "POST", path: "/legacy/ping", body: Buffer.from("{}"), agent }));
    await sleep(230 + (index % 4) * 15);
  }
  agent.destroy();
  const retries = (await stats(EDGE)).retries_total - beforeRetries;
  const failedGets = gets.filter((r) => r.status !== 200).length;
  const failedPosts = posts.filter((r) => r.status !== 200);
  check("GETs to an upstream that closes idle connections all succeed", failedGets === 0, `${failedGets} of 15 failed`);
  note("stale pooled connections", `${retries} retried transparently; ${failedPosts.length} of 15 POSTs failed (${JSON.stringify([...new Set(failedPosts.map((r) => r.status))])})`);
  if (failedPosts.length > 0) {
    finding("medium", "A POST can fail when the upstream closed the pooled connection", `${failedPosts.length} of 15 POSTs got ${[...new Set(failedPosts.map((r) => r.status))].join("/")} from an upstream whose keep-alive (200 ms) is shorter than the gateway's pool idle time. Only idempotent methods are retried, by design; the pool's idle timeout is not configurable.`);
  }
}

// ===========================================================================
// 7. Drain, and whether everything adds up
// ===========================================================================

async function consistency(edge, internal, baseline) {
  section("7. Whether counters, log and memory agree");
  await sleep(800);
  for (const [name, gateway, target] of [["edge", edge, EDGE], ["internal", internal, INTERNAL]]) {
    const snapshot = await stats(target);
    const outcomes = snapshot.outcomes.reduce((sum, entry) => sum + entry.count, 0);
    check(`${name}: every counted request has an outcome`, outcomes === snapshot.requests_total, `requests_total ${snapshot.requests_total}, outcomes sum to ${outcomes}`);
    check(`${name}: every counted request has a log line`, gateway.events.length === snapshot.requests_total, `requests_total ${snapshot.requests_total}, log lines ${gateway.events.length}`);
    check(`${name}: no log line was dropped`, snapshot.log_drops_total === 0);
    check(`${name}: still ready`, snapshot.ready === true);
    note(`${name}: outcomes`, snapshot.outcomes.filter((entry) => entry.count > 0).map((entry) => `${entry.outcome} ${entry.count}`).join(", "));
    note(`${name}: memory at the end`, mib(memory(gateway.child.pid)));
    const fds = descriptors(gateway.child.pid);
    if (fds !== null) {
      note(`${name}: open file descriptors at the end`, fds);
      // Idle upstream connections stay pooled for 90 s, so this is not zero;
      // it can never exceed what the limits allow to be open at once.
      check(`${name}: open file descriptors are within max_connections + max_in_flight`, fds < 400 + 256 + 40, `${fds} descriptors open with no traffic`);
    }
  }
  // Memory must follow what is open now, not everything that ever connected.
  const churned = quick ? 8000 : 30000;
  const settle = async () => {
    await load(INTERNAL, { concurrency: 32, durationMs: 1500, keepAlive: false, pick: () => ({ path: "/v1/orders/1", klass: "churn" }) });
    await sleep(500);
    return memory(internal.child.pid);
  };
  const memoryStart = await settle();
  let opened = 0;
  await Promise.all(
    Array.from({ length: 32 }, async () => {
      while (opened < churned) {
        opened += 1;
        await send(INTERNAL, { path: "/v1/orders/1" });
      }
    }),
  );
  await sleep(500);
  const memoryEnd = memory(internal.child.pid);
  if (memoryStart !== null && memoryEnd !== null) {
    const perConnection = ((memoryEnd - memoryStart) * 1024) / churned;
    note(`memory across ${churned} connections opened and closed`, `${mib(memoryStart)} to ${mib(memoryEnd)} (${perConnection.toFixed(2)} KiB per connection)`);
    check("memory does not grow with the number of connections ever accepted", perConnection < 0.5, `${perConnection.toFixed(2)} KiB kept per closed connection`);
  }

  const internalFields = internal.events.at(-1) ?? {};
  check("log lines carry no path, query or header", !Object.keys(internalFields).some((key) => /path|query|header|uri|url/i.test(key)), Object.keys(internalFields).join(","));

  // One more baseline run: the gateway should be as fast as it was at the start.
  // This client is the slower side of the pair, so a single pass measures Node
  // more than the gateway: on a shared CI runner two passes a second apart have
  // differed by half. Take the best of two, treat a moderate drop as a finding,
  // and fail only on a collapse, which no amount of client noise explains.
  const passes = [];
  for (let pass = 0; pass < 2; pass += 1) {
    passes.push((await load(EDGE, { concurrency: 64, durationMs: quick ? 1500 : 4000, pick: () => ({ path: "/v1/restaurants", klass: "menu" }) })).total);
  }
  const again = passes.reduce((best, pass) => (pass.rps > best.rps ? pass : best));
  const errors = passes.reduce((total, pass) => total + pass.errorCount, 0);
  note("the TLS baseline again, after everything", line(again));
  note("both passes", passes.map((pass) => `${pass.rps}/s`).join(", "));
  check("the gateway still answers every request after the fault scenarios", errors === 0, `${errors} errors across two passes`);
  check("throughput after the fault scenarios has not collapsed", again.rps > baseline.viaTls.rps * 0.4, `${again.rps}/s now, ${baseline.viaTls.rps}/s at the start`);
  if (again.rps < baseline.viaTls.rps * 0.6) {
    finding("low", "Throughput after the fault scenarios is below the first run", `${again.rps}/s against ${baseline.viaTls.rps}/s at the start, best of two passes. The Node client in this harness tops out well below the gateway, so suspect the client or the machine first; oha against the plain listener is the measurement to trust.`);
  }

  // Drain: stop the gateway while quotes are in flight.
  if (windows) {
    note("drain under load", "not run on Windows: Node cannot send the console control event (covered by tests/windows_process_tests.rs)");
    return;
  }
  const inFlight = Promise.all(Array.from({ length: 8 }, () => send(EDGE, { path: "/quote?drain" })));
  await sleep(50);
  edge.child.kill("SIGTERM");
  const results = await inFlight;
  const exit = await Promise.race([edge.exit, sleep(10000).then(() => null)]);
  check("requests in flight at SIGTERM still complete", results.every((r) => r.status === 200), JSON.stringify(results.map((r) => r.error ?? r.status)));
  check("the gateway exits 0 after draining", exit?.code === 0, JSON.stringify(exit));
  const late = await send(EDGE, { path: "/v1/orders/1", timeoutMs: 2000 });
  check("a new connection after the drain is refused", late.status === 0, `${late.status}`);
}

// ===========================================================================

function writeReport(elapsedSeconds) {
  const report = { binary, platform: process.platform, quick, elapsedSeconds, passed, failed, findings, sections };
  writeFileSync("report.json", `${JSON.stringify(report, null, 2)}\n`);
  const out = [`# connduit lab report`, "", `${passed} checks passed, ${failed} failed, ${findings.length} findings. Platform ${process.platform}, ${elapsedSeconds} s${quick ? ", quick mode" : ""}.`, ""];
  if (findings.length > 0) {
    out.push("## Findings", "", "| Severity | Finding | Detail |", "|---|---|---|");
    for (const item of findings) out.push(`| ${item.severity} | ${item.title} | ${item.detail.replaceAll("|", "/").replaceAll("\n", " ")} |`);
    out.push("");
  }
  for (const part of sections) {
    out.push(`## ${part.title}`, "");
    for (const item of part.checks.filter((c) => !c.ok)) out.push(`- **FAILED:** ${item.name} (${item.detail})`);
    if (part.rows.length > 0) {
      out.push("", "| Measurement | Value |", "|---|---|");
      for (const [label, value] of part.rows) out.push(`| ${label.trim()} | ${value.replaceAll("|", "/")} |`);
    }
    out.push("", `${part.checks.filter((c) => c.ok).length} of ${part.checks.length} checks passed.`, "");
  }
  writeFileSync("report.md", `${out.join("\n")}\n`);
}

const began = Date.now();
let exitCode = 1;
try {
  commandLine();

  await startNode("services.mjs");
  const kitchenHolder = { child: await startNode("services.mjs", ["kitchen"]) };
  const edge = await startGateway("connduit.toml", EDGE);
  const internal = await startGateway("connduit.internal.toml", INTERNAL);

  section("1b. A second instance on ports that are taken");
  const clash = spawnSync(binary, ["--config", "connduit.toml"], { encoding: "utf8", timeout: 8000 });
  check("a second gateway on the same ports exits with an error", clash.status !== null && clash.status !== 0, `exit ${clash.status}, signal ${clash.signal}`);
  note("message", `${clash.stdout ?? ""}${clash.stderr ?? ""}`.trim().split("\n").at(-1)?.slice(0, 220) ?? "");

  await behaviour(edge);
  const baseline = await performanceBaseline(edge, internal);
  await mixedLoad(edge);
  await abuse(edge, internal);
  await faults(edge, kitchenHolder);
  await consistency(edge, internal, baseline);

  const elapsed = Math.round((Date.now() - began) / 1000);
  writeReport(elapsed);
  console.log(`\n${passed} passed, ${failed} failed, ${findings.length} findings, ${elapsed} s. Report: report.md, report.json`);
  exitCode = failed;
} catch (error) {
  console.error(`\nthe lab stopped: ${error.stack ?? error}`);
} finally {
  stopAll();
}
process.exit(exitCode);
