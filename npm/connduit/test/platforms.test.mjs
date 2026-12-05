// The platform packages must stay in lockstep with the launcher that selects
// them: one package per Tier 1 target, same version, correct os/cpu.
//
// The binary itself is added by the release workflow; this test guards the
// manifests that make the selection work.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { packageFor, packageVersion, signalPlan } from "../bin/connduit.js";

const here = dirname(fileURLToPath(import.meta.url));
const platforms = join(here, "..", "..", "platforms");

const EXPECTED = {
  "linux-x64-gnu": { name: "@connduit/linux-x64-gnu", os: "linux", cpu: "x64", musl: false },
  "linux-x64-musl": { name: "@connduit/linux-x64-musl", os: "linux", cpu: "x64", musl: true },
  "linux-arm64-gnu": { name: "@connduit/linux-arm64-gnu", os: "linux", cpu: "arm64", musl: false },
  "darwin-arm64": { name: "@connduit/darwin-arm64", os: "darwin", cpu: "arm64", musl: false },
  "win32-x64-msvc": {
    name: "@connduit/win32-x64-msvc",
    os: "win32",
    cpu: "x64",
    musl: false,
    binary: "connduit.exe",
  },
};

test("there is one platform package per Tier 1 npm target", () => {
  assert.deepEqual(readdirSync(platforms).sort(), Object.keys(EXPECTED).sort());
});

test("platform manifests are in lockstep with the launcher", () => {
  for (const [dir, expected] of Object.entries(EXPECTED)) {
    const manifest = JSON.parse(
      readFileSync(join(platforms, dir, "package.json"), "utf8"),
    );

    assert.equal(manifest.name, expected.name, `${dir} name`);
    assert.equal(manifest.version, packageVersion(), `${dir} version`);
    assert.deepEqual(manifest.os, [expected.os], `${dir} os`);
    assert.deepEqual(manifest.cpu, [expected.cpu], `${dir} cpu`);
    assert.deepEqual(manifest.files, [expected.binary ?? "connduit"], `${dir} ships the binary`);

    assert.equal(
      packageFor(expected.os, expected.cpu, expected.musl),
      expected.name,
      `${dir} is what the launcher selects`,
    );
  }
});

test("the launcher has no package for an unsupported platform", () => {
  assert.equal(packageFor("win32", "arm64"), null, "no Windows ARM64 target");
  assert.equal(packageFor("darwin", "x64"), null);
  assert.equal(packageFor("linux", "arm64", true), null, "no musl ARM64 target");
});

test("every platform package is an optional dependency of the launcher", () => {
  const launcher = JSON.parse(readFileSync(join(here, "..", "package.json"), "utf8"));

  assert.deepEqual(
    Object.keys(launcher.optionalDependencies).sort(),
    Object.values(EXPECTED)
      .map((expected) => expected.name)
      .sort(),
  );
  for (const version of Object.values(launcher.optionalDependencies)) {
    assert.equal(version, packageVersion());
  }
});

test("signals are forwarded on Unix and left to the console on Windows", () => {
  assert.deepEqual(signalPlan("linux"), { forward: ["SIGINT", "SIGTERM", "SIGHUP"], hold: [] });
  assert.deepEqual(signalPlan("darwin").forward, ["SIGINT", "SIGTERM", "SIGHUP"]);

  // Forwarding on Windows would be TerminateProcess: a kill, not a drain.
  assert.deepEqual(signalPlan("win32"), { forward: [], hold: ["SIGINT", "SIGBREAK"] });
});
