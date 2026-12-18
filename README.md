# mockdog

**A scripted mock LLM server (HTTP/SSE) for testing AI coding CLIs, their hooks, MCP servers and skills.**

Testing a hook against a real coding agent with a live model is slow, costs money and gives a different answer every run. `mockdog` takes the model's place. You write the model's turns in a scenario file (text, tool calls), point the real CLI at `mockdog` and the CLI runs its normal loop: it executes the tools, fires your hooks and sends the results back. A full session takes well under a second, costs nothing and gives the same result every time.

Then `mockdog` checks what the CLI sent back. For example, you can check that the hook's message reached the model, or that a Stop hook did not block.

> **Status `0.0.1`:** early preview. Anthropic Messages, OpenAI Responses / Chat Completions and the Gemini API work. A record / replay proxy and a browser timeline viewer are planned for `0.1.0`.

## Supported CLIs

| CLI | Protocol | Status |
|---|---|---|
| Claude Code | Anthropic Messages | tested end-to-end (Claude Code 2.1.351) |
| Codex CLI | OpenAI Responses | tested end-to-end (Codex CLI 0.178.0) |
| Gemini CLI | Gemini API | tested end-to-end (Gemini CLI 0.74.0) |
| Antigravity CLI (`agy`) | Gemini API | tested end-to-end (Antigravity CLI 1.5.32) |
| OpenCode 2 | OpenAI Chat Completions, OpenAI Responses, Anthropic Messages | tested end-to-end (OpenCode 2.6.1, all three protocols and a hook bridge) |
| Copilot CLI (BYOK) | Anthropic / OpenAI | should work through a custom provider URL, not tested yet |

