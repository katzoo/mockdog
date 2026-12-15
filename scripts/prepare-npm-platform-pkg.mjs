#!/usr/bin/env node
import { chmodSync, copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const TARGETS = {
  "x86_64-unknown-linux-gnu": {
    name: "@mockdog/linux-x64-gnu",
    os: ["linux"],
    cpu: ["x64"],
    libc: ["glibc"],
    bin: "mockdog",
  },
  "aarch64-unknown-linux-gnu": {
    name: "@mockdog/linux-arm64-gnu",
    os: ["linux"],
    cpu: ["arm64"],
    libc: ["glibc"],
    bin: "mockdog",
  },
  "aarch64-apple-darwin": {
    name: "@mockdog/darwin-arm64",
    os: ["darwin"],
    cpu: ["arm64"],
    bin: "mockdog",
  },
  "x86_64-apple-darwin": {
    name: "@mockdog/darwin-x64",
    os: ["darwin"],
    cpu: ["x64"],
    bin: "mockdog",
  },
  "x86_64-pc-windows-msvc": {
    name: "@mockdog/win32-x64-msvc",
    os: ["win32"],
    cpu: ["x64"],
    bin: "mockdog.exe",
  },
};

const [, , targetTriple, version, binaryPath, outDir] = process.argv;

if (!targetTriple || !version || !binaryPath || !outDir) {
  console.error(
    "Usage: node scripts/prepare-npm-platform-pkg.mjs <target-triple> <version> <binary-path> <out-dir>"
  );
  process.exit(1);
}

const meta = TARGETS[targetTriple];
if (!meta) {
  console.error(`Unknown target triple: ${targetTriple}`);
  process.exit(1);
}

const destDir = resolve(outDir);
mkdirSync(destDir, { recursive: true });

const destBin = join(destDir, meta.bin);
copyFileSync(resolve(binaryPath), destBin);
if (!meta.bin.endsWith(".exe")) {
  chmodSync(destBin, 0o755);
}

const pkgJson = {
  name: meta.name,
  version,
  description: `Prebuilt native binary for mockdog (${targetTriple})`,
  license: "MIT",
  author: "katzoo",
  repository: {
    type: "git",
    url: "git+https://github.com/katzoo/mockdog.git",
  },
  os: meta.os,
  cpu: meta.cpu,
  ...(meta.libc ? { libc: meta.libc } : {}),
  files: [meta.bin],
};

writeFileSync(join(destDir, "package.json"), `${JSON.stringify(pkgJson, null, 2)}\n`);
console.log(`Prepared ${meta.name}@${version} in ${destDir}`);
