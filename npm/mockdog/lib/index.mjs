// Starts the native mockdog binary for a test and talks to it over HTTP. The engine stays in
// Rust: this file only runs `mockdog serve` and reads `/__mockdog/verify` and `/transcript`.

import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const require = createRequire(import.meta.url);
const { resolveBinary } = require("./binary.cjs");

const START_TIMEOUT_MS = 10_000;
const MAX_STDERR = 64 * 1024;
const asyncDispose = Symbol.asyncDispose ?? Symbol.for("Symbol.asyncDispose");

// Servers that have not stopped yet. If the test process exits without `stop()`, they stop too.
const running = new Set();
let exitHookInstalled = false;

function stopOnExit(child) {
  running.add(child);
  if (!exitHookInstalled) {
    exitHookInstalled = true;
    process.once("exit", () => {
      for (const c of running) c.kill();
    });
  }
}

/**
 * Starts mockdog for `scenario` on a free port.
 *
 * @param {import("./scenario.mjs").Scenario | string} scenario A scenario object, or the path
 *   of a `.toml` or `.json` scenario file.
 * @param {import("./index.mjs").StartOptions} [options]
 * @returns {Promise<import("./index.mjs").MockdogServer>}
 */
export async function startMockdog(scenario, options = {}) {
  const binary = options.binary ?? resolveBinary();
  const host = options.host ?? "127.0.0.1";

  let dir;
  let path = scenario;
  if (typeof scenario !== "string") {
    dir = await mkdtemp(join(tmpdir(), "mockdog-"));
    path = join(dir, "scenario.json");
    await writeFile(path, JSON.stringify(scenario));
  }

  const child = spawn(binary, ["serve", path, "--host", host, "--port", "0", "--print-port"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  stopOnExit(child);
  // The server must not keep the test process alive. Without this, a script that forgets
  // `stop()` never exits. Then the `exit` hook above never runs.
  setRef(child, false);

  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    if (stderr.length < MAX_STDERR) stderr += chunk;
  });

  let port;
  try {
    port = await readPort(child, binary, () => stderr);
  } catch (err) {
    await stopChild(child, dir);
    throw err;
  }

  const baseUrl = `http://${host.includes(":") ? `[${host}]` : host}:${port}`;
  let stopped;
  return {
    baseUrl,
    host,
    port,
    verify() {
      return getJson(`${baseUrl}/__mockdog/verify`);
    },
    async problems() {
      return (await getJson(`${baseUrl}/__mockdog/verify`)).problems;
    },
    transcript() {
      return getJson(`${baseUrl}/__mockdog/transcript`);
    },
    stop() {
      stopped ??= stopChild(child, dir);
      return stopped;
    },
    [asyncDispose]() {
      return this.stop();
    },
  };
}

/** Waits for the port that `serve --print-port` prints as its first line. */
function readPort(child, binary, stderr) {
  return new Promise((resolve, reject) => {
    const lines = createInterface({ input: child.stdout });
    const finish = (fn, value) => {
      clearTimeout(timer);
      lines.close();
      child.stdout.resume();
      fn(value);
    };
    const timer = setTimeout(
      () => finish(reject, new Error(`mockdog did not print its port within ${START_TIMEOUT_MS} ms`)),
      START_TIMEOUT_MS
    );
    lines.once("line", (line) => {
      const port = Number(line.trim());
      if (Number.isInteger(port) && port > 0) {
        finish(resolve, port);
      } else {
        finish(reject, new Error(`mockdog printed "${line}" instead of a port`));
      }
    });
    child.once("error", (err) =>
      finish(reject, new Error(`mockdog: failed to start ${binary}: ${err.message}`))
    );
    // `close` comes after stderr ends, so the message has the whole error.
    child.once("close", (code) =>
      finish(reject, new Error(`mockdog exited with code ${code}:\n${stderr().trim()}`))
    );
  });
}

function setRef(child, ref) {
  for (const handle of [child, child.stdout, child.stderr]) {
    if (ref) handle?.ref?.();
    else handle?.unref?.();
  }
}

async function stopChild(child, dir) {
  if (child.exitCode === null && child.signalCode === null) {
    // Keep the process alive until mockdog has closed, so `await stop()` returns.
    setRef(child, true);
    const closed = new Promise((resolve) => child.once("close", resolve));
    child.kill();
    await closed;
  }
  running.delete(child);
  if (dir) await rm(dir, { recursive: true, force: true });
}

async function getJson(url) {
  const res = await fetch(url);
  // `/__mockdog/verify` answers 422 when the scenario fails. The body is still the result.
  if (!res.ok && res.status !== 422) {
    throw new Error(`mockdog: GET ${url} returned HTTP ${res.status}`);
  }
  return res.json();
}