See [Hook conformance across CLIs](#hook-conformance-across-clis) for every case tested on each CLI.

## Quickstart

```bash
npx mockdog init                      # writes a starter mockdog.scenario.toml
npx mockdog validate mockdog.scenario.toml
npx mockdog serve mockdog.scenario.toml --port 0 --print-port
npx mockdog run mockdog.scenario.toml -- sh -c 'echo "$MOCKDOG_URL"'
```

`npx` installs a prebuilt native binary (about 1.6 MB, no Node.js runtime needed at run time). To build from source, run `cargo build --release`.

`mockdog run` starts the server on a free port, passes `MOCKDOG_URL` and `MOCKDOG_PORT` to the command after `--`, checks `/__mockdog/verify` when the command exits and returns a non-zero exit code if any turn or expectation fails. If the scenario passes, it returns the exit code of the command (128 + N if a signal N killed it). After Ctrl-C it gives the command 2 seconds to exit, then kills it and returns 130.

Run the CLI in a throwaway `HOME` with a dummy API key, so it never reads your real config or account:

```bash
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT
mkdir -p "$DIR/home" "$DIR/repo"

npx mockdog run mockdog.scenario.toml -- sh -c '
  cd "$1/repo" &&
  HOME="$1/home" \
  GIT_CONFIG_GLOBAL=/dev/null \
  ANTHROPIC_API_KEY="sk-ant-mock" \
  ANTHROPIC_BASE_URL="$MOCKDOG_URL" \
  CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    claude -p "edit src/app.ts" --output-format json --permission-mode bypassPermissions
' _ "$DIR"
```

You can also run `mockdog serve` in the background and query `GET /__mockdog/verify` directly (`200` on pass, `422` with `problems` on failure).

### Codex CLI

Codex has no environment variable for the base URL. Add a custom provider to `config.toml` in a throwaway `CODEX_HOME`:

```toml
# $CODEX_HOME/config.toml
model = "mockdog-model"
model_provider = "mockdog"
approval_policy = "never"

[model_providers.mockdog]
name = "mockdog"
base_url = "http://127.0.0.1:<port>/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0

[features]
hooks = true
```

```bash
CODEX_HOME="$DIR/codex-home" HOME="$DIR/home" \
  codex exec --skip-git-repo-check --dangerously-bypass-hook-trust "fix the bug" < /dev/null
```

Notes:
- Codex runs hooks from `config.toml` only after you trust them. `--dangerously-bypass-hook-trust` skips that check, so use it only in a throwaway sandbox.
- `codex exec` reads extra input from stdin when stdin is not a terminal. Close it with `< /dev/null` in scripts.

### Gemini CLI

Gemini CLI takes the base URL from `GOOGLE_GEMINI_BASE_URL` and needs API key auth in `settings.json`:

```json
// $HOME/.gemini/settings.json
{
  "security": { "auth": { "selectedType": "gemini-api-key" } },
  "privacy": { "usageStatisticsEnabled": false },
  "general": { "enableAutoUpdate": false }
}
```

```bash
HOME="$DIR/home" \
GEMINI_API_KEY="gemini-mock" \
GOOGLE_GEMINI_BASE_URL="http://127.0.0.1:<port>" \
GEMINI_CLI_TRUST_WORKSPACE=true \
  gemini -m gemini-mockdog --approval-mode yolo -p "fix the bug" < /dev/null
```

Notes:
- Always pass `-m` with a model name. With the default `auto` model, Gemini CLI first sends a model classifier request that expects JSON. That request would use a scripted turn.
- Headless runs stop in a folder you have not trusted. `GEMINI_CLI_TRUST_WORKSPACE=true` skips that check, so use it only in a throwaway sandbox.
- Hooks go in the same `settings.json` under `hooks` (`BeforeTool`, `AfterTool`, `AfterAgent` and others). Tool names differ from Claude Code, for example `run_shell_command` instead of `Bash`.

### Antigravity CLI

Antigravity CLI (`agy`) speaks the Gemini API too. It skips the Google sign-in when `modelProvider` is `gemini` and `GEMINI_API_KEY` is set:

```json
// $HOME/.gemini/antigravity-cli/settings.json
{ "modelProvider": "gemini", "enableTelemetry": false }
```

```bash
HOME="$DIR/home" \
GEMINI_API_KEY="gemini-mock" \
GOOGLE_GEMINI_BASE_URL="http://127.0.0.1:<port>" \
  agy -p "fix the bug" --dangerously-skip-permissions < /dev/null
```

Notes:
- Use API key mode only. Never sign in with a Google account in tests.
- Hooks go in `$HOME/.gemini/config/hooks.json` (or `.agents/hooks.json` in the repo) as named groups, for example `{"my-gate": {"PreToolUse": [{"matcher": "run_command", "hooks": [...]}]}}`.
- A hook decides only through JSON on stdout with exit code 0, for example `{"decision": "deny", "reason": "..."}`. Any other exit code counts as a hook failure and the tool call goes ahead. A Claude Code hook that blocks with `exit 2` blocks nothing here.
- The shell tool is `run_command`. Its required arguments are `CommandLine`, `toolSummary` and `WaitMsBeforeAsync`.

### OpenCode

OpenCode 2 is the `@opencode/cli` npm package (`opencode-ai` is OpenCode 1). Add a custom provider in `$XDG_CONFIG_HOME/opencode/opencode.jsonc`. The `package` picks the protocol:

```json
{
  "model": "mockdog/mock-model",
  "providers": {
    "mockdog": {
      "env": ["MOCKDOG_API_KEY"],
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": { "baseURL": "http://127.0.0.1:<port>/v1" },
      "models": { "mock-model": { "name": "Mock model" } }
    }
  }
}
```

| `package` | Protocol |
|---|---|
| `@opencode/ai/providers/openai-compatible` | OpenAI Chat Completions |
| `@opencode/ai/providers/openai-compatible/responses` | OpenAI Responses |
| `@opencode/ai/providers/anthropic-compatible` | Anthropic Messages |

```bash
HOME="$DIR/home" XDG_CONFIG_HOME="$DIR/home/.config" MOCKDOG_API_KEY="dummy" \
  opencode run --standalone --auto --title mockdog "fix the bug" < /dev/null
```

Notes:
- `--standalone` runs a private server for this command. Without it, `opencode run` talks to a background service that outlives the test.
- `--title` skips the session title request. In a scenario without tool calls, that request would use a scripted turn.
- The base URL ends in `/v1` for all three packages. OpenCode adds `/chat/completions`, `/responses` or `/messages`.
- OpenCode has no shell hooks. Hooks are plugins in `$XDG_CONFIG_HOME/opencode/plugins/` or `.opencode/plugins/` (see the next section).

### Rust tests

Rust tests can start the server in the test process instead of running the binary. Turn off the default `cli` feature to skip the binary and its dependencies:

```toml
[dev-dependencies]
mockdog = { version = "0.1", default-features = false }
```

```rust
use mockdog::mockdog_core::{ScenarioFormat, parse_scenario};
use std::process::Command;

#[test]
fn hook_blocks_rm() {
    // parse_scenario also validates the scenario.
    let scenario = parse_scenario(include_str!("block-rm.toml"), ScenarioFormat::Toml).unwrap();
    let server = mockdog::server::spawn(scenario).unwrap();

    Command::new("claude")
        .args(["-p", "clean the build dir"])
        .env("ANTHROPIC_BASE_URL", server.base_url())
        .env("ANTHROPIC_API_KEY", "sk-ant-mock")
        .status()
        .unwrap();

    // The same list as GET /__mockdog/verify. Empty means the scenario passed.
    assert_eq!(server.problems(), Vec::<String>::new());
}
```

`spawn` runs the server on its own thread, so a blocking `Command` is fine, also in `#[tokio::test]`. To run the server on your own tokio runtime, use `mockdog::server::start_server`. Then run the CLI with `tokio::process` or `spawn_blocking`: a blocking call on the runtime's thread stops the server from answering.

### TypeScript and JavaScript tests

The npm package has a small API on top of the binary. It starts `mockdog serve` on a free port and reads `/__mockdog/verify` and `/__mockdog/transcript` for you:

```ts
import { execFileSync } from "node:child_process";
import { startMockdog, type Scenario } from "mockdog";

const scenario: Scenario = {
  spec_version: 1,
  turns: [{ id: "answer", expect: { user_prompt_contains: "build" }, reply: { text: "Done." } }],
};

test("claude answers", async () => {
  await using server = await startMockdog(scenario); // or a path to a .toml or .json file
  execFileSync("claude", ["-p", "clean the build dir"], {
    env: { ...process.env, ANTHROPIC_BASE_URL: server.baseUrl, ANTHROPIC_API_KEY: "sk-ant-mock" },
  });
  expect(await server.problems()).toEqual([]);
});
```

- `Scenario` and `TranscriptSummary` come from the JSON Schemas, so a typo in a scenario field does not compile.
- `startMockdog` rejects with every validation error when the scenario is invalid.
- `server.stop()` or `await using` stops the server. If the test process ends first, even from SIGTERM or SIGKILL, the server stops too: the API keeps mockdog's stdin open and starts it with `--exit-on-stdin-close`.
- `MOCKDOG_BINARY` (or the `binary` option) points the API and `npx mockdog` at another binary, for example one from `cargo build`.

## Scenario

A scenario is a TOML or JSON file with a list of turns. Each main request from the CLI uses the next turn.

```toml
spec_version = 1
name = "edit-blocked-by-hook"

[side_requests]
reply_when_no_tools = "ok"

# Turn 1: the "model" asks for an Edit that a PreToolUse hook should block
[[turns]]
id = "trigger-bad-edit"

[[turns.reply.tool_calls]]
id = "toolu_edit_1"
name = "Edit"

[turns.reply.tool_calls.input]
file_path = "src/app.ts"
old_string = "export const a = 1;"
new_string = "export const a: any = 1;"

# Turn 2: check that the hook's reason came back as an error, then finish
[[turns]]
id = "ack-hook-rejection"

[turns.expect]
last_tool_result_contains = "no-any"
last_tool_result_is_error = true

[turns.reply]
text = "Understood, the hook blocked the edit."
```

More examples are in `examples/`. The JSON Schema for `spec_version = 1` is in `crates/core/schema/scenario.v1.schema.json` (and bundled in the npm package).

An unknown field is an error. A typo such as `new_input_contian` fails `mockdog validate` instead of turning the check off without a word.

### Subagents

A subagent sends its own requests while the main conversation waits, so its turns cannot take their place in the list. A turn with `[turns.when]` takes the first request that matches it, wherever that request arrives. The other turns keep their order for the main conversation:

```toml
[[turns]]
id = "main-delegates"
[[turns.reply.tool_calls]]
id = "call_1"
name = "Agent"                                   # Claude Code's subagent tool
input = { description = "count", prompt = "SUBTASK-1: count files", run_in_background = false }

[[turns]]
id = "subagent-answers"
[turns.when]
first_user_contains = "SUBTASK-1"                # the subagent's conversation starts with its prompt
[turns.reply]
text = "There are 3 files."

[[turns]]
id = "main-finishes"
[turns.expect]
last_tool_result_contains = "3 files"
[turns.reply]
text = "Done."
```

In Claude Code, pass `run_in_background = false`. By default the subagent runs in the background and its result arrives later as a separate message.

### Side requests

Coding CLIs also send background requests with no tools, for example to generate a session title. When the scenario has tool calls, `mockdog` answers these with `reply_when_no_tools` (default `"ok"`) and does not use a scripted turn for them. In a scenario without tool calls, `mockdog` cannot tell these requests from the main one. Turn them off in the CLI instead (OpenCode `--title`, Gemini CLI `-m`).

### Chaos

Each turn can have a `[turns.chaos]` table to test how the CLI handles a slow or broken API:

| Key | Effect |
|---|---|
| `ttft_ms` | delay before the first SSE chunk |
| `chunk_delay_ms` | delay between SSE chunks |
| `fail_once_status` | first attempt fails with this status (`400`-`599`, for example `429` or `529`), the retry gets the turn |
| `retry_after_secs` | `retry-after` header on that failure |
| `drop_after_chunks` | cut the SSE stream after this many chunks |

## Expectations

Each key in `[turns.expect]` is optional. A failed check is stored on the turn and makes `/__mockdog/verify` return `422`.

| Key | Passes when |
|---|---|
| `user_prompt_contains` | the last user text contains the value |
| `last_tool_result_contains` | the last tool result contains the value |
| `last_tool_result_is_error` | the last tool result has this error flag. Anthropic sends `is_error`. In Gemini, a `functionResponse` with an `error` key counts as an error. OpenAI has no such flag |
| `last_tool_use_id` | the last tool result answers this tool call id |
| `new_input_contains` | the input the CLI added after the model's last output contains the value |
| `new_input_not_contains` | the same input does not contain the value |

"New input" is everything after the model's last output in the request (an assistant message, a tool call or a Gemini `model` content): tool results, user text and `system` / `developer` messages. This is where hook output reaches the model. Each CLI puts it in a different place:

| Hook output | Claude Code 2.1.351 | Codex CLI 0.178.0 | Gemini CLI 0.74.0 | Antigravity CLI 1.5.32 |
|---|---|---|---|---|
| context after a tool (`additionalContext` from PostToolUse or AfterTool) | `system` message after the `tool_result` | `developer` message before the `function_call_output` | added to the `functionResponse` itself | no `additionalContext`. PostToolUse `overwriteResult` replaces the tool output |
| tool blocked before it runs (PreToolUse or BeforeTool, `exit 2` + stderr) | error `tool_result` with the stderr | `function_call_output` with the stderr | `functionResponse` with the stderr | only `{"decision":"deny"}` blocks: error `functionResponse` with the reason. `exit 2` does not block |
| a stop hook that blocks (Stop `exit 2` + stderr, AfterAgent `deny`, `agy` Stop `continue`) | new user message, `Stop hook feedback: ...` | new user message, `<hook_prompt ...>...</hook_prompt>` | new user message with the reason only | new user content with the reason |
| any hook, `exit 1` + stderr | not sent to the model | not sent to the model | not sent to the model | not sent to the model (tested with `exit 2`, which is also a failure here) |

`new_input_contains` matches the text and ignores the role, so one scenario works for every CLI. Use `new_input_not_contains` to check that a hook stayed silent.

OpenCode 2.6.1 hooks are plugins, so they have no exit codes. A plugin file is a plain object with `id` and `setup(ctx)`:

| Plugin hook | What the model sees |
|---|---|
| `ctx.tool.hook("execute.before", ...)` that throws | the call does not run, the error message comes back as the tool result |
| `ctx.tool.hook("execute.after", ...)` that sets `event.result.content` | the new text instead of the tool output |
| `ctx.session.hook("experimental.idle", ...)` with `ctx.session.synthetic(...)` | one more request, the text as a user message. The plugin must bound this loop itself |

A plugin can also run shell hooks written for Claude Code. `crates/cli/tests/fixtures/opencode-claude-hooks-bridge.js` is a reference bridge: it reads `.claude/settings.json` and maps OpenCode tool names and input fields to Claude Code's (`shell` to `Bash`, `path` to `file_path`, `oldString` to `old_string`). It turns `exit 2`, `permissionDecision: deny`, `additionalContext` and Stop blocks into what OpenCode allows. The "OpenCode + Claude hooks bridge" column of the conformance matrix runs the same hooks and checks as the Claude Code column.

## Requests after the last turn

If the CLI sends a main request that no unused turn takes (every turn without `when` was used and no `when` turn matches), `mockdog` records it as a failure (`unexpected_requests` in `/__mockdog/verify`). It still answers with a plain text reply that ends the turn, so the CLI stops cleanly instead of retrying a `5xx`.

This is how you check that a Stop hook did *not* block: script only the turns you expect. Any extra turn makes the scenario fail.

## Endpoints

| Endpoint | What it does |
|---|---|
| `POST /v1/messages` | Anthropic Messages, JSON or SSE |
| `POST /v1/messages/count_tokens` | fixed answer, does not use a turn |
| `POST /v1/responses` | OpenAI Responses, JSON or SSE |
| `POST /v1/chat/completions` | OpenAI Chat Completions, JSON or SSE |
| `POST /v1beta/models/{model}:generateContent` | Gemini API, JSON |
| `POST /v1beta/models/{model}:streamGenerateContent?alt=sse` | Gemini API, SSE |
| `POST /v1beta/models/{model}:countTokens` | fixed answer, does not use a turn (`/v1/models/...` works too) |
| `GET /v1/models` | fixed model list |
| `GET /__mockdog/verify` | `200` if all turns were used, no extra request came and every check passed, otherwise `422` with `problems` |
| `GET /__mockdog/transcript` | every recorded request as names, counts and lengths (no request text) |
| `GET /__mockdog/health` | `{"status":"ok"}` |

### Protocol references

mockdog speaks only the subset of each API that coding CLIs use: text, tool calls, tool results and streaming. When a CLI sends something new, check the official reference first:

| Protocol | Request and response | Streaming |
|---|---|---|
| Anthropic Messages | [Messages API](https://platform.claude.com/docs/en/api/messages) | [Streaming messages](https://platform.claude.com/docs/en/build-with-claude/streaming) |
| OpenAI Responses | [Create a response](https://developers.openai.com/api/reference/resources/responses/methods/create) | [Streaming events](https://developers.openai.com/api/reference/resources/responses/streaming-events) |
| OpenAI Chat Completions | [Create a chat completion](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) | [Streaming events](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events) |
| Gemini API | [Generating content](https://aistudio.google.com/api-reference/generate-content), [function calling](https://aistudio.google.com/docs/function-calling) | `streamGenerateContent` is described in the generating content reference |

## What the transcript keeps

The transcript (`/__mockdog/transcript`, `/__mockdog/verify` and failure messages) never contains text from a request. For each request it keeps only these fields (in `records[].request`):

| Field | Example |
|---|---|
| `model`, `stream` | `"claude-sonnet-4-6"`, `true` |
| `tool_names` | `["Bash", "Edit"]` |
| `header_names` (no values) | `["anthropic-version", "x-api-key"]` |
| `new_input`: kind and length of each part the CLI added after the model's last output | `[{"kind": "tool_result", "chars": 120}, {"kind": "system", "chars": 85}]` |
| `last_tool_result`: id, error flag and length | `{"tool_use_id": "toolu_1", "is_error": true, "chars": 42}` |

A CLI can put its own prompt anywhere: in the system field, in extra user messages, inside tool results. So mockdog does not copy the request and cut out the parts it knows about. It lists what it keeps instead. Anything new in a request stays out. A failure message names the text you expected and says what arrived in its place, for example `expected new input ... to contain 'CTX-1', got tool_result 3 chars, system 40 chars`.

Expectations still run on the full request in memory. It is never written anywhere.

## Hook conformance across CLIs

The same hook, described once, runs in every CLI that supports it (`crates/cli/tests/conformance_e2e.rs`). Each adapter turns it into that CLI's own config. The model is the same scripted scenario everywhere, so a different result comes from the CLI. Every "yes" and "differs" cell is a test that runs the real CLI.

<!-- conformance-matrix:start -->
| Case | Claude Code | Codex | Gemini CLI | Antigravity CLI | OpenCode plugin | OpenCode + Claude hooks bridge |
|---|---|---|---|---|---|---|
| Shell tool call and its result (`shell_round_trip`) | yes | yes | yes | yes | yes | yes |
| Block a shell command before it runs (each harness's own way) (`block_shell_native`) | yes | yes | yes | yes | yes | yes |
| `exit 2` from a pre-tool hook blocks (`block_shell_exit_2`) | yes | yes | yes | differs (1) | no (2) | yes |
| JSON `deny` decision blocks (`block_shell_json`) | yes | yes | yes | yes | no (3) | yes |
| Rewrite a tool call before it runs (`rewrite_shell_input`) | yes | yes | yes | yes | yes | yes |
| A hook that exits 1 neither blocks nor reaches the model (`exit_1_is_silent`) | yes | yes | yes | yes | no (4) | yes |
| Add context for the model after a tool (`context_after_shell`) | yes | yes | yes | no (5) | yes | yes |
| Replace the tool output the model sees (`replace_shell_output`) | no (6) | not tested (7) | not tested (8) | yes | yes | no (9) |
| Add context when the prompt is submitted (`context_on_prompt`) | yes | yes | yes | differs (10) | differs (11) | no (12) |
| Add context when the session starts (`context_on_session_start`) | yes | yes | yes | yes | no (13) | no (14) |
| A stop hook that blocks once adds exactly one turn (`stop_blocks_once`) | yes | yes | yes | yes | yes | yes |
| A stop hook that passes adds no turn (`stop_pass_adds_no_turn`) | yes | yes | yes | yes | yes | yes |
| Guard on the path of a written file (`guard_write_path`) | yes | no (15) | yes | yes | yes | yes |
| Guard on the new text of a file edit (`guard_edit_content`) | yes | no (16) | yes | not tested (17) | yes | yes |
| Read, then edit a file. The post-tool hook gets the edit (`edit_applies_and_post_hook_sees_it`) | yes | no (18) | yes | not tested (19) | yes | yes |
| Add context for a subagent when it starts (`subagent_start_context`) | yes | not tested (20) | not tested (21) | not tested (22) | not tested (23) | no (24) |
| Subagent stop hook runs and names the agent type (`subagent_stop_payload`) | yes | not tested (25) | not tested (26) | not tested (27) | not tested (28) | no (29) |
| Pre-tool hook input names the tool and its input (`pre_tool_payload_fields`) | yes | yes | yes | differs (30) | differs (31) | yes |
| Hook input names the session and the working directory (`session_payload_fields`) | yes | yes | yes | differs (32) | differs (33) | yes |
| A stop hook can tell that it already blocked this turn (`stop_loop_flag`) | yes | yes | yes | differs (34) | not tested (35) | yes |
| Session end hook runs (`session_end_runs`) | yes | yes | yes | no (36) | no (37) | no (38) |

1. `exit 2` counts as a hook failure. The command runs and the stderr does not reach the model.
2. plugins have no exit codes. They throw instead (see `block_shell_native`).
3. plugins have no JSON output. They throw instead (see `block_shell_native`).
4. plugins have no exit codes.
5. no `additionalContext` after a tool. `overwriteResult` replaces the output instead (see `replace_shell_output`).
6. the Claude Code contract replaces only MCP tool output (`updatedMCPToolOutput`).
7. no documented way to replace built-in tool output.
8. no documented way to replace built-in tool output.
9. the Claude Code contract replaces only MCP tool output (`updatedMCPToolOutput`).
10. no prompt event. `PreInvocation` adds the text before each model call.
11. no prompt hook that adds context. `experimental.step` adds a message on the first step.
12. the bridge does not map `UserPromptSubmit` yet.
13. no session start hook.
14. OpenCode has no session start hook.
15. files change through `apply_patch` or the shell.
16. files change through `apply_patch` or the shell.
17. `edit_file` takes a list of edits.
18. files change through `apply_patch` or the shell.
19. `edit_file` takes a list of edits.
20. subagent delegation is not covered here yet.
21. subagent delegation is not covered here yet.
22. subagent delegation is not covered here yet.
23. subagent delegation is not covered here yet.
24. the bridge maps no subagent events.
25. subagent delegation is not covered here yet.
26. subagent delegation is not covered here yet.
27. subagent delegation is not covered here yet.
28. subagent delegation is not covered here yet.
29. the bridge maps no subagent events.
30. camelCase fields: `hookEventName`, `toolCall.name`, `toolCall.args`.
31. plugins get a JS event (`event.tool`, `event.input`), not JSON on stdin.
32. `conversationId`, and `workspacePaths` (a list) instead of `cwd`.
33. plugins get `event.sessionID` in JS and no working directory.
34. the flag is `continuationActive`.
35. the plugin keeps its own state (see `stop_blocks_once`).
36. no session end hook.
37. OpenCode has no session end hook.
38. OpenCode has no session end hook.
<!-- conformance-matrix:end -->

## Running the end-to-end tests

`cargo test --workspace` runs offline and needs no external tools. The tests that drive a real Claude Code, Codex, Gemini CLI, Antigravity CLI or OpenCode run in Docker. You only need Docker, not the CLIs:

```bash
scripts/e2e-docker.sh                  # all E2E tests
scripts/e2e-docker.sh stop_hook        # only tests with "stop_hook" in the name
CODEX_VERSION=0.177.0 scripts/e2e-docker.sh   # another pinned CLI version
```

The script builds an image from `e2e/Dockerfile` with pinned CLI versions, builds the tests with network access, then runs them with `--network none`. The container gets the repo (read-only) and two volumes for the cargo cache and build output. It gets no host home, no host `/etc` and no host processes, so a CLI cannot pick up your settings, managed policies or credentials. The CLI can reach mockdog on `127.0.0.1` and nothing else, so a wrong base URL setting fails the test instead of calling a real API.

The tests check this themselves. They stop before the CLI starts if they do not run in the E2E image or if any network interface besides `lo` is visible. `sandbox_e2e` fails on any mount from the host besides the repo and the two volumes. The same script runs in GitHub Actions (`.github/workflows/e2e.yml`). The image is never pushed to a registry, because it contains vendor CLIs.

| Test file | Checks |
|---|---|
| `conformance_e2e.rs` | one test per row of the [hook conformance matrix](#hook-conformance-across-clis), each run in every CLI the row marks "yes" or "differs" |
| `sandbox_e2e.rs`: `container_mounts_nothing_from_the_host_but_the_repo` | only Docker's own mounts, the read-only repo and the two volumes are visible |
| `sandbox_e2e.rs`: `cli_runs_as_a_normal_user_with_an_empty_sandbox_home` | the CLI is not root, `HOME` is the empty sandbox home, the repo is read-only |

The test hooks run as `sh <path>`, not as executable files. `/dev/shm` and many temp directories are mounted `noexec`. A hook that cannot start fails silently in the CLI.

## Using mockdog with vendor CLIs

I wrote these rules after reading the license and terms of each CLI. They keep `mockdog` on the safe side. Please follow them in issues and pull requests too.

1. Point the CLI at `mockdog` only through its documented base URL setting (`ANTHROPIC_BASE_URL`, a Codex `model_providers` entry, a provider `baseURL`). Do not emulate a vendor's private backend.
2. Run the CLI binary as installed. Do not patch it or bundle it into your own package.
3. Use a dummy API key. `mockdog` never needs an OAuth or subscription token, so do not run it with one.
4. Do not commit or publish the system prompt or built-in tool descriptions of a closed-source CLI. Keep test scenarios synthetic.
5. Turn off telemetry in tests (`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` for Claude Code).

`mockdog` is an independent project. It is not affiliated with or endorsed by Anthropic, OpenAI, Google or GitHub. Product names appear here only to describe compatibility.

## Workspace layout

```text
crates/
├── core/     # mockdog-core: scenario engine, protocol codecs (no I/O, builds for wasm32)
└── cli/      # mockdog: CLI and HTTP/SSE server (hyper + tokio)
npm/mockdog/  # npx launcher that runs the binary from the @mockdog/* platform package
```

## Roadmap (`0.1.0`)

- `--record` / `--replay` proxy that saves only the model's replies (text and tool calls) as tapes (`.tape.jsonl`), never the CLI's request text. It will accept API keys only and refuse OAuth or subscription tokens.
- Browser timeline viewer built from `mockdog-core` compiled to WebAssembly

## License

MIT
