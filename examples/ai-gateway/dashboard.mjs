// Starts the whole demo and serves its analytics page.
//
//   node dashboard.mjs [path-to-connduit] [--traffic]
//
// It starts the mock providers and the gateway, reads the gateway's log (one
// JSON line per request) and its /stats endpoint, and serves a page at
// http://127.0.0.1:9912 that shows which gateway features are in use and what
// each one did. `--traffic` sends the demo traffic once at start; the page has
// a button for the same thing.
//
// Everything on the page comes from three sources, and nothing is simulated:
//   1. the gateway's access log, read from its standard output;
//   2. the gateway's admin endpoints, /stats and /readyz;
//   3. what the mock providers received, which is what the gateway sent.

import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import http from "node:http";
import { dirname } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

import { startProviders } from "./providers.mjs";
import { DEMO_KEY, SPOOFED_ADDRESS, SPOOFED_REQUEST_ID, runTraffic } from "./traffic.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const ADMIN = "http://127.0.0.1:9911";
const DASHBOARD_PORT = 9912;
const KEEP = 2000;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function percentile(sorted, fraction) {
  if (sorted.length === 0) return null;
  return sorted[Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1)];
}

/**
 * The gateway's features, each with the configuration that turns it on and a
 * function that finds its evidence in what was observed. `evidence` returns
 * `[count, sentence]`; a count of zero means "not seen yet".
 */
