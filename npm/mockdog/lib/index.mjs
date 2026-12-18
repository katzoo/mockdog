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
// A signal (SIGTERM, SIGKILL) skips this hook. Then `--exit-on-stdin-close` stops mockdog.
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
    // Serialize first: a value JSON cannot hold (a BigInt) must fail before the temp dir exists.
    const json = JSON.stringify(scenario);
    dir = await mkdtemp(join(tmpdir(), "mockdog-"));
    path = join(dir, "scenario.json");
    await writeFile(path, json);
  }

  // stdin stays open and unused. When this process dies, even from SIGKILL, the OS closes it
  // and mockdog exits.
  const args = ["serve", path, "--host", host, "--port", "0", "--print-port", "--exit-on-stdin-close"];
  const child = spawn(binary, args, { stdio: ["pipe", "pipe", "pipe"] });
  const exit = { code: null, signal: null, done: false };
  const closed = new Promise((resolve) => {
    child.once("close", (code, signal) => {
      Object.assign(exit, { code, signal, done: true });
      running.delete(child);
      resolve();
    });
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
    port = await readPort(child, binary, closed, () => stderr);
  } finally {
    // mockdog reads the scenario once at start. Remove it now, so no path can leak it.
    if (dir) await rm(dir, { recursive: true, force: true });
  }

  const baseUrl = `http://${host.includes(":") ? `[${host}]` : host}:${port}`;
  const getJson = async (route) => {
    let res;
    try {
      res = await fetch(`${baseUrl}${route}`);
    } catch (err) {
      // A crashed mockdog fails the request before Node reports the exit. Wait a moment for it.
      await Promise.race([closed, new Promise((resolve) => setTimeout(resolve, 200).unref())]);
      if (exit.done) {
        const how = exit.signal ? `signal ${exit.signal}` : `code ${exit.code}`;
        throw new Error(`mockdog is not running (it exited with ${how}):\n${stderr.trim()}`);
      }
      throw err;
    }
    // `/__mockdog/verify` answers 422 when the scenario fails. The body is still the result.
    if (!res.ok && res.status !== 422) {
      throw new Error(`mockdog: GET ${route} returned HTTP ${res.status}`);
    }
    return res.json();
  };

  let stopped;
  return {
    baseUrl,
    host,
    port,
    pid: child.pid,
    verify() {
      return getJson("/__mockdog/verify");
    },
    async problems() {
      return (await getJson("/__mockdog/verify")).problems;
    },
    transcript() {
      return getJson("/__mockdog/transcript");
    },
    stop() {
      stopped ??= stopChild(child, closed, exit);
      return stopped;
    },
    [asyncDispose]() {
      return this.stop();
    },
  };
}

/** Waits for the port that `serve --print-port` prints as its first line. */
async function readPort(child, binary, closed, stderr) {
  const lines = createInterface({ input: child.stdout });
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(
        () => reject(new Error(`mockdog did not print its port within ${START_TIMEOUT_MS} ms`)),
        START_TIMEOUT_MS
      );
      lines.once("line", (line) => {
        const port = Number(line.trim());
        if (Number.isInteger(port) && port > 0) resolve(port);
        else reject(new Error(`mockdog printed "${line}" instead of a port`));
      });
      child.once("error", (err) =>
        reject(new Error(`mockdog: failed to start ${binary}: ${err.message}`))
      );
      // `close` comes after stderr ends, so the message has the whole error.
      closed.then(() =>
        reject(new Error(`mockdog exited with code ${child.exitCode}:\n${stderr().trim()}`))
      );
    });
  } catch (err) {
    child.kill();
    throw err;
  } finally {
    clearTimeout(timer);
    lines.close();
    child.stdout.resume();
  }
}

function setRef(child, ref) {
  for (const handle of [child, child.stdin, child.stdout, child.stderr]) {
    if (ref) handle?.ref?.();
    else handle?.unref?.();
  }
}

async function stopChild(child, closed, exit) {
  if (!exit.done) {
    // Keep the process alive until mockdog has closed, so `await stop()` returns.
    setRef(child, true);
    child.kill();
  }
  await closed;
}
