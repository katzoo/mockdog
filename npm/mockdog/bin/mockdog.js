#!/usr/bin/env node
"use strict";

const { spawnSync } = require("node:child_process");

const PLATFORMS = {
  "linux-x64": { pkg: "@mockdog/linux-x64-gnu", bin: "mockdog" },
  "linux-arm64": { pkg: "@mockdog/linux-arm64-gnu", bin: "mockdog" },
  "darwin-arm64": { pkg: "@mockdog/darwin-arm64", bin: "mockdog" },
  "darwin-x64": { pkg: "@mockdog/darwin-x64", bin: "mockdog" },
  "win32-x64": { pkg: "@mockdog/win32-x64-msvc", bin: "mockdog.exe" },
};

const key = `${process.platform}-${process.arch}`;
const target = PLATFORMS[key];

if (!target) {
  console.error(
    `mockdog: unsupported platform ${key}. Build from source with: cargo install mockdog`
  );
  process.exit(1);
}

let binaryPath;
try {
  binaryPath = require.resolve(`${target.pkg}/${target.bin}`);
} catch {
  console.error(
    `mockdog: could not find native binary package '${target.pkg}'.\n` +
      `Make sure optionalDependencies were not disabled (--no-optional), or install from source via cargo.`
  );
  process.exit(1);
}

const result = spawnSync(binaryPath, process.argv.slice(2), {
  stdio: "inherit",
});

if (result.error) {
  console.error(`mockdog: failed to execute ${binaryPath}: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status ?? 1);
