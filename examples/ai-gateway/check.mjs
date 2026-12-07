// Runs the AI gateway demo end to end and checks it.
//
//   node check.mjs [path-to-connduit]
//
// It starts the providers, the gateway, and the dashboard, sends the demo
// traffic, and checks two things: what the applications saw, and that the
// dashboard found evidence for every feature. Ports 4001-4004, 8444, 9911,
// and 9912 must be free. The exit code is the number of failed checks.

import { start } from "./dashboard.mjs";
import { SPOOFED_REQUEST_ID } from "./traffic.mjs";

const binary = process.argv[2] ?? process.env.CONNDUIT ?? "connduit";

let failed = 0;
let passed = 0;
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

let demo;
try {
  demo = await start({ binary, quiet: true });
} catch (error) {
  console.error(error.message);
  process.exit(1);
}

try {
  const seen = await demo.sendTraffic();
  // The log line for a request is written after its response ends.
  await sleep(1500);

  console.log("\nWhat the applications saw");
  const status = (name, expected) =>
    check(`${name}: ${expected}`, seen[name].status === expected, `got ${seen[name].status} ${seen[name].error ?? ""}`);
  status("models", 200);
  status("chat", 200);
  status("chatStream", 200);
  check("a stream arrives in several pieces", seen.chatStream.chunks > 1, `${seen.chatStream.chunks} chunks`);
  check("a stream ends with [DONE]", seen.chatStream.text.includes("[DONE]"));
  status("messages", 200);
  status("embeddings", 200);
  status("spoof", 200);
  check(
    "the response carries the gateway's request ID, not the client's",
    typeof seen.spoof.headers["x-request-id"] === "string" &&
      seen.spoof.headers["x-request-id"] !== SPOOFED_REQUEST_ID,
  );
  status("rateLimited", 429);
  check("the provider's Retry-After is relayed", seen.rateLimited.headers["retry-after"] === "2");
  status("unknown", 404);
  status("wrongMethod", 405);
  check("405 names the allowed method", seen.wrongMethod.headers.allow === "POST");
  check("a request without Host is 400", seen.noHost.startsWith("HTTP/1.1 400"), seen.noHost.slice(0, 40));
  status("tooLarge", 413);
  const local = seen.local.map((r) => r.status).sort();
  check("two local generations run, two are told to retry", local.join() === "200,200,503,503", local.join());
  check(
    "503 carries Retry-After",
    seen.local.filter((r) => r.status === 503).every((r) => r.headers["retry-after"] !== undefined),
  );
  status("slowStart", 504);
  check(
    "a stalled stream is cut after it started",
    seen.stall.status === 200 && seen.stall.totalMs >= 2500 && seen.stall.totalMs < 8000,
    `status ${seen.stall.status}, ${seen.stall.totalMs} ms, ${seen.stall.error ?? "no error"}`,
  );
  status("unverified", 502);
  status("retired", 502);
  status("afterIdle", 200);

  console.log("\nWhat the dashboard reports");
  const page = await fetch(demo.url);
  check("the page is served", page.status === 200 && (await page.text()).includes("Features in use"));
  const state = await (await fetch(`${demo.url}/api/state`)).json();
  check("the gateway is ready", state.ready === true);
  check("the access log and the counter agree", state.recent.length === state.totals.requests, `${state.recent.length} lines, ${state.totals.requests} counted`);
  for (const feature of state.features) {
    if (feature.optional) {
      console.log(`  ${feature.observed ? "ok  " : "skip"}  ${feature.title} (timing-dependent): ${feature.evidence}`);
      continue;
    }
    check(`${feature.title}`, feature.observed, feature.evidence);
  }
  const forbidden = await fetch(`${demo.url}/api/traffic`, { method: "POST" });
  check("traffic cannot be started without the demo header", forbidden.status === 403);
} finally {
  await demo.stop();
}

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed);
