// Throughput, latency and resident memory for two or more arms of one
// comparison — two revisions of connduit, or two configurations of one
// revision — on one machine, against one backend, measured against each other.
//
//   node scripts/perf/baseline.mjs [options]
//
// The hard part of this measurement is not the load: it is that a developer
// machine is noisy, so the same revision measured twice differs by more than
// two revisions differ from each other. The shape of the run is built around
// that:
//
//   * every arm's gateway is started and left resident, each on its own
//     port, and the measurement windows alternate between them seconds apart
//     rather than minutes apart. An idle gateway costs no CPU;
//   * each repetition also measures the backend directly, with no gateway, as
//     a control: it bounds the measurement from above and shows the machine
//     moving under us;
//   * the comparison is paired. Every repetition yields its own difference
//     between the arms, and the report gives the median difference, the range
//     of them, and whether every repetition agreed on the direction. A set of
//     differences that straddles zero is reported as no measurable difference,
//     because that is what it is.
//
// An arm is one resident gateway: a binary and the configuration it was
// started with. `--pair-axis` says what the arms of a comparison differ in,
// and nothing downstream of that choice knows the difference — the interleaved
// windows, the per-repetition pairing, the shared control and the direction
// agreement are one mechanism used twice:
//
//   * `rev` (the default) pairs revisions. Each scenario is a comparison of
//     its own, and inside it one gateway per revision is resident. This is
//     the #402 shape: `v0.2.1` against `HEAD`, scenario by scenario.
//   * `scenario` pairs configurations of one revision. Each revision is a
//     comparison of its own, and inside it one gateway per scenario is
//     resident. The default pair is `single` against `targets2same` — one
//     target against two targets in front of the same backend process — which
//     makes the target count the paired axis and answers what rotation costs
//     (#425). The first `--scenario` is the one the others are measured
//     against.
//
// Nothing here is a test and nothing gates on it: it prints numbers with the
// uncertainty around them, and a human reads them.
//
// Options (all optional):
//   --pair-axis <axis>     what the paired arms differ in: `rev` or
//                          `scenario`. Default rev
//   --rev <rev>            revision to measure; repeat it. Default: v0.2.1 HEAD
//                          under `--pair-axis rev`, HEAD alone under
//                          `--pair-axis scenario`, where revisions are
//                          separate comparisons rather than arms of one.
//                          The literal `worktree` measures the current
//                          checkout, uncommitted changes included.
//   --reps <n>             measurement repetitions. Default 8
//   --window <seconds>     one measurement window. Default 5
//   --control <seconds>    the no-gateway control window. Default 3
//   --connections <n>      connections during a window. Default 50
//   --scenario <name>      repeat it. Default: single routes200 targets2same
//                          targets2 under `--pair-axis rev`; single
//                          targets2same under `--pair-axis scenario`, where
//                          the scenarios are the paired arms and the first of
//                          them is the reference
//   --mem-reps <n>         memory repetitions. Default 3
//   --mem-connections <n>  connections during a memory window. Default 200
//   --mem-duration <s>     one memory window. Default 8
//   --routes <n>           routes in the `routes200` scenario. Default 200
//   --body <bytes>         response body size. Default 64
//   --warmup <seconds>     backend warm-up before anything is recorded. Default 5
//   --oha <path>           the load generator. Default `oha` on PATH
//   --worker-threads <n>   oha's runtime threads. Default 4
//   --cache <dir>          build cache. Default <tmp>/connduit-perf
//   --out <dir>            where report.json and report.md go. Default <cache>/results
//   --note "<text>"        recorded in the report: what else was running
//   --keep-worktrees       keep the build worktrees afterwards
//   --max-background <pct> refuse to start when this much of the machine is
//                          already busy with somebody else's work. Default 30
//   --allow-busy           start anyway, and say so in the report
//   --keep-logs            write each gateway's log to a file instead of
//                          discarding it. The access log is one line per
//                          request, so this is hundreds of megabytes.
//
// Requires: Node 20+, a Rust toolchain, and `oha` (https://github.com/hatoo/oha).
// It binds no fixed port: every listener's port is asked of the operating
// system at startup and named in the report.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const windows = process.platform === "win32";
const here = dirname(fileURLToPath(import.meta.url));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

// --- options ---------------------------------------------------------------

const argv = process.argv.slice(2);
const many = (name, fallback) => {
  const values = argv.flatMap((arg, index) => (arg === `--${name}` ? [argv[index + 1]] : []));
  return values.length === 0 ? fallback : values;
};
const one = (name, fallback) => many(name, [String(fallback)]).at(-1);
const flag = (name) => argv.includes(`--${name}`);

function fail(message) {
  console.error(`baseline: ${message}`);
  process.exit(2);
}

if (flag("help") || flag("h")) {
  // The options are documented once, at the top of this file, and `--help`
  // prints that block rather than a second copy of it that can fall behind.
  const self = readFileSync(fileURLToPath(import.meta.url), "utf8");
  const comment = self.split("\n").filter((line) => line.startsWith("//"));
  console.log(comment.map((line) => line.replace(/^\/\/ ?/, "")).join("\n"));
  process.exit(0);
}

const number = (name, fallback) => {
  const value = Number(one(name, fallback));
  if (!Number.isFinite(value) || value <= 0) {
    fail(`--${name} must be a positive number, got ${one(name, fallback)}`);
  }
  return value;
};

// Every port is asked of the operating system at startup and recorded in the
// report. Nothing here binds a fixed port: this repository's test suite
// hardcodes listener addresses of its own, and a long-lived process of ours
// sitting on one of them would stop the suite binding it — which is exactly
// what happened the first time this harness ran with fixed ports.
// backendA and backendC are two listeners inside one backend process;
// backendB is a second process. That is what tells the cost of rotating
// between targets apart from the capacity of a second machine.
const PORTS = { backendA: null, backendB: null, backendC: null };

/** A port the operating system says is free, by briefly holding it. */
function reservePort() {
  return new Promise((done, broken) => {
    const probe = net.createServer();
    probe.on("error", broken);
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => done(port));
    });
  });
}

