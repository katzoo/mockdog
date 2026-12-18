// Type-checked in CI with `tsc -p npm/mockdog/test`. It shows the API as a TypeScript user
// sees it. It does not run. It imports "mockdog" by name, so tsc also checks `exports` in
// package.json.

import { execFileSync } from "node:child_process";
import { startMockdog, type MockdogServer, type Scenario, type TranscriptSummary } from "mockdog";

const scenario: Scenario = {
  spec_version: 1,
  turns: [
    {
      id: "run-rm",
      reply: { tool_calls: [{ id: "call_1", name: "Bash", input: { command: "rm -rf build" } }] },
    },
    { id: "after-block", expect: { last_tool_result_contains: "blocked" }, reply: { text: "OK." } },
  ],
};

// A typo in a scenario field must not compile, as `deny_unknown_fields` rejects it in Rust.
// @ts-expect-error `nmae` is not a scenario field
const typo: Scenario = { spec_version: 1, turns: [], nmae: "x" };

export async function hookBlocksRm(): Promise<string[]> {
  await using server: MockdogServer = await startMockdog(scenario);
  execFileSync("claude", ["-p", "clean the build dir"], {
    env: { ...process.env, ANTHROPIC_BASE_URL: server.baseUrl, ANTHROPIC_API_KEY: "sk-ant-mock" },
  });
  const transcript: TranscriptSummary = await server.transcript();
  void transcript.records.map((r) => r.request.tool_names);
  return server.problems();
}

export async function fromFile(): Promise<boolean> {
  const server = await startMockdog("examples/anthropic-edit-block.toml", { host: "127.0.0.1" });
  try {
    return (await server.verify()).ok;
  } finally {
    await server.stop();
  }
}

void typo;
