# mockdog

**Deterministic, protocol-agnostic Mock LLM HTTP/SSE server for AI coding agent harnesses.**

> **Early preview (`0.0.1`):** Ships the pure, WASM-ready `mockdog-core` scenario engine, Anthropic Messages & OpenAI Responses/Chat SSE codecs, Side-Request Router, default-on ToS/PII redactor, `/__mockdog/verify` CI gate, and the `mockdog` Rust CLI (`init`, `validate`, `serve`). Gemini SSE, redacted `--record` / `--replay` tape proxy, and the browser `crates/wasm` timeline visualizer are on the `0.1.0` roadmap.

Testing hooks (`PreToolUse`, `PostToolUse`, `Stop`), MCP servers, and skills against real coding agents (`Claude Code`, `Codex CLI`, `Gemini CLI`, `OpenCode`) with live model APIs is slow, expensive, and non-deterministic. `mockdog` plays scripted `tool_use` turns over native HTTP/SSE so your real harness executes tools, triggers hooks, and sends results back in under a second at $0 cost.

## Why `mockdog`

- **Built for real coding harnesses (Side-Request Router):** coding CLIs emit background requests without tools (session title generation, classifiers, `/v1/messages/count_tokens`). `mockdog` handles them automatically without consuming scripted main-loop turns.
- **One scenario across protocols:** write a single TOML or JSON scenario and point Anthropic Messages (`/v1/messages`), OpenAI Responses (`/v1/responses`), or OpenAI Chat (`/v1/chat/completions`) clients at the same server.
- **CI-ready verification (`/__mockdog/verify`):** returns `200 OK` only if all scripted turns were consumed, no request arrived after the last turn and every `expect` assertion passed, or `422` with structured failure details — works with a plain `curl -f` in bash.
- **Default-on ToS & privacy redaction:** auth headers (`authorization`, `x-api-key`, `cookie`) and vendor `system` prompts / built-in tool descriptions are stripped from recorded transcripts by default.
- **Pure Rust core (`crates/core`, zero I/O, WASM-ready):** single `<2 MB` native binary with `<1 ms` startup (no Node/Python/JVM runtime required), ready to compile the exact same engine to `wasm32` for browser visualizations.

## Quickstart

```bash
# Run via npx (prebuilt native binary via @mockdog/* optionalDependencies)
npx mockdog init
npx mockdog validate examples/anthropic-edit-block.toml
npx mockdog serve examples/anthropic-edit-block.toml --port 0 --print-port

# Or build / install from source with Cargo
cargo build --release
cargo run -p mockdog -- serve examples/anthropic-edit-block.toml --port 0 --print-port
```

Point any CLI or SDK at the printed port using its documented base-URL environment variable and a dummy API key (always inside an isolated `HOME` and git config):

```bash
DIR=$(mktemp -d /dev/shm/mockdog-e2e.XXXXXX)
trap 'rm -rf "$DIR"' EXIT
mkdir -p "$DIR/home" "$DIR/repo"
git -C "$DIR/repo" init -q

HOME="$DIR/home" \
GIT_CONFIG_GLOBAL=/dev/null \
GIT_CONFIG_NOSYSTEM=1 \
ANTHROPIC_API_KEY="sk-ant-mock" \
ANTHROPIC_BASE_URL="http://127.0.0.1:<port>" \
CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
  claude -p "edit src/app.ts" --output-format json

# Assert all turns & expectations passed (exits non-zero on 422)
curl -sf "http://127.0.0.1:<port>/__mockdog/verify" | jq .
```

## Example scenario (`TOML`)

```toml
spec_version = 1
name = "anthropic-edit-blocked-by-hook"

[side_requests]
reply_when_no_tools = "ok"

[[turns]]
id = "trigger-bad-edit"

[[turns.reply.tool_calls]]
id = "toolu_edit_1"
name = "Edit"

[turns.reply.tool_calls.input]
file_path = "src/app.ts"
old_string = "export const a = 1;"
new_string = "export const a: any = 1;"

[[turns]]
id = "ack-hook-rejection"

[turns.expect]
last_tool_result_contains = "no-any"
last_tool_result_is_error = true

[turns.reply]
text = "Understood, the hook blocked the edit."
```

Each turn also supports optional `[turns.chaos]` modifiers: `ttft_ms`, `chunk_delay_ms`, `fail_once_status` (`429`/`529`), `retry_after_secs`, and `drop_after_chunks`.

## Expectations (`[turns.expect]`)

Each key is optional. A failed check is recorded on the turn and makes `/__mockdog/verify` return `422`.

