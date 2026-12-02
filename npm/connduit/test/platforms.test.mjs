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

import { packageFor, packageVersion } from "../bin/connduit.js";

const here = dirname(fileURLToPath(import.meta.url));
const platforms = join(here, "..", "..", "platforms");

const EXPECTED = {
  "linux-x64-gnu": { name: "@salmanwnl/connduit-linux-x64-gnu", os: "linux", cpu: "x64", musl: false },
  "linux-x64-musl": { name: "@salmanwnl/connduit-linux-x64-musl", os: "linux", cpu: "x64", musl: true },
  "linux-arm64-gnu": { name: "@salmanwnl/connduit-linux-arm64-gnu", os: "linux", cpu: "arm64", musl: false },
  "darwin-arm64": { name: "@salmanwnl/connduit-darwin-arm64", os: "darwin", cpu: "arm64", musl: false },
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
    assert.ok(manifest.files.includes("connduit"), `${dir} ships the binary`);

    assert.equal(
      packageFor(expected.os, expected.cpu, expected.musl),
      expected.name,
      `${dir} is what the launcher selects`,
    );
  }
});

test("the launcher has no package for an unsupported platform", () => {
  assert.equal(packageFor("win32", "x64"), null);
  assert.equal(packageFor("darwin", "x64"), null);
  assert.equal(packageFor("linux", "arm64", true), null, "no musl ARM64 target");
});
