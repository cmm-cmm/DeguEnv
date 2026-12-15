#!/usr/bin/env node
// Builds the npm packages of a release from the archives release.yml makes.
//
//   node scripts/release/npm-pack.mjs <version> <archives-dir> <out-dir> [--allow-missing]
//
// <archives-dir> holds deguenv-v<version>-<archive-platform>.tar.gz / .zip (the release assets).
// <out-dir> receives one folder per package, ready for `npm publish`: the @cmm_cmm/deguenv-<platform>
// packages (Linux x64/ARM64, Windows x64), each with one binary and `os`/`cpu`/`libc` fields so npm
// installs only the matching one, and `deguenv`, the launcher that lists them as optionalDependencies.
// Publish the platform packages first, then `deguenv`. --allow-missing skips targets without an archive.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

/** Rust target -> release archive name + npm package metadata. Windows on ARM runs x64 via emulation. */
export const TARGETS = [
  {
    target: "x86_64-unknown-linux-gnu",
    archivePlatform: "linux-x86_64",
    pkg: "linux-x64",
    os: ["linux"],
    cpu: ["x64"],
    libc: ["glibc"],
    exe: "deguenv",
    ext: "tar.gz",
  },
  {
    target: "aarch64-unknown-linux-gnu",
    archivePlatform: "linux-aarch64",
    pkg: "linux-arm64",
    os: ["linux"],
    cpu: ["arm64"],
    libc: ["glibc"],
    exe: "deguenv",
    ext: "tar.gz",
  },
  {
    target: "x86_64-pc-windows-msvc",
    archivePlatform: "windows-x86_64",
    pkg: "win32-x64",
    os: ["win32"],
    cpu: ["x64", "arm64"],
    exe: "deguenv.exe",
    ext: "zip",
  },
];

const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

function fail(message) {
  console.error(`npm-pack: ${message}`);
  process.exit(1);
}

/** Extracts `archive` into a new temporary folder and returns that folder. */
function extract(archive) {
  const into = fs.mkdtempSync(path.join(os.tmpdir(), "deguenv-npm-"));
  // bsdtar (Windows) reads both formats; GNU tar (Linux) needs unzip for .zip. On Windows
  // the system bsdtar is named in full: a GNU tar earlier in PATH (Git Bash) reads `C:` as a host.
  if (archive.endsWith(".zip") && process.platform === "linux") {
    execFileSync("unzip", ["-q", archive, "-d", into], { stdio: "inherit" });
  } else {
    const tar = process.platform === "win32" ? path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe") : "tar";
    execFileSync(tar, ["-xf", archive, "-C", into], { stdio: "inherit" });
  }
  return into;
}

/** The first file named `name` under `folder`. */
function find(folder, name) {
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const full = path.join(folder, entry.name);
    if (entry.isFile() && entry.name === name) return full;
    if (entry.isDirectory()) {
      const found = find(full, name);
      if (found) return found;
    }
  }
  return null;
}

function writeJson(file, value) {
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n");
}

const common = {
  homepage: "https://deguenv.konexforge.com/",
  bugs: "https://github.com/cmm-cmm/DeguEnv/issues",
  license: "MIT",
  author: "KonexForge",
};