// What the paired arms of a comparison differ in. It is read before the rest
// of the options because it decides two of their defaults: under `rev` the
// revisions are the arms and every scenario is measured, under `scenario` the
// scenarios are the arms of one revision and the default pair is the one #425
// asks about — one target against two in front of the same backend.
const AXES = ["rev", "scenario"];
const pairAxis = one("pair-axis", AXES[0]);
if (!AXES.includes(pairAxis)) {
  fail(`--pair-axis must be one of ${AXES.join(", ")}, got ${pairAxis}`);
}
const pairingRevisions = pairAxis === "rev";

const options = {
  pairAxis,
  revisions: many("rev", pairingRevisions ? ["v0.2.1", "HEAD"] : ["HEAD"]),
  reps: number("reps", 8),
  windowSeconds: number("window", 5),
  controlSeconds: number("control", 3),
  connections: number("connections", 50),
  scenarios: many(
    "scenario",
    pairingRevisions ? ["single", "routes200", "targets2same", "targets2"] : ["single", "targets2same"],
  ),
  memoryReps: number("mem-reps", 3),
  memoryConnections: number("mem-connections", 200),
  memorySeconds: number("mem-duration", 8),
  routes: number("routes", 200),
  bodyBytes: number("body", 64),
  warmupSeconds: number("warmup", 5),
  oha: one("oha", "oha"),
  workerThreads: number("worker-threads", 4),
  note: one("note", ""),
  keepWorktrees: flag("keep-worktrees"),
  keepLogs: flag("keep-logs"),
  maxBackground: number("max-background", 30),
  allowBusy: flag("allow-busy"),
};

// --- small helpers ---------------------------------------------------------

let repoRoot = here;

function run(command, args, { cwd = repoRoot, env, allowFailure = false } = {}) {
  try {
    return execFileSync(command, args, {
      cwd,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      env: env === undefined ? process.env : { ...process.env, ...env },
      stdio: ["ignore", "pipe", "pipe"],
    });
  } catch (error) {
    if (allowFailure) return null;
    const detail = [error.stdout, error.stderr].filter(Boolean).join("\n").trim();
    fail(`${command} ${args.join(" ")} failed\n${detail || error.message}`);
    return null;
  }
}

const git = (args, cwd = repoRoot) => (run("git", args, { cwd }) ?? "").trim();

repoRoot = git(["rev-parse", "--show-toplevel"], here);
const cache = resolve(one("cache", join(os.tmpdir(), "connduit-perf")));
const outDir = resolve(one("out", join(cache, "results")));

/** Resident memory of a process in MiB, or null when it cannot be read. */
function memory(pid) {
  try {
    if (windows) {
      const out = execFileSync("tasklist", ["/FI", `PID eq ${pid}`, "/FO", "CSV", "/NH"], {
        encoding: "utf8",
      });
      if (!out.includes('"')) return null;
      return Number(out.trim().split('","').at(-1).replace(/[^0-9]/g, "")) / 1024;
    }
    if (existsSync(`/proc/${pid}/status`)) {
      const kib = Number(readFileSync(`/proc/${pid}/status`, "utf8").match(/VmRSS:\s+(\d+)/)?.[1]);
      return Number.isFinite(kib) ? kib / 1024 : null;
    }
    return Number(execFileSync("ps", ["-o", "rss=", "-p", String(pid)], { encoding: "utf8" })) / 1024;
  } catch {
    return null;
  }
}

/**
 * How busy every core is, over `ms`, from the operating system's own
 * accounting. Sampled while the harness is doing nothing, this is how much of
 * the machine somebody else is using, which is the single most useful thing to
 * know about a measurement taken on a developer's desk.
 */
async function backgroundCpuPercent(ms = 2000) {
  const snapshot = () =>
    os.cpus().reduce(
      (totals, core) => {
        for (const [key, value] of Object.entries(core.times)) {
          totals[key === "idle" ? "idle" : "busy"] += value;
        }
        return totals;
      },
      { idle: 0, busy: 0 },
    );
  const first = snapshot();
  await sleep(ms);
  const second = snapshot();
  const idle = second.idle - first.idle;
  const busy = second.busy - first.busy;
  return idle + busy === 0 ? null : (busy / (idle + busy)) * 100;
}

function portFree(port) {
  return new Promise((done) => {
    const socket = net.connect(port, "127.0.0.1");
    socket.setTimeout(500);
    const answer = (free) => {
      socket.destroy();
      done(free);
    };
    socket.on("connect", () => answer(false));
    socket.on("error", () => answer(true));
    socket.on("timeout", () => answer(true));
  });
}

/** Polls `probe` until it returns true, or gives up. Nothing waits blindly. */
async function until(probe, { timeoutMs = 20_000, everyMs = 50, what = "condition" } = {}) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (await probe()) return true;
    if (Date.now() > deadline) return false;
    await sleep(everyMs);
  }
}

const children = new Set();
function stopAll() {
  for (const child of children) {
    try {
      child.kill();
    } catch {
      /* already gone */
    }
  }
  children.clear();
}
process.on("exit", stopAll);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(130));

// --- statistics ------------------------------------------------------------

function quantile(values, q) {
  const sorted = [...values].sort((a, b) => a - b);
  if (sorted.length === 0) return null;
  const position = (sorted.length - 1) * q;
  const low = Math.floor(position);
  const high = Math.ceil(position);
  return sorted[low] + (sorted[high] - sorted[low]) * (position - low);
}

/**
 * median, range, and the range as a percentage of the median.
 *
 * The spread is the honest part: it is how far apart repetitions of the same
 * measurement landed, and no difference smaller than it means anything.
 */
function summarize(values) {
  const clean = values.filter((value) => typeof value === "number" && Number.isFinite(value));
  if (clean.length === 0) return null;
  const median = quantile(clean, 0.5);
  const min = Math.min(...clean);
  const max = Math.max(...clean);
  return {
    n: clean.length,
    min,
    median,
    max,
    spreadPct: median === 0 ? null : ((max - min) / median) * 100,
    values: clean,
  };
}

/**
 * The paired comparison: one difference per repetition, not one difference
 * between two medians.
 *
 * Pairing is what makes this readable on a noisy machine. Both revisions are
 * measured seconds apart under the same conditions, so whatever the machine
 * was doing is in both halves of each pair. `agreed` is the conservative
 * question: did every repetition put the difference on the same side of zero?
 * If not, the measurement has not established a difference, whatever the
 * medians say.
 */