const FEATURES = [
  {
    id: "tls-listener",
    group: "Edge",
    title: "TLS at the listener",
    config: "[listeners.tls] certificate, private_key",
    evidence: ({ received }) => {
      const n = received.filter((r) => r.forwardedProto === "https").length;
      return [n, `${n} calls reached a provider marked X-Forwarded-Proto: https.`];
    },
  },
  {
    id: "routing",
    group: "Routing",
    title: "Routes by exact path and by prefix",
    config: "[[routes]] match.path_type, match.path",
    evidence: ({ events }) => {
      const routes = new Set(events.filter((e) => e.route_id !== "-").map((e) => e.route_id));
      return [routes.size, `${routes.size} of 7 routes matched at least one call.`];
    },
  },
  {
    id: "not-found",
    group: "Routing",
    title: "No catch-all: an unknown path is refused",
    config: "no route matches",
    evidence: ({ outcome }) => [
      outcome("route_not_found"),
      `${outcome("route_not_found")} calls answered 404 by the gateway; no provider was contacted.`,
    ],
  },
  {
    id: "method",
    group: "Routing",
    title: "Method allow-list per route",
    config: '[[routes]] methods = ["POST"]',
    evidence: ({ outcome }) => [
      outcome("method_not_allowed"),
      `${outcome("method_not_allowed")} calls answered 405 with an Allow header.`,
    ],
  },
  {
    id: "host",
    group: "Routing",
    title: "Malformed requests stop at the edge",
    config: "always on",
    evidence: ({ outcome }) => [
      outcome("bad_request"),
      `${outcome("bad_request")} requests answered 400 (for example, HTTP/1.1 without Host).`,
    ],
  },
  {
    id: "strip-prefix",
    group: "Routing",
    title: "Prefix removed before forwarding",
    config: "[routes.rewrite] strip_prefix = true",
    evidence: ({ received }) => {
      const n = received.filter(
        (r) => r.provider === "local" && r.path === "/v1/chat/completions",
      ).length;
      return [n, `${n} calls to /local/v1/chat/completions arrived at the local model as /v1/chat/completions.`];
    },
  },
  {
    id: "upstream-tls",
    group: "Providers",
    title: "TLS to a provider, verified against a private CA",
    config: 'targets.url = "https://…", ca_file',
    evidence: ({ events }) => {
      const n = events.filter((e) => e.upstream_id === "messages" && e.outcome === "forwarded").length;
      return [n, `${n} calls forwarded over verified TLS to the messages provider.`];
    },
  },
  {
    id: "upstream-tls-refused",
    group: "Providers",
    title: "An unverifiable provider is refused",
    config: "https target without a matching ca_file",
    evidence: ({ outcome }) => [
      outcome("upstream_tls"),
      `${outcome("upstream_tls")} calls answered 502: the certificate could not be verified, and verification cannot be turned off.`,
    ],
  },
  {
    id: "passthrough",
    group: "Providers",
    title: "Provider errors pass through unchanged",
    config: "always on",
    evidence: ({ events }) => {
      const n = events.filter((e) => e.status === 429 && e.outcome === "forwarded").length;
      return [n, `${n} provider rate-limit answers (429) relayed to the application as sent.`];
    },
  },
  {
    id: "streaming",
    group: "Providers",
    title: "Token streams relayed as they arrive",
    config: "always on (no response buffering)",
    evidence: ({ events }) => {
      const streamed = events.filter(
        (e) =>
          e.outcome === "forwarded" &&
          e.upstream_ttfb_ms !== undefined &&
          e.duration_ms - e.upstream_ttfb_ms >= 200,
      );
      const last = streamed.at(-1);
      const detail =
        last === undefined
          ? ""
          : ` Latest: first byte after ${last.upstream_ttfb_ms} ms, then ${last.duration_ms - last.upstream_ttfb_ms} ms of streaming.`;
      return [streamed.length, `${streamed.length} responses kept streaming long after their first byte.${detail}`];
    },
  },
  {
    id: "dead-provider",
    group: "Providers",
    title: "A provider that is down",
    config: 'timeouts.upstream_connect = "5s"',
    evidence: ({ outcome }) => [
      outcome("upstream_connect") + outcome("upstream_connect_timeout"),
      `${outcome("upstream_connect") + outcome("upstream_connect_timeout")} calls answered 502 or 504 because nothing accepted the connection.`,
    ],
  },
  {
    id: "retry",
    group: "Providers",
    title: "One retry on a stale pooled connection",
    config: "always on, idempotent methods only",
    optional: true,
    evidence: ({ stats }) => [
      stats?.retries_total ?? 0,
      `${stats?.retries_total ?? 0} calls retried once on a fresh connection. Depends on timing, so it may stay at zero.`,
    ],
  },
  {
    id: "body-limit",
    group: "Limits",
    title: "Prompt size cap",
    config: 'limits.max_request_body = "256KiB"',
    evidence: ({ outcome }) => [
      outcome("payload_too_large"),
      `${outcome("payload_too_large")} oversized prompts answered 413 before any provider was billed for them.`,
    ],
  },
  {
    id: "capacity",
    group: "Limits",
    title: "Concurrency cap per provider",
    config: 'upstreams.max_in_flight = 2, queue_wait = "100ms"',
    evidence: ({ outcome }) => [
      outcome("capacity_exceeded"),
      `${outcome("capacity_exceeded")} calls answered 503 with Retry-After while both GPU slots were busy.`,
    ],
  },
  {
    id: "ttfb",
    group: "Limits",
    title: "Deadline for the first byte",
    config: 'timeouts.upstream_ttfb = "3s"',
    evidence: ({ outcome }) => [
      outcome("upstream_timeout"),
      `${outcome("upstream_timeout")} calls answered 504 because the provider had not started answering in time.`,
    ],
  },
  {
    id: "idle",
    group: "Limits",
    title: "Silent streams are cut",
    config: 'timeouts.read_idle = "3s"',
    evidence: ({ outcome }) => [
      outcome("upstream_abort"),
      `${outcome("upstream_abort")} streams ended by the gateway after the provider went silent mid-answer.`,
    ],
  },
  {
    id: "request-id",
    group: "Trust and tracing",
    title: "One request ID from log line to provider",
    config: "always on",
    evidence: ({ events, received }) => {
      const logged = new Set(events.map((e) => e.request_id));
      const n = received.filter((r) => logged.has(r.requestId)).length;
      return [n, `${n} of ${received.length} provider requests carried the same X-Request-Id as the gateway's log line.`];
    },
  },
  {
    id: "untrusted-client",
    group: "Trust and tracing",
    title: "Client-supplied forwarding headers are replaced",
    config: "listeners.trusted_proxies = []",
    evidence: ({ received }) => {
      const attempts = received.filter((r) => r.demoCase === "spoof");
      const believed = attempts.filter(
        (r) => r.forwardedFor.includes(SPOOFED_ADDRESS) || r.requestId === SPOOFED_REQUEST_ID,
      ).length;
      return [
        believed === 0 ? attempts.length : 0,
        `${attempts.length} calls claimed a false address and request ID; ${believed} reached a provider with them.`,
      ];
    },
  },
  {
    id: "credentials",
    group: "Trust and tracing",
    title: "API keys pass through and stay out of the log",
    config: "always on",
    evidence: ({ received, keyInLog, logLines }) => {
      const n = received.filter((r) => r.authorization === `Bearer ${DEMO_KEY}`).length;
      return [
        keyInLog === 0 ? n : 0,
        `${n} calls delivered the application's key to a provider; it appears in ${keyInLog} of ${logLines} log lines.`,
      ];
    },
  },
  {
    id: "admin",
    group: "Operations",
    title: "Readiness and counters on a separate port",
    config: '[admin] address = "127.0.0.1:9911"',
    evidence: ({ polls, stats }) => [
      polls,
      `/stats read ${polls} times; ready: ${stats?.ready ?? "unknown"}, uptime ${stats?.uptime_seconds ?? 0} s.`,
    ],
  },
  {
    id: "access-log",
    group: "Operations",
    title: "One structured log line per request",
    config: "always on (JSON on standard output)",
    evidence: ({ events, stats }) => [
      events.length,
      `${events.length} access-log lines read; the gateway's own counter says ${stats?.requests_total ?? 0} requests.`,
    ],
  },
];

