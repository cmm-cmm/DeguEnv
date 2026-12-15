#!/usr/bin/env node
// Runs the deguenv binary that npm installed for this machine.
//
// The binary comes from one of the @cmm_cmm/deguenv-<platform> packages listed in
// optionalDependencies: npm installs only the one whose `os`, `cpu` and `libc` match.
// This file finds it and runs it with the same arguments, terminal and exit code.
// DEGUENV_BINARY points at another binary.
"use strict";

const { spawn } = require("node:child_process");
const path = require("node:path");
const fs = require("node:fs");

/** The @cmm_cmm/deguenv-* package for a platform, or null when there is none. */
function packageFor(platform, arch, musl) {
  if (platform === "linux" && !musl && arch === "x64") return "@cmm_cmm/deguenv-linux-x64";
  if (platform === "linux" && !musl && arch === "arm64") return "@cmm_cmm/deguenv-linux-arm64";
  // Windows on ARM runs the x64 build through emulation, so it uses that package too.
  if (platform === "win32" && (arch === "x64" || arch === "arm64")) return "@cmm_cmm/deguenv-win32-x64";
  return null;
}

/** Whether this Linux uses musl (Alpine) instead of glibc: Node's report names the glibc it found. */
function isMusl() {
  if (process.platform !== "linux") return false;
  try {
    const header = process.report && process.report.getReport().header;
    return Boolean(header) && !header.glibcVersionRuntime;
  } catch {
    return false;
  }
}

function binaryName(platform) {
  return platform === "win32" ? "deguenv.exe" : "deguenv";
}

/** The binary to run, or an error message telling the user what to do. */
function locate() {
  if (process.env.DEGUENV_BINARY) return { binary: process.env.DEGUENV_BINARY };
  const musl = isMusl();
  const name = packageFor(process.platform, process.arch, musl);
  const where = `${process.platform} ${process.arch}${musl ? " (musl)" : ""}`;
  if (!name) {
    return {
      error:
        `deguenv has no prebuilt binary for ${where}.\n` +
        "Build it from source with Rust (cargo install --locked --git https://github.com/cmm-cmm/DeguEnv)\n" +
        "or download a release: https://github.com/cmm-cmm/DeguEnv/releases",
    };
  }
  let directory;
  try {
    directory = path.dirname(require.resolve(`${name}/package.json`));
  } catch {
    return {
      error:
        `The package ${name} with the deguenv binary for ${where} is not installed.\n` +
        "npm skips optional dependencies with --omit=optional or --no-optional, and some installs\n" +
        "skip them after a failure. Reinstall deguenv without those flags, for example:\n" +
        "  npm install --global deguenv@latest",
    };
  }
  const binary = path.join(directory, "bin", binaryName(process.platform));
  if (!fs.existsSync(binary)) return { error: `${name} is installed but ${binary} is missing. Reinstall deguenv.` };
  return { binary };
}

function main() {
  const found = locate();
  if (found.error) {
    process.stderr.write(found.error + "\n");
    process.exit(1);
  }
  // The TUI owns the terminal: Ctrl+C reaches it directly (same process group), so this process
  // ignores the signals and waits for its exit code instead of dying first.
  const child = spawn(found.binary, process.argv.slice(2), { stdio: "inherit", windowsHide: false });
  const forward = (signal) => {
    if (process.platform !== "win32" && !child.killed) {
      try {
        child.kill(signal);
      } catch {}
    }
  };
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP", "SIGBREAK"]) {
    try {
      process.on(signal, () => (signal === "SIGINT" ? undefined : forward(signal)));
    } catch {}
  }
  child.on("error", (error) => {
    process.stderr.write(`Could not start ${found.binary}: ${error.message}\n`);
    process.exit(1);
  });
  child.on("exit", (code, signal) => {
    if (signal) {
      // End the same way the binary did, so shells see the same status.
      process.removeAllListeners(signal);
      process.kill(process.pid, signal);
      return;
    }
    process.exit(code === null ? 1 : code);
  });
}

if (require.main === module) {
  main();
}

module.exports = { packageFor, binaryName };
