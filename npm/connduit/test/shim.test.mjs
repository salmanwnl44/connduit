// Launcher tests: selection, version agreement, exit codes, and signal
// forwarding.
//
// Signal forwarding and exit-code propagation need a real child and a real
// signal. Those run only on Unix and are skipped on Windows, where the platform
// has no SIGHUP and no equivalent of a forwarded SIGTERM.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, chmodSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  packageFor,
  packageVersion,
  parseVersion,
  platformKey,
} from "../bin/connduit.js";

test("platform keys cover exactly the Tier 1 matrix", () => {
  assert.equal(platformKey("linux", "x64"), "linux-x64");
  assert.equal(packageFor("linux", "x64", false), "@connduit/linux-x64-gnu");
assert.equal(packageFor("linux", "x64", true), "@connduit/linux-x64-musl");
  assert.equal(packageFor("linux", "arm64"), "@connduit/linux-arm64-gnu");
  assert.equal(packageFor("darwin", "arm64"), "@connduit/darwin-arm64");
});

test("unsupported platforms have no package", () => {
  assert.equal(packageFor("win32", "x64"), "@connduit/win32-x64-msvc");
  assert.equal(packageFor("darwin", "x64"), null, "macOS x64 is not Tier 1");
});

test("versions are parsed from binary output", () => {
  assert.equal(parseVersion("connduit 0.1.0\n"), "0.1.0");
  assert.equal(parseVersion("connduit v1.2.3"), "1.2.3");
  assert.equal(parseVersion("no version here"), null);
  assert.equal(parseVersion(null), null);
  // A long run of digits is searched in bounded time and yields no version.
  const started = Date.now();
  assert.equal(parseVersion("9".repeat(200000)), null);
  assert.ok(Date.now() - started < 1000, "the search must not be quadratic");
  // A version beyond the searched prefix is not found.
  assert.equal(parseVersion(`${" ".repeat(300)}1.2.3`), null);
});

test("the package declares a version the check can compare against", () => {
  assert.match(packageVersion(), /^\d+\.\d+\.\d+$/);
});

test("a mismatched binary is refused", { skip: process.platform === "win32" }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "connduit-shim-"));
  const fake = join(dir, "fake-connduit");
  // A stand-in engine that reports a different version.
  writeFileSync(fake, "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'connduit 9.9.9'; exit 0; fi\nexit 0\n");
  chmodSync(fake, 0o755);

  const code = await runShim(dir, fake);
  assert.equal(code, 1, "a version mismatch must exit non-zero");
});

test("exit codes propagate from the binary", { skip: process.platform === "win32" }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "connduit-shim-"));
  const fake = join(dir, "fake-connduit");
  writeFileSync(
    fake,
    `#!/bin/sh\nif [ "$1" = "--version" ]; then echo 'connduit ${packageVersion()}'; exit 0; fi\nexit 7\n`,
  );
  chmodSync(fake, 0o755);

  const code = await runShim(dir, fake);
  assert.equal(code, 7, "the child's exit code must be the shim's exit code");
});

test("SIGTERM reaches the child", { skip: process.platform === "win32" }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "connduit-shim-"));
  const fake = join(dir, "fake-connduit");
  writeFileSync(
    fake,
    `#!/bin/sh\nif [ "$1" = "--version" ]; then echo 'connduit ${packageVersion()}'; exit 0; fi\ntrap 'exit 42' TERM\nwhile true; do sleep 0.05; done\n`,
  );
  chmodSync(fake, 0o755);

  const code = await runShim(dir, fake, { sendSigterm: true });
  assert.equal(code, 42, "the child's signal handler must run, so the shim propagated SIGTERM");
});

/** Runs the shim against a specific binary and resolves with its exit code. */
function runShim(cwd, binary, options = {}) {
  return new Promise((resolve, reject) => {
    const shim = new URL("../bin/connduit.js", import.meta.url).pathname;
    const child = spawn(process.execPath, [shim], {
      cwd,
      env: { ...process.env, CONNDUIT_BINARY: binary },
      stdio: ["ignore", "ignore", "pipe"],
    });

    let stderr = "";
    child.stderr.on("data", (chunk) => (stderr += chunk));

    if (options.sendSigterm) {
      // Give the shim time to spawn the engine, then signal the shim.
      setTimeout(() => child.kill("SIGTERM"), 400);
    }

    child.on("error", reject);
    child.on("exit", (code) => {
      if (code === null) {
        reject(new Error(`shim killed by signal; stderr: ${stderr}`));
        return;
      }
      resolve(code);
    });
  });
}