function platformPackage(spec, version, archive, out) {
  const folder = path.join(out, spec.pkg);
  fs.mkdirSync(path.join(folder, "bin"), { recursive: true });
  const extracted = extract(archive);
  const binary = find(extracted, spec.exe);
  if (!binary) fail(`${archive} has no ${spec.exe}`);
  const destination = path.join(folder, "bin", spec.exe);
  fs.copyFileSync(binary, destination);
  fs.chmodSync(destination, 0o755);
  fs.rmSync(extracted, { recursive: true, force: true });
  fs.copyFileSync(path.join(root, "LICENSE"), path.join(folder, "LICENSE"));
  fs.writeFileSync(
    path.join(folder, "README.md"),
    `# @cmm_cmm/deguenv-${spec.pkg}\n\nThe \`deguenv\` binary for ${spec.os[0]} ${spec.cpu.join("/")} (${spec.target}).\n` +
      "Install [`deguenv`](https://www.npmjs.com/package/deguenv) instead: it picks this package when it matches your machine.\n",
  );
  writeJson(path.join(folder, "package.json"), {
    name: `@cmm_cmm/deguenv-${spec.pkg}`,
    version,
    description: `The deguenv binary for ${spec.target}. Install the deguenv package instead.`,
    ...common,
    repository: { type: "git", url: "git+https://github.com/cmm-cmm/DeguEnv.git" },
    os: spec.os,
    cpu: spec.cpu,
    ...(spec.libc ? { libc: spec.libc } : {}),
    files: ["bin/", "README.md", "LICENSE"],
    // Yarn PnP must keep the binary on disk to run it.
    preferUnplugged: true,
  });
  return `@cmm_cmm/deguenv-${spec.pkg}`;
}

function launcherPackage(version, out) {
  const source = path.join(root, "npm", "deguenv");
  const folder = path.join(out, "deguenv");
  fs.mkdirSync(path.join(folder, "bin"), { recursive: true });
  fs.copyFileSync(path.join(source, "bin", "deguenv.js"), path.join(folder, "bin", "deguenv.js"));
  fs.chmodSync(path.join(folder, "bin", "deguenv.js"), 0o755);
  fs.copyFileSync(path.join(source, "README.md"), path.join(folder, "README.md"));
  fs.copyFileSync(path.join(root, "LICENSE"), path.join(folder, "LICENSE"));
  const manifest = JSON.parse(fs.readFileSync(path.join(source, "package.json"), "utf8"));
  manifest.version = version;
  // Every platform package, at this exact version (also those skipped with --allow-missing).
  manifest.optionalDependencies = Object.fromEntries(TARGETS.map((spec) => [`@cmm_cmm/deguenv-${spec.pkg}`, version]));
  delete manifest.scripts;
  writeJson(path.join(folder, "package.json"), manifest);
  return "deguenv";
}

function main() {
  const args = process.argv.slice(2).filter((arg) => !arg.startsWith("--"));
  const allowMissing = process.argv.includes("--allow-missing");
  const [rawVersion, archives, out] = args;
  if (!rawVersion || !archives || !out) fail("usage: npm-pack.mjs <version> <archives-dir> <out-dir> [--allow-missing]");
  const version = rawVersion.replace(/^v/, "");
  if (!SEMVER.test(version)) fail(`${rawVersion} is not a version like 0.2.0 or 0.3.0-rc.1`);
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  const built = [];
  for (const spec of TARGETS) {
    const archive = path.join(archives, `deguenv-v${version}-${spec.archivePlatform}.${spec.ext}`);
    if (!fs.existsSync(archive)) {
      if (allowMissing) {
        console.warn(`npm-pack: skipping ${spec.pkg}: no ${path.basename(archive)}`);
        continue;
      }
      fail(`missing ${archive}`);
    }
    built.push(platformPackage(spec, version, archive, out));
  }
  built.push(launcherPackage(version, out));
  // An alpha, beta or rc goes to the `next` dist-tag so `npm install deguenv` keeps the stable one.
  const tag = version.includes("-") ? "next" : "latest";
  console.log(`npm-pack: ${built.length} packages for ${version} in ${out} (dist-tag ${tag})`);
  console.log("Publish the platform packages first, then deguenv:");
  for (const name of built) {
    const folder = name === "deguenv" ? "deguenv" : name.replace("@cmm_cmm/deguenv-", "");
    // A relative path needs ./ or npm reads it as a GitHub owner/repo shorthand.
    const dir = path.join(out, folder).replaceAll("\\", "/");
    console.log(`  npm publish ${path.isAbsolute(dir) ? dir : `./${dir}`} --access public --tag ${tag}`);
  }
}

main();
