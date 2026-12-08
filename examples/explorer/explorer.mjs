// The connduit explorer: a page where every feature can be run and checked.
//
//   node explorer.mjs [path-to-connduit]
//
// Starts the backend services, two gateways, and the explorer app, then prints
// the address of the page. The page is served through connduit itself.
//
//   http://localhost:8088    the page (gateway "site", connduit.site.toml)
//   https://localhost:8446   the gateway being explored (connduit.toml)
//
// Ports 6001-6005, 8088, 8446, 9931 and 9932 must be free; 6999 must stay
// unused. No dependencies beyond Node 20 and the connduit binary.

import { spawn, spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import http from "node:http";
import { dirname } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

import { startBackends } from "./backends.mjs";
import { CATALOGUE, EDGE, SCENARIOS, SITE } from "./scenarios.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const APP_PORT = 6001;
const BY_ID = new Map(SCENARIOS.map((scenario) => [scenario.id, scenario]));

/** Starts a gateway and keeps what it logs. */
async function startGateway(binary, config, target) {
  const child = spawn(binary, ["--config", config], { stdio: ["ignore", "pipe", "pipe"] });
  const gateway = { child, events: [], text: "" };
  let failure = null;
  child.once("error", (error) => (failure = `could not start ${binary}: ${error.message}`));
  child.once("exit", (code) => (failure ??= `${config}: the gateway exited with code ${code}\n${gateway.text}`));
  for (const stream of [child.stdout, child.stderr]) {
    createInterface({ input: stream }).on("line", (line) => {
      if (gateway.text.length < 4_000_000) gateway.text += `${line}\n`;
      try {
        const entry = JSON.parse(line);
        if (entry.fields?.message === "request completed") gateway.events.push(entry.fields);
      } catch {
        // Not a JSON line.
      }
    });
  }
  const deadline = Date.now() + 15000;
  for (;;) {
    if (failure) throw new Error(failure);
    try {
      if ((await fetch(`${target.admin}/readyz`)).ok) return gateway;
    } catch {
      // Not listening yet.
    }
    if (Date.now() > deadline) throw new Error(`${config}: the gateway did not become ready`);
    await sleep(50);
  }
}

export async function start({ binary = "connduit", quiet = false } = {}) {
  process.chdir(here);
  if (!existsSync("certs/ca.pem")) throw new Error("certs/ca.pem is missing: run `sh make-certs.sh` first");

  const backends = await startBackends();
  const edge = await startGateway(binary, "connduit.toml", EDGE);
  const site = await startGateway(binary, "connduit.site.toml", SITE);
  const gateways = [edge, site];

  const ctx = {
    binary,
    ca: readFileSync("certs/ca.pem"),
    reportsPeak: backends.reportsPeak,
    eventCount: () => edge.events.length,
    eventsSince: (index) => edge.events.slice(index),
    logText: () => edge.text + site.text,
    /** The log line for a request ID; it is written just after the response ends. */
    eventFor: async (requestId) => {
      if (!requestId) return undefined;
      for (let attempt = 0; attempt < 40; attempt += 1) {
        for (const gateway of gateways) {
          const event = gateway.events.findLast((entry) => entry.request_id === requestId);
          if (event) return event;
        }
        await sleep(25);
      }
      return undefined;
    },
  };

  // Scenarios run one at a time: several of them fill a limit on purpose.
  let queue = Promise.resolve();
  const results = new Map();
  function run(id) {
    const scenario = BY_ID.get(id);
    if (!scenario) return Promise.resolve(null);
    const job = queue.then(async () => {
      const started = Date.now();
      let outcome;
      try {
        outcome = await scenario.run(ctx);
      } catch (error) {
        // The details stay in this terminal; the page is told only that it failed.
        console.error("a scenario threw:", scenario.id, error);
        outcome = { sent: "", received: "", checks: [["the scenario ran", false, "it threw an error; see the explorer's terminal"]] };
      }
      const checks = outcome.checks.map(([name, ok, detail]) => ({ name, ok: Boolean(ok), detail: ok ? "" : String(detail ?? "") }));
      const result = {
        id,
        ok: checks.every((check) => check.ok),
        ms: Date.now() - started,
        sent: outcome.sent,
        received: outcome.received,
        checks,
        log: (await ctx.eventFor(outcome.requestId)) ?? null,
      };
      results.set(id, result);
      return result;
    });
    queue = job.catch(() => {});
    return job;
  }

  const page = readFileSync("page.html");
  const configText = readFileSync("connduit.toml", "utf8");
  const version = (spawnSync(binary, ["--version"], { encoding: "utf8" }).stdout ?? "").trim().replace(/^connduit /, "v");
  const send = (response, status, value) => {
    const body = Buffer.from(JSON.stringify(value));
    response.writeHead(status, { "content-type": "application/json", "content-length": body.length, "cache-control": "no-store" });
    response.end(body);
  };

  const app = http.createServer(async (request, response) => {
    const path = request.url.split("?")[0];
    try {
      if (request.method === "GET" && path === "/") {
        response.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-length": page.length, "cache-control": "no-store" });
        return response.end(page);
      }
      if (request.method === "GET" && path === "/app/scenarios") {
        return send(response, 200, { scenarios: CATALOGUE, config: configText, version, results: Object.fromEntries(results) });
      }
      if (request.method === "GET" && path === "/app/state") {
        const [edgeStats, siteStats] = await Promise.all([EDGE, SITE].map(async (target) => (await fetch(`${target.admin}/stats`)).json()));
        return send(response, 200, { edge: edgeStats, site: siteStats });
      }
      if (request.method === "POST" && path.startsWith("/app/run/")) {
        // A page on another site cannot set this header without a preflight
        // that nothing here answers.
        if (request.headers["x-explorer"] !== "1") return send(response, 403, { error: "missing x-explorer header" });
        const result = await run(path.slice("/app/run/".length));
        return result ? send(response, 200, result) : send(response, 404, { error: "no such scenario" });
      }
      send(response, 404, { error: "not found" });
    } catch (error) {
      console.error("the explorer app failed:", error);
      send(response, 500, { error: "internal error; see the explorer's terminal" });
    }
  });
  await new Promise((resolve, reject) => {
    app.once("error", reject);
    app.listen(APP_PORT, "127.0.0.1", resolve);
  });

  const url = `http://localhost:${SITE.port}/`;
  if (!quiet) console.log(`explorer ready: ${url}`);

  const stop = () => {
    edge.child.kill();
    site.child.kill();
    backends.stop();
    app.closeAllConnections?.();
    app.close();
  };
  return { url, run, stop, scenarios: CATALOGUE };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const binary = process.argv[2] ?? process.env.CONNDUIT ?? "connduit";
  try {
    const explorer = await start({ binary });
    const stop = () => {
      explorer.stop();
      process.exit(0);
    };
    process.on("SIGINT", stop);
    process.on("SIGTERM", stop);
  } catch (error) {
    console.error(String(error.message ?? error));
    process.exit(1);
  }
}
