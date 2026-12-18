// Runs the npm API against a real mockdog binary. Build it first with `cargo build -p mockdog`,
// or point MOCKDOG_BINARY at one.

import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { copyFileSync, existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const repo = fileURLToPath(new URL("../../../", import.meta.url));
// Make the path absolute: some tests change the current directory.
process.env.MOCKDOG_BINARY = resolve(process.env.MOCKDOG_BINARY ?? `${repo}target/debug/mockdog`);
assert.ok(
  existsSync(process.env.MOCKDOG_BINARY),
  `no mockdog binary at ${process.env.MOCKDOG_BINARY}: run cargo build -p mockdog`
);

const { startMockdog } = await import("../lib/index.mjs");

const ONE_TURN = {
  spec_version: 1,
  turns: [{ id: "greet", expect: { user_prompt_contains: "hello" }, reply: { text: "Hi." } }],
};

function ask(server, text) {
  return fetch(`${server.baseUrl}/v1/messages`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ model: "m", stream: false, messages: [{ role: "user", content: text }] }),
  });
}

async function isListening(baseUrl) {
  try {
    await fetch(`${baseUrl}/__mockdog/health`);
    return true;
  } catch {
    return false;
  }
}

test("a scenario object passes when the request matches", async () => {
  const server = await startMockdog(ONE_TURN);
  assert.match(server.baseUrl, /^http:\/\/127\.0\.0\.1:\d+$/);

  const res = await ask(server, "hello there");
  assert.equal(res.status, 200);
  assert.deepEqual(await server.problems(), []);

  const verify = await server.verify();
  assert.equal(verify.ok, true);
  assert.equal(verify.main_turns_consumed, 1);

  const transcript = await server.transcript();
  assert.equal(transcript.records.length, 1);
  assert.equal(transcript.records[0].turn_id, "greet");
  assert.ok(!JSON.stringify(transcript).includes("hello there"), "transcript has no request text");

  await server.stop();
  await server.stop();
  assert.equal(await isListening(server.baseUrl), false);
});

test("problems list unused turns and failed checks", async () => {
  const server = await startMockdog(ONE_TURN);
  assert.deepEqual(await server.problems(), ["expected 1 main turn(s) to be consumed, got 0"]);

  await ask(server, "wrong");
  assert.deepEqual(await server.problems(), [
    `turn "greet" (seq 1): expected user prompt to contain 'hello', got 5 chars`,
  ]);
  assert.equal((await server.verify()).ok, false);
  await server.stop();
});

test("a scenario file path works", async () => {
  const server = await startMockdog(`${repo}examples/anthropic-edit-block.toml`);
  const problems = await server.problems();
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^expected \d+ main turn\(s\) to be consumed, got 0$/);
  await server.stop();
});

test("an invalid scenario rejects with every validation error", async () => {
  await assert.rejects(
    startMockdog({ spec_version: 99, turns: [] }),
    (err) =>
      err.message.includes("unsupported spec_version 99") &&
      err.message.includes("at least one turn")
  );
});

test("a missing binary rejects with its path", async () => {
  await assert.rejects(
    startMockdog(ONE_TURN, { binary: "/nonexistent/mockdog" }),
    /failed to start \/nonexistent\/mockdog/
  );
});

test("Symbol.asyncDispose stops the server", async () => {
  const server = await startMockdog(ONE_TURN);
  assert.equal(await isListening(server.baseUrl), true);
  await server[Symbol.asyncDispose]();
  assert.equal(await isListening(server.baseUrl), false);
});