function pair(before, after) {
  const deltas = before
    .map((value, index) => [value, after[index]])
    .filter(([a, b]) => Number.isFinite(a) && Number.isFinite(b) && a !== 0)
    .map(([a, b]) => ((b - a) / a) * 100);
  if (deltas.length === 0) return null;
  const positive = deltas.filter((delta) => delta > 0).length;
  const negative = deltas.filter((delta) => delta < 0).length;
  const median = quantile(deltas, 0.5);
  return {
    n: deltas.length,
    medianPct: median,
    minPct: Math.min(...deltas),
    maxPct: Math.max(...deltas),
    higher: positive,
    lower: negative,
    // With fewer than three repetitions there is nothing to agree about.
    agreed: deltas.length >= 3 && (positive === 0 || negative === 0),
    enough: deltas.length >= 3,
    deltas,
  };
}

// --- configurations --------------------------------------------------------

// The hot route is `exact` and has the longest path in the table, so the
// lookup finds it first however many routes follow it. That is what makes the
// `routes200` scenario a measurement of per-request copying rather than of
// route matching: matching cost is held constant, table size is not.
const HOT_PATH = "/hot/ping/benchmark/route";

const header = (ports) => `# Generated by scripts/perf/baseline.mjs. Do not edit.
version = 2

[[listeners]]
name = "perf"
address = "127.0.0.1:${ports.gateway}"
trusted_proxies = []

[limits]
max_connections = 1000
max_in_flight = 800
max_header_bytes = 16384
max_header_count = 100
max_request_body = "1MiB"

[timeouts]
client_header = "10s"
upstream_connect = "5s"
upstream_ttfb = "30s"
read_idle = "60s"
write_idle = "30s"

[admin]
address = "127.0.0.1:${ports.admin}"
allow_remote = false
`;

const hotRoute = `
[[routes]]
id = "hot"
methods = ["GET"]
upstream = "hot"
[routes.match]
path_type = "exact"
path = "${HOT_PATH}"
`;

const upstream = (targets) =>
  `\n[[upstreams]]\nid = "hot"\n` +
  targets.map((port) => `[[upstreams.targets]]\nurl = "http://127.0.0.1:${port}"\n`).join("");

/** Routes that are never requested, to give the route table a size. */
function decoyRoutes(count) {
  let text = "";
  for (let index = 0; index < count; index += 1) {
    const id = String(index).padStart(4, "0");
    text += `
[[routes]]
id = "decoy-${id}"
methods = ["GET"]
upstream = "hot"
[routes.match]
path_type = "prefix"
path = "/d/${id}"
`;
  }
  return text;
}

const SCENARIOS = {
  single: {
    title: "one upstream, one target, one route",
    config: (ports) => header(ports) + upstream([PORTS.backendA]) + hotRoute,
    comparable: true,
  },
  routes200: {
    title: `one target, ${options.routes + 1} routes, traffic on one of them`,
    config: (ports) => header(ports) + upstream([PORTS.backendA]) + hotRoute + decoyRoutes(options.routes),
    comparable: true,
  },
  targets2: {
    title: "one upstream, two targets, two backend processes",
    config: (ports) => header(ports) + upstream([PORTS.backendA, PORTS.backendB]) + hotRoute,
    // Not a comparison against the baseline: 0.2.1 cannot express two
    // targets. This is the cost of a capability that did not exist, read
    // against the same revision's single-target figure.
    //
    // Careful with this one. A revision that rotates spreads the load over
    // two backend processes while a revision that does not sends everything
    // to the first, so a rotating revision can measure far higher here with
    // no change in the gateway at all. The backend is the ceiling in this
    // harness, and this scenario moves that ceiling. Use `targets2same` for
    // what rotation costs the gateway.
    comparable: false,
    // Printed wherever this scenario is one arm of a paired comparison, which
    // is the shape in which it misleads.
    caveat:
      "**This arm moves the backend, not just the gateway**: rotation spreads " +
      "the load over a second backend process, and the backend is this " +
      "harness's ceiling, so a throughput gain here is the second process and " +
      "not the gateway. `targets2same` is the arm that holds the backend " +
      "constant.",
  },
  targets2same: {
    title: "one upstream, two targets, one backend process behind both",
    config: (ports) => header(ports) + upstream([PORTS.backendA, PORTS.backendC]) + hotRoute,
    // Two target URLs, one server process behind them. The backend's capacity
    // is held constant, so what is left is what the target list, the rotation
    // and the per-target client cost the gateway.
    comparable: false,
  },
};

for (const name of options.scenarios) {
  if (!(name in SCENARIOS)) {
    fail(`unknown scenario ${name}; known: ${Object.keys(SCENARIOS).join(", ")}`);
  }
}

// An arm is named by its revision or by its scenario, depending on the axis,
// and that name is what its listener port is keyed by: two arms of the same
// name would be two gateways told to bind one port.
for (const [what, given] of [
  ["--rev", options.revisions],
  ["--scenario", options.scenarios],
]) {
  const seen = new Set();
  for (const value of given) {
    if (seen.has(value)) fail(`${what} ${value} was given twice; each one must be distinct`);
    seen.add(value);
  }
}

// --- building a revision ---------------------------------------------------

