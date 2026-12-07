#!/usr/bin/env node
// The npm launcher: locate the platform binary, verify its version, and hand
// it the process with inherited stdio, signals, and exit code.

import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { constants } from "node:os";

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

/** Platform package names. Windows x64 is Tier 1 from v0.2.0 (ADR-0018). */
const PLATFORM_PACKAGES = {
  "linux-x64": "@connduit/linux-x64-gnu",
  "linux-x64-musl": "@connduit/linux-x64-musl",
  "linux-arm64": "@connduit/linux-arm64-gnu",
  "darwin-arm64": "@connduit/darwin-arm64",
  "win32-x64": "@connduit/win32-x64-msvc",
};

const SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

/** Console events Windows delivers to every process attached to the console. */
const WINDOWS_CONSOLE_SIGNALS = ["SIGINT", "SIGBREAK"];

/**
 * What the launcher does with signals on a platform.
 *
 * On Unix it forwards them, so a container stop drains the gateway instead of
 * killing the shim and orphaning it.
 *
 * On Windows it must not: `child.kill()` there is TerminateProcess, which would
 * end the gateway without a drain. The console already delivers Ctrl+C and
 * Ctrl+Break to the gateway itself, so the launcher only has to stay alive
 * until the child exits. `hold` lists the events it swallows for that.
 */
export function signalPlan(platform = process.platform) {
  return platform === "win32"
    ? { forward: [], hold: WINDOWS_CONSOLE_SIGNALS }
    : { forward: SIGNALS, hold: [] };
}

/** Stable key for the current (or supplied) platform and architecture. */
export function platformKey(platform = process.platform, arch = process.arch) {
  return `${platform}-${arch}`;
}

/**
 * Whether the running Linux process uses musl rather than glibc.
 *
 * Node reports the glibc version when it is dynamically linked against glibc;
 * an Alpine image reports none. This is only meaningful on Linux.
 */
export function isMusl() {
  try {
    return !process.report?.getReport?.().header?.glibcVersionRuntime;
  } catch {
    return false;
  }
}

/**
 * The optional dependency that should carry this platform's binary, or null.
 *
 * `musl` is explicit so tests can ask for either Linux C library on any host;
 * when omitted it is detected only for the host's own Linux platform.
 */
export function packageFor(platform = process.platform, arch = process.arch, musl) {
  const usesMusl =
    musl ?? (platform === "linux" && platform === process.platform && isMusl());

  const key = usesMusl ? `${platformKey(platform, arch)}-musl` : platformKey(platform, arch);
  return PLATFORM_PACKAGES[key] ?? null;
}

/**
 * Extracts a semantic version from a binary's version output.
 *
 * The output comes from whatever binary `CONNDUIT_BINARY` points at, so it is
 * not trusted: only its first 256 characters are searched, and each number is
 * at most nine digits, which keeps the search linear in the input.
 */
export function parseVersion(output) {
  const text = String(output ?? "").slice(0, 256);
  const match = /(\d{1,9}\.\d{1,9}\.\d{1,9})/.exec(text);
  return match ? match[1] : null;
}

/**
 * Resolves the binary to run.
 *
 * `CONNDUIT_BINARY` wins, so a user can point at a locally built binary. Otherwise
 * the platform package is resolved and its bundled binary used.
 */
export function locateBinary(env = process.env) {
  if (env.CONNDUIT_BINARY) {
    return env.CONNDUIT_BINARY;
  }

  const pkgName = packageFor();
  if (!pkgName) {
    return null;
  }

  try {
    const manifest = require.resolve(`${pkgName}/package.json`);
    const binary = join(dirname(manifest), process.platform === "win32" ? "connduit.exe" : "connduit");
    return existsSync(binary) ? binary : null;
  } catch {
    return null;
  }
}

/** Reads the version this package declares. */
export function packageVersion() {
  return JSON.parse(readFileSync(join(here, "..", "package.json"), "utf8")).version;
}

/** Forwards the terminating signals so the child shuts down, not just the shim. */
export function forwardSignals(child, signals = signalPlan().forward) {
  for (const signal of signals) {
    if (!constants.signals || constants.signals[signal] === undefined) {
      continue;
    }
    process.on(signal, () => child.kill(signal));
  }
}

/** Keeps the launcher alive through events the child handles by itself. */
export function holdSignals(signals = signalPlan().hold) {
  for (const signal of signals) {
    process.on(signal, () => {});
  }
}

function fail(message) {
  process.stderr.write(`connduit: ${message}\n`);
  process.exit(1);
}

async function main() {
  const binary = locateBinary();
  if (!binary) {
    fail(
      `no binary for ${platformKey()}. ` +
        `Supported: ${Object.keys(PLATFORM_PACKAGES).join(", ")}. ` +
        `Set CONNDUIT_BINARY to use a local build.`,
    );
  }

  if (!existsSync(binary)) {
    fail(`CONNDUIT_BINARY points at ${binary}, which does not exist`);
  }

  // Version agreement: the launcher and the engine must not drift.
  const version = parseVersion(
    await new Promise((resolve) => {
      const probe = spawn(binary, ["--version"], { stdio: ["ignore", "pipe", "ignore"] });
      let out = "";
      probe.stdout.on("data", (chunk) => (out += chunk));
      probe.on("error", () => resolve(null));
      probe.on("exit", () => resolve(out));
    }),
  );

  if (version === null) {
    // A finding, not a bug: the binary must expose --version for this check.
    fail(`${binary} does not report a version; cannot verify it matches package ${packageVersion()}`);
  }
  if (version !== packageVersion()) {
    fail(`binary version ${version} does not match package ${packageVersion()}`);
  }

  const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
  forwardSignals(child);
  holdSignals();

  child.on("exit", (code, signal) => {
    if (signal) {
      process.exit(128 + (constants.signals[signal] ?? 0));
    }
    process.exit(code ?? 1);
  });
}

const invokedDirectly =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;

if (invokedDirectly) {
  await main();
}
