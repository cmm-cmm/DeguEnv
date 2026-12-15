"use strict";
// node --test npm/deguenv/test/launcher.test.js
const test = require("node:test");
const assert = require("node:assert");
const { spawnSync } = require("node:child_process");
const path = require("node:path");
const { packageFor, binaryName } = require("../bin/deguenv.js");

const launcher = path.join(__dirname, "..", "bin", "deguenv.js");

test("each supported platform maps to its package", () => {
  assert.strictEqual(packageFor("linux", "x64", false), "@cmm_cmm/deguenv-linux-x64");
  assert.strictEqual(packageFor("linux", "arm64", false), "@cmm_cmm/deguenv-linux-arm64");
  assert.strictEqual(packageFor("win32", "x64", false), "@cmm_cmm/deguenv-win32-x64");
  // Windows on ARM runs the x64 build.
  assert.strictEqual(packageFor("win32", "arm64", false), "@cmm_cmm/deguenv-win32-x64");
});

test("platforms without a build get no package", () => {
  assert.strictEqual(packageFor("linux", "x64", true), null, "musl");
  assert.strictEqual(packageFor("linux", "ia32", false), null);
  assert.strictEqual(packageFor("darwin", "arm64", false), null);
  assert.strictEqual(packageFor("freebsd", "x64", false), null);
  assert.strictEqual(binaryName("win32"), "deguenv.exe");
  assert.strictEqual(binaryName("linux"), "deguenv");
});

test("arguments, output and the exit code pass through DEGUENV_BINARY", () => {
  // node itself stands in for the binary: it gets the arguments and exits with their code.
  const result = spawnSync(
    process.execPath,
    [launcher, "-e", "console.log(process.argv.slice(1).join(' ')); process.exit(7)", "a", "b c"],
    {
      env: { ...process.env, DEGUENV_BINARY: process.execPath },
      encoding: "utf8",
    },
  );
  assert.strictEqual(result.status, 7, result.stderr);
  assert.strictEqual(result.stdout.trim(), "a b c");
});

test("a missing platform package says how to fix it", () => {
  const env = { ...process.env };
  delete env.DEGUENV_BINARY;
  const result = spawnSync(process.execPath, [launcher, "--version"], { env, encoding: "utf8" });
  // In the repository the platform packages are not installed.
  assert.strictEqual(result.status, 1);
  assert.match(result.stderr, /not installed|no prebuilt binary/);
});