function build(revision) {
  const isWorkingTree = revision === "worktree";
  const sha = isWorkingTree ? git(["rev-parse", "HEAD"]) : git(["rev-parse", `${revision}^{commit}`]);
  if (sha === "") fail(`cannot resolve revision ${revision}`);
  const short = sha.slice(0, 12);

  const source = isWorkingTree ? repoRoot : join(cache, `src-${short}`);
  // The working tree builds into its own `target`, so a build the developer
  // already has is not repeated. Every other revision gets a target of its
  // own, keyed by commit, so a rerun is a no-op rather than a rebuild.
  const target = isWorkingTree ? join(repoRoot, "target") : join(cache, `target-${short}`);

  if (!isWorkingTree && !existsSync(source)) {
    console.log(`  preparing a worktree for ${revision} (${short})`);
    run("git", ["worktree", "add", "--detach", source, sha]);
  }

  console.log(`  cargo build --release (${revision}, ${short})`);
  run("cargo", ["build", "--release", "--locked"], {
    cwd: source,
    env: { CARGO_TARGET_DIR: target },
  });

  const binary = join(target, "release", windows ? "connduit.exe" : "connduit");
  if (!existsSync(binary)) fail(`built ${revision} but ${binary} is missing`);

  return {
    revision,
    sha,
    short,
    binary,
    source,
    // Only the working-tree pseudo-revision can carry uncommitted changes:
    // every other revision is built from a clean worktree at its own commit.
    uncommittedChanges: isWorkingTree && git(["status", "--porcelain"]) !== "",
    version: (run(binary, ["--version"], { allowFailure: true }) ?? "unknown").trim(),
  };
}

function removeWorktrees(builds) {
  for (const built of builds) {
    if (built.source === repoRoot) continue;
    run("git", ["worktree", "remove", "--force", built.source], { allowFailure: true });
  }
  run("git", ["worktree", "prune"], { allowFailure: true });
}

// --- arms and comparison groups --------------------------------------------

/**
 * The shape of the run: comparison groups, each holding the arms that are
 * resident together and paired against each other.
 *
 * This is the only place that knows what `--pair-axis` means. One axis holds
 * the arms of a comparison and the other enumerates the comparisons; every
 * part of the run after this — the resident gateways, the alternating windows,
 * the shared control, the pairing and the direction agreement — works on arms
 * and never asks which axis produced them. That is what keeps revision
 * pairing and configuration pairing one mechanism instead of two.
 *
 * `row` is what a measurement taken here is tagged with, so that a row in the
 * report says both which scenario and which revision it belongs to whichever
 * way round the comparison was built.
 */
function buildGroups(builds) {
  // `label` names the arm in the report's rows; `key` is what its listener
  // ports are keyed by; `row` is the half of a measurement's identity that
  // this arm contributes, the other half coming from its group.
  const arm = (built, scenario, { label, row }) => ({
    key: label,
    label,
    built,
    scenario,
    row,
    rotation: null,
    throughput: [],
    memory: [],
  });

  if (options.pairAxis === "rev") {
    return options.scenarios.map((scenario) => ({
      key: scenario,
      row: { scenario },
      heading: `${scenario} — ${SCENARIOS[scenario].title}`,
      armColumn: "Revision",
      arms: builds.map((built) =>
        arm(built, scenario, { label: built.revision, row: { revision: built.revision } }),
      ),
      control: [],
    }));
  }
  return builds.map((built) => ({
    key: built.revision,
    row: { revision: built.revision },
    heading: `${built.revision} (${built.short}) — configurations of one revision, paired`,
    armColumn: "Configuration",
    arms: options.scenarios.map((scenario) =>
      arm(built, scenario, { label: scenario, row: { scenario } }),
    ),
    control: [],
  }));
}

// --- the gateway under measurement -----------------------------------------

/**
 * Starts one arm's gateway and waits for `/readyz`.
 *
 * An arm is a binary and the configuration it was started with: which of the
 * two the arms of a comparison differ in is `--pair-axis`'s business and not
 * this function's.
 *
 * Its output goes to a file or to the null device, never to a pipe into this
 * process: the access log is a line per request, and draining tens of
 * thousands of them here would put this script's event loop in the
 * measurement. On a failure to start it is restarted with the log captured,
 * so the reason is not lost to that choice.
 */
async function startGateway(arm, logPath, { capture = options.keepLogs } = {}) {
  const sink = openSync(capture ? logPath : os.devNull, "w");
  const child = spawn(arm.built.binary, ["--config", arm.config], { stdio: ["ignore", sink, sink] });
  children.add(child);
  let exited = null;
  child.on("exit", (code, signal) => (exited = signal ?? code));

  const ready = await until(
    async () => {
      if (exited !== null) return true;
      try {
        return (await fetch(`http://127.0.0.1:${arm.ports.admin}/readyz`)).ok;
      } catch {
        return false;
      }
    },
    { timeoutMs: 30_000 },
  );

  if (!ready || exited !== null) {
    children.delete(child);
    if (!capture) return startGateway(arm, logPath, { capture: true });
    fail(
      `${arm.built.revision} (${arm.scenario}) did not become ready (exit ${exited}); ` +
        `its log is ${logPath}\n${readFileSync(logPath, "utf8").slice(0, 2000)}`,
    );
  }

  return {
    child,
    url: `http://127.0.0.1:${arm.ports.gateway}${HOT_PATH}`,
    stop: async () => {
      child.kill();
      await until(() => Promise.resolve(exited !== null), { timeoutMs: 15_000 });
      children.delete(child);
      return exited;
    },
  };
}

/**
 * One `oha` window. Returns requests per second, latency and what went wrong.
 *
 * Asynchronous on purpose: a synchronous child would block this process's
 * event loop, and the memory sampler runs on it.
 */
