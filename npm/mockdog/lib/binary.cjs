"use strict";

// Finds the native mockdog binary. The launcher (bin/mockdog.js) and the API (index.mjs) share it.

const PLATFORMS = {
  "linux-x64": { pkg: "@mockdog/linux-x64-gnu", bin: "mockdog" },
  "linux-arm64": { pkg: "@mockdog/linux-arm64-gnu", bin: "mockdog" },
  "darwin-arm64": { pkg: "@mockdog/darwin-arm64", bin: "mockdog" },
  "darwin-x64": { pkg: "@mockdog/darwin-x64", bin: "mockdog" },
  "win32-x64": { pkg: "@mockdog/win32-x64-msvc", bin: "mockdog.exe" },
};

/**
 * Path of the native binary: `MOCKDOG_BINARY` if set, else the binary from the
 * `@mockdog/<platform>` package that npm installed as an optional dependency.
 *
 * @returns {string}
 */
function resolveBinary() {
  if (process.env.MOCKDOG_BINARY) {
    return process.env.MOCKDOG_BINARY;
  }
  const key = `${process.platform}-${process.arch}`;
  const target = PLATFORMS[key];
  if (!target) {
    throw new Error(
      `mockdog: unsupported platform ${key}. Build from source with: cargo install mockdog`
    );
  }
  try {
    return require.resolve(`${target.pkg}/${target.bin}`);
  } catch {
    throw new Error(
      `mockdog: could not find the native binary package '${target.pkg}'.\n` +
        "Install optional dependencies (do not use --no-optional or --omit=optional), " +
        "or set MOCKDOG_BINARY to a mockdog binary."
    );
  }
}

module.exports = { resolveBinary };
