// Runs every explorer scenario and reports which passed.
//
//   node check.mjs [path-to-connduit]
//
// The scenarios are started the way the page starts them: by a POST to the
// explorer app, through the gateway that serves the page. The exit code is the
// number of scenarios that failed.

import { start } from "./explorer.mjs";

const binary = process.argv[2] ?? process.env.CONNDUIT ?? "connduit";
let explorer;
let failed = 0;
try {
  explorer = await start({ binary, quiet: true });

  const page = await fetch(explorer.url);
  const html = await page.text();
  const viaGateway = page.headers.get("via") === "1.1 connduit";
  const pageOk = page.status === 200 && html.includes("<title>connduit explorer</title>") && viaGateway;
  console.log(`${pageOk ? "ok  " : "FAIL"}  the page is served through the gateway`);
  if (!pageOk) failed += 1;

  const listed = await (await fetch(`${explorer.url}app/scenarios`)).json();
  const refused = await fetch(`${explorer.url}app/run/route-prefix`, { method: "POST" });
  const guardOk = refused.status === 403;
  console.log(`${guardOk ? "ok  " : "FAIL"}  a run without the page's header is refused`);
  if (!guardOk) failed += 1;

  let group = "";
  for (const scenario of listed.scenarios) {
    if (scenario.group !== group) {
      group = scenario.group;
      console.log(`\n== ${group}`);
    }
    const response = await fetch(`${explorer.url}app/run/${scenario.id}`, { method: "POST", headers: { "x-explorer": "1" } });
    const result = await response.json();
    console.log(`${result.ok ? "ok  " : "FAIL"}  ${scenario.title} (${result.ms} ms)`);
    if (!result.ok) {
      failed += 1;
      for (const check of (result.checks ?? []).filter((entry) => !entry.ok)) console.log(`        ${check.name}: ${check.detail}`);
      if (!result.checks) console.log(`        ${JSON.stringify(result)}`);
    }
  }

  const state = await (await fetch(`${explorer.url}app/state`)).json();
  console.log(`\n${listed.scenarios.length + 2 - failed} passed, ${failed} failed. The explored gateway handled ${state.edge.requests_total} requests.`);
} catch (error) {
  console.error(String(error.stack ?? error));
  failed += 1;
} finally {
  explorer?.stop();
}
process.exit(failed);