async function load(url, { connections, seconds }) {
  const out = await new Promise((done) => {
    const child = spawn(
      options.oha,
      [
        "--no-tui",
        "--output-format",
        "json",
        "-c",
        String(connections),
        "-z",
        `${seconds}s`,
        "--worker-threads",
        String(options.workerThreads),
        url,
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    children.add(child);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (error) => fail(`could not run ${options.oha}: ${error.message}`));
    child.on("close", (code) => {
      children.delete(child);
      if (code !== 0) fail(`oha exited ${code}\n${stderr.slice(0, 500)}`);
      done(stdout);
    });
  });
  let parsed;
  try {
    parsed = JSON.parse(out);
  } catch {
    fail(`could not parse oha output:\n${out?.slice(0, 500)}`);
  }
  const statuses = parsed.statusCodeDistribution ?? {};
  const errors = Object.entries(parsed.errorDistribution ?? {})
    // `-z` cuts whatever is in flight when the window closes, once per
    // connection. That is the deadline, not a failure of the gateway.
    .filter(([reason]) => !reason.includes("aborted due to deadline"));
  return {
    rps: parsed.summary.requestsPerSec,
    p50Ms: parsed.metrics.latency_ms.p50,
    p99Ms: parsed.metrics.latency_ms.p99,
    meanMs: parsed.metrics.latency_ms.mean,
    requests: Object.values(statuses).reduce((sum, count) => sum + count, 0),
    errors: Object.fromEntries(errors),
    nonOk: Object.entries(statuses)
      .filter(([code]) => code !== "200")
      .reduce((sum, [, count]) => sum + count, 0),
  };
}

/** Resident memory while a fixed number of connections is held open. */
async function memoryUnderLoad(pid, url) {
  const idle = memory(pid);
  const samples = [];
  const probe = setInterval(() => {
    const value = memory(pid);
    if (value !== null) samples.push(value);
  }, 250);
  const result = await load(url, {
    connections: options.memoryConnections,
    seconds: options.memorySeconds,
  });
  clearInterval(probe);
  // Let the connections close and the allocator settle before the last read.
  await sleep(2000);
  return {
    idleMib: idle,
    medianMib: quantile(samples, 0.5),
    peakMib: samples.length === 0 ? null : Math.max(...samples),
    afterMib: memory(pid),
    samples: samples.length,
    rps: result.rps,
    nonOk: result.nonOk,
    errors: result.errors,
  };
}

/** Which backend answered: the rotation, seen from outside. */
async function observeTargets(url, count = 6) {
  const seen = [];
  for (let index = 0; index < count; index += 1) {
    seen.push(
      await new Promise((done) => {
        const request = http.get(url, { agent: false }, (response) => {
          response.resume();
          response.on("end", () => done(String(response.headers["x-backend"] ?? "?")));
        });
        request.on("error", () => done("error"));
      }),
    );
  }
  return seen;
}

// --- the run ---------------------------------------------------------------

async function main() {
  console.log("connduit throughput and memory baseline\n");

  if (run(options.oha, ["--version"], { allowFailure: true }) === null) {
    fail(`${options.oha} is not runnable. Install it: cargo install oha (or --oha <path>)`);
  }
  PORTS.backendA = await reservePort();
  PORTS.backendB = await reservePort();
  PORTS.backendC = await reservePort();
  mkdirSync(cache, { recursive: true });
  mkdirSync(outDir, { recursive: true });

  // Before anything of ours is running: whatever this says is somebody else.
  console.log("  sampling what else this machine is doing");
  const backgroundBefore = await backgroundCpuPercent();
  console.log(`  background CPU: ${fixed(backgroundBefore)}% of all cores`);
  if (backgroundBefore !== null && backgroundBefore > options.maxBackground && !options.allowBusy) {
    fail(
      `this machine is already ${fixed(backgroundBefore)}% busy and the limit is ` +
        `${options.maxBackground}%. A measurement taken now would be the other work's, ` +
        `not the gateway's. Wait for the machine to go quiet, raise --max-background, ` +
        `or pass --allow-busy to record the numbers with that caveat.`,
    );
  }
  const environment = {
    startedAt: new Date().toISOString(),
    backgroundCpuPctBefore: backgroundBefore,
    backgroundCpuPctAfter: null,
    platform: `${process.platform} ${os.release()}`,
    cpu: os.cpus()[0]?.model ?? "unknown",
    cores: os.cpus().length,
    memoryGib: Number((os.totalmem() / 1024 ** 3).toFixed(1)),
    node: process.version,
    rustc: (run("rustc", ["--version"], { allowFailure: true }) ?? "unknown").trim(),
    oha: (run(options.oha, ["--version"], { allowFailure: true }) ?? "unknown").trim(),
    profile: "release (lto = thin, codegen-units = 1)",
    note: options.note,
    ports: PORTS,
  };
  console.log(
    `  ${environment.platform}, ${environment.cores} cores, ${environment.cpu}\n` +
      `  ${environment.rustc}, ${environment.oha}\n`,
  );

  console.log("building");
  const builds = options.revisions.map(build);
  for (const built of builds) {
    if (built.uncommittedChanges) {
      console.log(`  ! ${built.revision} includes uncommitted changes on top of ${built.short}`);
    }
  }

  // One listener pair per arm, asked of the operating system and keyed by what
  // makes the arm itself: the revision when revisions are the arms, the
  // scenario when configurations are. Arms of the same name in different
  // comparison groups are never resident at once, so they share a port and the
  // report can name one port per arm.
  const listeners = new Map();
  const portsFor = async (key) => {
    if (!listeners.has(key)) {
      listeners.set(key, { gateway: await reservePort(), admin: await reservePort() });
    }
    return listeners.get(key);
  };

  const groups = buildGroups(builds);
  for (const group of groups) {
    for (const arm of group.arms) arm.ports = await portsFor(arm.key);
  }

  // One backend per possible target, started once and shared by every
  // revision: the backend must not be a variable.
  console.log("\nstarting the backends");
  for (const [name, ...ports] of [
    ["a", PORTS.backendA, PORTS.backendC],
    ["b", PORTS.backendB],
  ]) {
    children.add(
      spawn(
        process.execPath,
        [
          join(here, "backend.mjs"),
          ...ports.flatMap((port) => ["--port", String(port)]),
          "--name",
          name,
          "--body",
          String(options.bodyBytes),
        ],
        { stdio: ["ignore", "ignore", "inherit"] },
      ),
    );
  }
  const listening = await until(
    async () => {
      for (const port of [PORTS.backendA, PORTS.backendB, PORTS.backendC]) {
        if (await portFree(port)) return false;
      }
      return true;
    },
    { timeoutMs: 20_000 },
  );
  if (!listening) fail("the backends did not start listening");

  const directUrl = `http://127.0.0.1:${PORTS.backendA}${HOT_PATH}`;

  // Warm the backend before anything is recorded. A just-started Node server
  // is several times slower than a warm one, and whichever measurement went
  // first would otherwise carry that cost.
  console.log(`  warming the backend for ${options.warmupSeconds} s`);
  await load(directUrl, { connections: options.connections, seconds: options.warmupSeconds });

  // Which configuration each arm's revision can even express. An arm whose
  // binary rejects its own configuration is dropped, and a comparison group
  // left with one arm reports that arm with nothing paired against it.
  for (const group of groups) {
    for (const arm of group.arms) {
      arm.config = join(outDir, `config-${arm.scenario}-${arm.built.short}.toml`);
      writeFileSync(arm.config, SCENARIOS[arm.scenario].config(arm.ports));
      arm.supported =
        run(arm.built.binary, ["--config", arm.config, "validate"], { allowFailure: true }) !== null;
      if (!arm.supported) {
        console.log(
          `  ${arm.built.revision} rejects the ${arm.scenario} configuration: skipping it there`,
        );
      }
    }
  }
  for (const built of builds) {
    built.supports = new Set(
      groups.flatMap((group) =>
        group.arms
          .filter((arm) => arm.built === built && arm.supported)
          .map((arm) => arm.scenario),
      ),
    );
  }

  for (const group of groups) {
    const taking = group.arms.filter((arm) => arm.supported);
    if (taking.length === 0) continue;
    group.taking = taking;
    console.log(`\n== ${group.heading}`);

    // Every arm resident at once, each on its own port. An idle gateway uses
    // no CPU, and this is what lets the windows alternate seconds apart.
    const running = new Map();
    for (const arm of taking) {
      const gateway = await startGateway(
        arm,
        join(outDir, `gateway-${arm.scenario}-${arm.built.short}.log`),
      );
      running.set(arm, gateway);
      // Connection setup, the pool and first-touch page faults belong to no
      // arm's throughput.
      await load(gateway.url, { connections: options.connections, seconds: 2 });
    }

    for (let rep = 1; rep <= options.reps; rep += 1) {
      // What the rest of the machine is doing in the gap before this
      // repetition. It is the context for the two numbers that follow.
      const background = await backgroundCpuPercent(500);
      const control = await load(directUrl, {
        connections: options.connections,
        seconds: options.controlSeconds,
      });
      // One control per repetition, shared by the arms measured against it,
      // whatever the arms differ in.
      group.control.push({ ...group.row, rep, background, ...control });
      const line = [
        `  ${rep}/${options.reps} background ${fixed(background, 0)}% | control ${Math.round(control.rps)}`,
      ];

      // Alternate the order, so a drift inside one repetition does not always
      // land on the same arm.
      const order = rep % 2 === 1 ? taking : [...taking].reverse();
      for (const [position, arm] of order.entries()) {
        const result = await load(running.get(arm).url, {
          connections: options.connections,
          seconds: options.windowSeconds,
        });
        // `order` is where in the repetition this window fell, so the
        // alternation stays readable in the report instead of being implied
        // by the order of an array.
        arm.throughput.push({ ...group.row, ...arm.row, rep, order: position + 1, ...result });
        line.push(`${arm.label} ${Math.round(result.rps)} (p50 ${result.p50Ms} p99 ${result.p99Ms})`);
      }
      console.log(line.join(" | "));
    }

    // Memory last and one at a time: sampling spawns a process every 250 ms,
    // which does not belong in a throughput window.
    for (let rep = 1; rep <= options.memoryReps; rep += 1) {
      const order = rep % 2 === 1 ? taking : [...taking].reverse();
      for (const [position, arm] of order.entries()) {
        const gateway = running.get(arm);
        const rss = await memoryUnderLoad(gateway.child.pid, gateway.url);
        arm.memory.push({ ...group.row, ...arm.row, rep, order: position + 1, ...rss });
        console.log(
          `  memory ${rep}/${options.memoryReps} ${arm.label}: ` +
            `idle ${fixed(rss.idleMib)}, median ${fixed(rss.medianMib)}, peak ${fixed(rss.peakMib)} MiB ` +
            `at ${options.memoryConnections} connections`,
        );
      }
    }

    for (const arm of taking) {
      // The rotation, seen from outside: whenever the arm has more than one
      // target, and on every arm of a comparison whose axis is the
      // configuration, where the single-target arm answering from one backend
      // throughout is half of what makes the pair a pair.
      if (arm.scenario.startsWith("targets2") || options.pairAxis === "scenario") {
        arm.rotation = await observeTargets(running.get(arm).url);
        console.log(`  ${arm.label} backends answering: ${arm.rotation.join(" ")}`);
      }
      await running.get(arm).stop();
    }
  }

  environment.backgroundCpuPctAfter = await backgroundCpuPercent();
  const report = assemble({ environment, builds, groups, listeners });
  writeFileSync(join(outDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  const markdown = render(report);
  writeFileSync(join(outDir, "report.md"), markdown);
  console.log(`\n${markdown}`);
  console.log(`report.json and report.md are in ${outDir}`);

  stopAll();
  if (!options.keepWorktrees) removeWorktrees(builds);
}

/**
 * Turns the measured arms into the report.
 *
 * It works on comparison groups and their arms, so the paired statistics,
 * the share of the control and the direction agreement are computed once and
 * mean the same thing whether the arms were two revisions or two
 * configurations of one revision.
 */
function assemble({ environment, builds, groups, listeners }) {
  // One value per repetition, in repetition order, so that a pair is a pair:
  // the two halves of each difference were measured seconds apart in the same
  // repetition, and a missing repetition drops out of both halves.
  const byRep = (runs, field, count) =>
    Array.from({ length: count }, (_, index) => {
      const found = runs.find((entry) => entry.rep === index + 1);
      return found === undefined ? null : found[field];
    });

  const reports = groups
    .map((group) => {
      const taking = group.taking ?? [];
      const control = group.control;

      const arms = taking.map((arm) => {
        const runs = arm.throughput;
        const rss = arm.memory;
        return {
          arm: arm.label,
          revision: arm.built.revision,
          scenario: arm.scenario,
          title: SCENARIOS[arm.scenario].title,
          caveat: SCENARIOS[arm.scenario].caveat ?? null,
          sha: arm.built.short,
          port: arm.ports.gateway,
          rps: summarize(runs.map((entry) => entry.rps)),
          p50Ms: summarize(runs.map((entry) => entry.p50Ms)),
          p99Ms: summarize(runs.map((entry) => entry.p99Ms)),
          // Throughput as a fraction of the no-gateway control measured in
          // the same repetition: the machine's mood is in both numbers.
          shareOfControl: summarize(
            runs.map((entry) => {
              const its = control.find((item) => item.rep === entry.rep);
              return its === undefined ? null : (entry.rps / its.rps) * 100;
            }),
          ),
          rssIdleMib: summarize(rss.map((entry) => entry.idleMib)),
          rssMedianMib: summarize(rss.map((entry) => entry.medianMib)),
          rssPeakMib: summarize(rss.map((entry) => entry.peakMib)),
          nonOk:
            runs.reduce((sum, entry) => sum + entry.nonOk, 0) +
            rss.reduce((sum, entry) => sum + entry.nonOk, 0),
          errors: [
            ...new Set([...runs, ...rss].flatMap((entry) => Object.keys(entry.errors ?? {}))),
          ],
          rotation: arm.rotation,
          requests: runs.reduce((sum, entry) => sum + entry.requests, 0),
        };
      });

      // Every arm is paired against the first one that could run. Pairing
      // needs both halves of each repetition, so an arm whose binary rejects
      // its configuration simply has no comparison.
      const reference = taking[0];
      const paired =
        reference === undefined
          ? []
          : taking.slice(1).map((arm) => {
              const of = (field, count = options.reps) => [
                byRep(reference.throughput, field, count),
                byRep(arm.throughput, field, count),
              ];
              return {
                against: reference.label,
                of: arm.label,
                rps: pair(...of("rps")),
                p50Ms: pair(...of("p50Ms")),
                p99Ms: pair(...of("p99Ms")),
                rssMedianMib: pair(
                  byRep(reference.memory, "medianMib", options.memoryReps),
                  byRep(arm.memory, "medianMib", options.memoryReps),
                ),
              };
            });

      return {
        axis: options.pairAxis,
        group: group.key,
        heading: group.heading,
        armColumn: group.armColumn,
        // What `--pair-axis rev` calls a group is a scenario, and whether that
        // scenario is a fair comparison against the baseline is a property of
        // the scenario. With the configuration as the axis the question does
        // not arise: both arms are the same revision.
        ...(options.pairAxis === "rev"
          ? {
              scenario: group.key,
              title: SCENARIOS[group.key].title,
              comparable: SCENARIOS[group.key].comparable,
            }
          : { revision: group.key, sha: taking[0]?.built.short ?? null }),
        control: {
          rps: summarize(control.map((entry) => entry.rps)),
          p50Ms: summarize(control.map((entry) => entry.p50Ms)),
          backgroundCpuPct: summarize(control.map((entry) => entry.background)),
        },
        arms,
        missing: group.arms.filter((arm) => !arm.supported).map((arm) => arm.label),
        paired,
      };
    })
    .filter((group) => group.arms.length > 0);

  // The raw rows in the order the run took them: repetition by repetition,
  // and inside each repetition in the order the windows alternated.
  const inRunOrder = (key) =>
    groups.flatMap((group) =>
      (group.taking ?? [])
        .flatMap((arm) => arm[key])
        .sort((a, b) => a.rep - b.rep || a.order - b.order),
    );
  return {
    environment,
    options: { ...options, cache, outDir },
    builds: builds.map(({ binary, source, supports, ...rest }) => ({
      ...rest,
      scenarios: [...supports],
    })),
    listeners: [...listeners].map(([arm, ports]) => ({ arm, ...ports })),
    groups: reports,
    measurements: inRunOrder("throughput"),
    controls: groups.flatMap((group) => group.control),
    resident: inRunOrder("memory"),
  };
}

// --- rendering -------------------------------------------------------------

const fixed = (value, digits = 1) =>
  value === null || value === undefined ? "unknown" : value.toFixed(digits);
const spread = (summary, digits = 1) =>
  summary === null
    ? "unknown"
    : `${fixed(summary.median, digits)} (${fixed(summary.min, digits)}–${fixed(summary.max, digits)}, ` +
      `spread ${fixed(summary.spreadPct, 0)}%)`;

function paragraph(verdict, { label, unit = "%", lowerIsBetter = false }) {
  if (verdict === null || verdict === undefined) return `- **${label}**: not measured.`;
  const direction = verdict.medianPct > 0 ? "higher" : "lower";
  const better = lowerIsBetter === verdict.medianPct < 0;
  const counted = `${verdict.medianPct > 0 ? verdict.higher : verdict.lower} of ${verdict.n} repetitions put it ${direction}`;
  const settled = !verdict.enough
    ? `Too few repetitions (${verdict.n}) to settle a direction.`
    : verdict.agreed
      ? `Every one of the ${verdict.n} repetitions agreed on the direction${better ? ", the better one" : ""}.`
      : "**The repetitions disagree on the direction: no measurable difference at this noise floor.**";
  return (
    `- **${label}**: median ${fixed(Math.abs(verdict.medianPct))}${unit} ${direction} ` +
    `(${counted}), per-repetition differences from ${fixed(verdict.minPct)}${unit} to ` +
    `${fixed(verdict.maxPct)}${unit}. ${settled}`
  );
}

function render(report) {
  const lines = [];
  const say = (text = "") => lines.push(text);
  const pairingRevs = report.options.pairAxis === "rev";
  const portOf = (arm) => report.listeners.find((listener) => listener.arm === arm)?.gateway;

  say(
    `# Throughput and memory, ${pairingRevs ? "revision against revision" : "configuration against configuration"}, one machine`,
  );
  say();
  say(`- Started: ${report.environment.startedAt}`);
  say(
    `- Machine: ${report.environment.platform}, ${report.environment.cores} cores, ` +
      `${report.environment.cpu}, ${report.environment.memoryGib} GiB`,
  );
  say(`- Toolchain: ${report.environment.rustc}, profile ${report.environment.profile}`);
  say(`- Load generator: ${report.environment.oha}, ${report.options.workerThreads} worker threads, on this machine`);
  say(
    `- Shape: ${report.options.reps} repetitions of ${report.options.windowSeconds} s at ` +
      `${report.options.connections} connections, alternating between ` +
      `${pairingRevs ? "revisions" : "configurations"}, each ` +
      `preceded by a ${report.options.controlSeconds} s control; memory ` +
      `${report.options.memoryReps} × ${report.options.memorySeconds} s at ` +
      `${report.options.memoryConnections} connections`,
  );
  say(
    pairingRevs
      ? `- Paired axis: the revision. Each scenario below is a comparison of its own, ` +
          `and inside it one resident gateway per revision.`
      : `- Paired axis: the configuration. Each revision below is a comparison of its own, ` +
          `and inside it one resident gateway per configuration, so the arms of a pair ` +
          `differ in the configuration and in nothing else — same binary, same backend, ` +
          `same minute, windows seconds apart.`,
  );
  if (pairingRevs) {
    say(
      `- Revisions: ${report.builds
        .map((built) => `${built.revision} (${built.short}) on port ${portOf(built.revision)}`)
        .join(", ")}`,
    );
  } else {
    say(
      `- Revisions: ${report.builds
        .map((built) => `${built.revision} (${built.short})`)
        .join(", ")}; the arms of each comparison are configurations of one of them`,
    );
    say(
      `- Configurations: ${report.options.scenarios
        .map((name) => `${name} on port ${portOf(name)}`)
        .join(", ")}`,
    );
  }
  say(
    `- Backends: one process on ports ${report.environment.ports.backendA} and ` +
      `${report.environment.ports.backendC}, a second on ${report.environment.ports.backendB}; ` +
      `every port assigned by the operating system`,
  );
  say(
    `- Background CPU with nothing of ours running: ` +
      `${fixed(report.environment.backgroundCpuPctBefore)}% before the run, ` +
      `${fixed(report.environment.backgroundCpuPctAfter)}% after it, across all cores`,
  );
  if (report.environment.note !== "") say(`- Note: ${report.environment.note}`);
  for (const built of report.builds) {
    if (built.uncommittedChanges) {
      say(`- **${built.revision} carried uncommitted changes**: its numbers describe no commit.`);
    }
  }
  if (report.options.reps < 3) say("- **Fewer than three repetitions: there is no spread to report.**");
  if (report.options.allowBusy) {
    say("- **Started with `--allow-busy`**: the machine was over the background-CPU");
    say("  limit, so the spreads below include somebody else's work.");
  }
  say();
  say("Each figure is the median of the repetitions with the range and the");
  say("spread (range over median) beside it. The comparison below each table is");
  say("paired: one difference per repetition, measured seconds apart, then the");
  say("median of those differences and the range of them. A set of differences");
  say("that straddles zero is no difference.");
  say();
  say("This is loopback on one developer machine, with the load generator");
  say("competing for the same cores as the gateway and the backend. It compares");
  if (pairingRevs) {
    say("revisions of this gateway with each other and describes no production");
    say("ceiling.");
  } else {
    say("configurations of one revision of this gateway with each other and");
    say("describes no production ceiling.");
  }

  for (const group of report.groups) {
    say();
    say(`## ${group.heading}`);
    if (!pairingRevs) {
      say();
      say(
        `The arms: ${group.arms.map((entry) => `**${entry.arm}**, ${entry.title}`).join("; ")}.`,
      );
    }
    say();
    say(
      `Control, straight to the backend: ${spread(group.control.rps, 0)} req/s, ` +
        `p50 ${spread(group.control.p50Ms, 2)} ms. That spread is the noise floor of the ` +
        `machine. Somebody else's work took ${spread(group.control.backgroundCpuPct, 0)}% ` +
        `of all cores in the gaps between the repetitions.`,
    );
    say();
    say(`| ${group.armColumn} | req/s | share of control % | p50 ms | p99 ms | RSS idle MiB | RSS median MiB | RSS peak MiB | non-200 |`);
    say("|---|---|---|---|---|---|---|---|---|");
    for (const entry of group.arms) {
      say(
        `| ${entry.arm} (${entry.sha}) | ${spread(entry.rps, 0)} | ${spread(entry.shareOfControl, 0)} | ` +
          `${spread(entry.p50Ms, 2)} | ${spread(entry.p99Ms, 2)} | ${spread(entry.rssIdleMib)} | ` +
          `${spread(entry.rssMedianMib)} | ${spread(entry.rssPeakMib)} | ${entry.nonOk} |`,
      );
    }
    for (const entry of group.arms) {
      if (entry.errors.length > 0) {
        say();
        say(`${entry.arm} saw these transport errors: ${entry.errors.join(", ")}.`);
      }
    }
    if (group.missing.length > 0) {
      say();
      say(
        pairingRevs
          ? `${group.missing.join(", ")} cannot express this configuration, so ` +
              `nothing here is a comparison against it. Read these figures against the ` +
              `same revision's single-target ones: the cost of a capability that did not exist.`
          : `This revision rejects ${group.missing.join(", ")}, so that arm is missing ` +
              `and there is nothing paired against it here.`,
      );
    }
    for (const entry of group.arms) {
      if (entry.rotation !== null) {
        say();
        say(`Backends that answered six sequential requests on ${entry.arm}: ${entry.rotation.join(", ")}.`);
      }
    }
    if (!pairingRevs) {
      for (const entry of group.arms) {
        if (entry.caveat !== null) {
          say();
          say(`${entry.arm}: ${entry.caveat}`);
        }
      }
    }
    for (const comparison of group.paired) {
      say();
      say(`Paired, ${comparison.of} against ${comparison.against}:`);
      say();
      say(paragraph(comparison.rps, { label: "Throughput" }));
      say(paragraph(comparison.p50Ms, { label: "p50 latency", lowerIsBetter: true }));
      say(paragraph(comparison.p99Ms, { label: "p99 latency", lowerIsBetter: true }));
      say(paragraph(comparison.rssMedianMib, { label: "Resident memory", lowerIsBetter: true }));
    }
  }

  say();
  say("## What this does not cover");
  say();
  say("- TLS on either side, request bodies, response streaming, chunked");
  say("  transfer, and anything beyond a small-body GET over keep-alive.");
  say("- Any machine but this one, and any load pattern but this one.");
  say("- Production throughput: the client, the gateway and the backend shared");
  say(`  these ${report.environment.cores} cores over loopback, and a real deployment shares none`);
  say("  of that.");
  say("- Peak memory over a process lifetime. The memory figures are resident");
  say("  memory sampled every 250 ms inside the memory window.");
  say();
  return `${lines.join("\n")}\n`;
}

await main();