/** Runs a Node process that starts a server, prints its URL and ends the way `how` says. */
async function serverFromChild(how) {
  const script = `
    const { startMockdog } = await import(${JSON.stringify(new URL("../lib/index.mjs", import.meta.url).href)});
    const server = await startMockdog(${JSON.stringify(ONE_TURN)});
    console.log(server.baseUrl);
    if (${JSON.stringify(how)} !== "exit") process.kill(process.pid, ${JSON.stringify(how)});
  `;
  const result = await new Promise((resolve) => {
    execFile(
      process.execPath,
      ["--input-type=module", "-e", script],
      { timeout: 10_000 },
      (error, stdout) => resolve({ error, stdout })
    );
  });
  const baseUrl = result.stdout.trim();
  assert.match(baseUrl, /^http:\/\//, `child output: ${JSON.stringify(result)}`);
  // mockdog notices the closed stdin at once. Give the OS a moment to tear it down.
  for (let i = 0; i < 50 && (await isListening(baseUrl)); i++) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  return baseUrl;
}

// The `exit` hook covers a normal exit. Signals skip it, so mockdog must notice that its
// stdin closed. Before that fix, mockdog lived on forever after SIGTERM (a CI timeout) or SIGKILL.
for (const how of ["exit", "SIGTERM", "SIGKILL"]) {
  test(`the server stops when the test process ends with ${how}`, { timeout: 20_000 }, async () => {
    const baseUrl = await serverFromChild(how);
    assert.equal(await isListening(baseUrl), false, "mockdog still listens");
  });
}

test("no temp files stay behind, even without stop()", async () => {
  const dir = mkdtempSync(join(tmpdir(), "mockdog-test-tmp-"));
  const saved = process.env.TMPDIR;
  process.env.TMPDIR = dir;
  try {
    const server = await startMockdog(ONE_TURN);
    assert.deepEqual(readdirSync(dir), [], "the scenario file must be gone once mockdog runs");
    await assert.rejects(startMockdog({ ...ONE_TURN, name: 1n }), /BigInt/);
    await assert.rejects(startMockdog({ spec_version: 99, turns: [] }), /spec_version 99/);
    await assert.rejects(startMockdog(undefined), /scenario must be an object or a file path/);
    // `spawn` throws at once for a path with a NUL byte. The temp file must go anyway.
    await assert.rejects(startMockdog(ONE_TURN, { binary: "mock\0dog" }), /null bytes/);
    assert.deepEqual(readdirSync(dir), []);
    await server.stop();
  } finally {
    if (saved === undefined) delete process.env.TMPDIR;
    else process.env.TMPDIR = saved;
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a server killed from outside gives a clear error, and stop() returns", async () => {
  const server = await startMockdog(ONE_TURN);
  process.kill(server.pid, "SIGKILL");
  await assert.rejects(server.problems(), /mockdog is not running \(it exited with signal SIGKILL\)/);
  await server.stop();
});

test("many servers release every file descriptor", { skip: process.platform !== "linux" }, async () => {
  const fds = () => readdirSync("/proc/self/fd").length;
  const before = fds();
  const servers = await Promise.all(Array.from({ length: 20 }, () => startMockdog(ONE_TURN)));
  await Promise.all(servers.map((server) => server.problems()));
  assert.ok(fds() > before + 20, "each server holds pipes while it runs");
  await Promise.all(servers.map((server) => server.stop()));
  // Fewer is fine: a keep-alive socket from an earlier test may close in the meantime.
  assert.ok(fds() <= before, `${fds()} file descriptors open, ${before} before`);
});

/** Runs `fn` with `dir` as the current directory. */
async function inDir(dir, fn) {
  const saved = process.cwd();
  process.chdir(dir);
  try {
    return await fn();
  } finally {
    process.chdir(saved);
  }
}

test("a scenario path that starts with a dash is not read as an option", async () => {
  const dir = mkdtempSync(join(tmpdir(), "mockdog-test-dash-"));
  try {
    copyFileSync(`${repo}examples/anthropic-edit-block.toml`, join(dir, "-scenario.toml"));
    const server = await inDir(dir, () => startMockdog("-scenario.toml"));
    assert.equal((await server.problems()).length, 1);
    await server.stop();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a binary killed by a signal at start names the signal", { skip: process.platform === "win32" }, async () => {
  // `sh serve ...` runs the file `serve` from the current directory. It needs no exec bit,
  // so this works on a temp dir mounted noexec.
  const dir = mkdtempSync(join(tmpdir(), "mockdog-test-signal-"));
  try {
    writeFileSync(join(dir, "serve"), "kill -KILL $$\n");
    await inDir(dir, () =>
      assert.rejects(startMockdog(ONE_TURN, { binary: "/bin/sh" }), (err) => {
        assert.equal(err.message, "mockdog exited with signal SIGKILL");
        return true;
      })
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