/**
 * Starts providers, gateway, and the page. Resolves once the gateway is ready.
 */
export async function start({ binary, port = DASHBOARD_PORT, quiet = false } = {}) {
  process.chdir(here);
  if (!existsSync("certs/ca.pem")) {
    throw new Error("certs/ca.pem is missing: run `sh make-certs.sh` first");
  }

  const events = [];
  const received = [];
  let stats = null;
  let polls = 0;
  let logLines = 0;
  let keyInLog = 0;
  let trafficRuns = 0;
  let trafficRunning = null;

  const providers = await startProviders({
    onRequest: (record) => {
      received.push(record);
      if (received.length > KEEP) received.shift();
    },
  });

  const gateway = spawn(binary, ["--config", "connduit.toml"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const exited = new Promise((resolve) => gateway.once("exit", resolve));
  gateway.once("error", (error) => {
    console.error(`could not start ${binary}: ${error.message}`);
  });

  for (const stream of [gateway.stdout, gateway.stderr]) {
    createInterface({ input: stream }).on("line", (line) => {
      logLines += 1;
      if (line.includes(DEMO_KEY)) keyInLog += 1;
      let entry;
      try {
        entry = JSON.parse(line);
      } catch {
        return;
      }
      const fields = entry?.fields;
      if (fields?.message !== "request completed") return;
      events.push({ ...fields, timestamp: entry.timestamp });
      if (events.length > KEEP) events.shift();
    });
  }

  async function poll() {
    try {
      const response = await fetch(`${ADMIN}/stats`);
      if (response.ok) {
        stats = await response.json();
        polls += 1;
      }
    } catch {
      // The gateway is starting or stopping; the next poll tries again.
    }
  }

  const deadline = Date.now() + 15000;
  while (stats?.ready !== true) {
    if (Date.now() > deadline) {
      gateway.kill();
      await providers.stop();
      throw new Error("the gateway did not become ready: is the binary path right, and are the ports free?");
    }
    await sleep(100);
    await poll();
  }
  const poller = setInterval(poll, 1000);

  function state() {
    const outcomeCounts = new Map((stats?.outcomes ?? []).map((o) => [o.outcome, o.count]));
    const outcome = (code) => outcomeCounts.get(code) ?? 0;
    const context = { events, received, stats, polls, logLines, keyInLog, outcome };

    const features = FEATURES.map((feature) => {
      const [count, raw] = feature.evidence(context);
      // "1 calls answered" reads badly: drop the plural after a leading 1.
      const sentence = raw.replace(
        /^1 ((?:[a-z-]+ )*?)(call|request|response|stream|prompt|answer)s(?= )/,
        "1 $1$2",
      );
      return {
        id: feature.id,
        group: feature.group,
        title: feature.title,
        config: feature.config,
        optional: feature.optional === true,
        observed: count > 0,
        count,
        evidence: sentence,
      };
    });

    const byRoute = new Map();
    for (const event of events) {
      const entry = byRoute.get(event.route_id) ?? { route: event.route_id, requests: 0, total: [], first: [] };
      entry.requests += 1;
      // Timing is compared only for calls a provider answered, so the two
      // medians describe the same calls.
      if (event.upstream_ttfb_ms !== undefined) {
        entry.first.push(event.upstream_ttfb_ms);
        entry.total.push(event.duration_ms);
      }
      byRoute.set(event.route_id, entry);
    }
    const median = (values) => percentile([...values].sort((a, b) => a - b), 0.5);
    const routes = [...byRoute.values()]
      .map((entry) => ({
        route: entry.route === "-" ? "(no route)" : entry.route,
        requests: entry.requests,
        medianTotalMs: median(entry.total),
        medianFirstByteMs: median(entry.first),
      }))
      .sort((a, b) => b.requests - a.requests);

    const durations = events.map((e) => e.duration_ms).sort((a, b) => a - b);
    const answered = events.filter((e) => e.status >= 200 && e.status < 400).length;

    return {
      ready: stats?.ready === true,
      uptimeSeconds: stats?.uptime_seconds ?? 0,
      trafficRuns,
      trafficRunning: trafficRunning !== null,
      totals: {
        requests: stats?.requests_total ?? 0,
        successRate: events.length === 0 ? null : answered / events.length,
        medianMs: percentile(durations, 0.5),
        p95Ms: percentile(durations, 0.95),
        bytesIn: events.reduce((sum, e) => sum + (e.bytes_in ?? 0), 0),
        bytesOut: events.reduce((sum, e) => sum + (e.bytes_out ?? 0), 0),
        capacityRejections: stats?.capacity_rejections_total ?? 0,
        retries: stats?.retries_total ?? 0,
      },
      features,
      routes,
      outcomes: (stats?.outcomes ?? []).filter((o) => o.count > 0).sort((a, b) => b.count - a.count),
      recent: events.slice(-40).reverse(),
    };
  }

  /** Sends the demo traffic; a second request while one runs joins it. */
  function sendTraffic() {
    trafficRunning ??= runTraffic().finally(() => {
      trafficRuns += 1;
      trafficRunning = null;
    });
    return trafficRunning;
  }

  const page = readFileSync("dashboard.html");
  const server = http.createServer((request, response) => {
    const send = (status, type, body) => {
      response.writeHead(status, {
        "content-type": type,
        "content-length": Buffer.byteLength(body),
        "cache-control": "no-store",
        "x-content-type-options": "nosniff",
      });
      response.end(body);
    };
    if (request.method === "GET" && request.url === "/") {
      return send(200, "text/html; charset=utf-8", page);
    }
    if (request.method === "GET" && request.url === "/api/state") {
      return send(200, "application/json", JSON.stringify(state()));
    }
    // The custom header keeps other web pages from starting traffic: a
    // browser will not send it across origins without permission.
    if (request.method === "POST" && request.url === "/api/traffic") {
      if (request.headers["x-demo"] !== "1") return send(403, "text/plain", "forbidden\n");
      sendTraffic();
      return send(202, "application/json", "{}");
    }
    send(404, "text/plain", "not found\n");
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", resolve);
  });
  if (!quiet) console.log(`AI gateway demo: open http://127.0.0.1:${port}`);

  return {
    state,
    sendTraffic,
    url: `http://127.0.0.1:${port}`,
    async stop() {
      clearInterval(poller);
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(resolve));
      gateway.kill();
      await exited;
      await providers.stop();
    },
  };
}

// Started directly (`node dashboard.mjs`), not imported by check.mjs.
if (process.argv[1]?.endsWith("dashboard.mjs")) {
  const args = process.argv.slice(2);
  const binary = args.find((arg) => !arg.startsWith("--")) ?? process.env.CONNDUIT ?? "connduit";
  try {
    const demo = await start({ binary });
    if (args.includes("--traffic")) await demo.sendTraffic();
    const stop = () => demo.stop().then(() => process.exit(0));
    process.on("SIGINT", stop);
    process.on("SIGTERM", stop);
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