| Key | Passes when |
|---|---|
| `user_prompt_contains` | the last user text contains the value |
| `last_tool_result_contains` | the last tool result contains the value |
| `last_tool_result_is_error` | the last tool result has this `is_error` flag (Anthropic only, OpenAI has no such flag) |
| `last_tool_use_id` | the last tool result answers this tool call id |
| `new_input_contains` | the input the harness added after the model's last output contains the value |
| `new_input_not_contains` | the same input does not contain the value |

"New input" is everything after the last assistant message or tool call in the request: tool results, user text and `system` / `developer` messages. Hook output reaches the model there. Each harness uses a different role for it:

| Hook output | Claude Code 2.1.348 | Codex CLI 0.166.0 |
|---|---|---|
| PostToolUse `additionalContext` | `system` message after the `tool_result` | `developer` message before the `function_call_output` |
| Stop hook, `exit 2` + stderr | new user message, `Stop hook feedback: ...` | new user message, `<hook_prompt ...>...</hook_prompt>` |
| any hook, `exit 1` + stderr | not sent to the model | not sent to the model |

`new_input_contains` checks the text, not the role, so one scenario works for both harnesses. Use `new_input_not_contains` to check that a hook stayed silent.

## Requests after the last turn

When the harness sends a main request after every scripted turn was used, `mockdog` records it as a failure (`unexpected_requests` in `/__mockdog/verify`). It answers with a plain `end_turn` text reply, so the harness stops cleanly instead of retrying a `5xx`. The scenario still fails. This is how you check that a Stop hook did *not* block: script only the turns you expect. Any extra turn shows up as a problem.

## Verifying against a real harness

Standard `cargo test --workspace` runs completely offline with zero external dependencies. If you have `claude` or `codex` installed locally, you can also run the opt-in real-harness E2E tests. Each test runs in a throwaway directory in `/dev/shm` with a dummy API key and takes well under a second:

```bash
cargo test -p mockdog --test claude_code_e2e -- --ignored --nocapture
cargo test -p mockdog --test codex_e2e -- --ignored --nocapture
```

| Test | Checks |
|---|---|
| `claude_code_runs_pre_tool_use_hook_and_blocks_edit` | PreToolUse `exit 2` blocks `Edit`, the file stays untouched, the reason comes back as an error `tool_result` |
| `claude_code_applies_edit_and_runs_post_tool_use_hook` | `Read` then `Edit` changes the file on disk and fires PostToolUse |
| `claude_code_delivers_additional_context_and_drops_exit_1_output` | `additionalContext` reaches the model, stderr of a hook that exits 1 does not |
| `claude_code_stop_hook_block_adds_one_turn_with_feedback` | Stop `exit 2` adds exactly one turn with the feedback, `stop_hook_active` ends the loop |
| `claude_code_passing_stop_hook_adds_no_turn` | a passing Stop hook adds no request |
| `codex_delivers_additional_context_and_drops_exit_1_output` | same channel check for Codex, with `exec_command` output as `function_call_output` |
| `codex_pre_tool_use_hook_blocks_command` | PreToolUse `exit 2` stops `rm -rf` and returns the reason |
| `codex_stop_hook_block_adds_one_turn_with_feedback` | Stop `exit 2` adds one turn with a `<hook_prompt>` message |

Notes:
- Hook scripts in these tests run as `sh <path>`. `/dev/shm` is often mounted `noexec`. A hook that cannot start fails silently in the harness.
- Codex reads hooks from `config.toml` only after they are trusted. The tests pass `--dangerously-bypass-hook-trust` because the sandbox is thrown away after each run.

### Pointing Codex at `mockdog`

Codex has no base-URL environment variable for this, so use a custom provider in an isolated `CODEX_HOME`:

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

`codex exec` reads extra input from stdin when it is not a terminal, so close it (`< /dev/null`) in scripts.

## Workspace layout

```text
crates/
├── core/         # mockdog-core: pure Rust (zero tokio/fs/net, WASM-ready)
└── cli/          # mockdog: hyper/tokio HTTP/SSE server and CLI
npm/mockdog/      # thin npx launcher delegating to @mockdog/* platform packages
```

## Terms of Service & compliance notes

- Use only official, documented base-URL environment variables (`ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, `GOOGLE_GEMINI_BASE_URL`) with dummy API keys and an isolated `HOME`.
- Never commit extracted vendor `system` prompts or built-in tool prompts to public repositories. `mockdog` redacts auth headers, `system` prompts, and tool descriptions from transcripts by default; keep public test scenarios synthetic.

## Roadmap (`0.1.0`)

- Gemini SSE codec (`:streamGenerateContent?alt=sse`)
- Redacted `--record` / `--replay` tape proxy (`.tape.jsonl`)
- `crates/wasm` browser timeline visualizer and scenario playground

## License

MIT
