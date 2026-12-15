# mockdog

**Deterministic, protocol-agnostic Mock LLM HTTP/SSE server for AI coding agent harnesses.**

> **Early preview (`0.0.1`):** Ships the pure, WASM-ready `mockdog-core` scenario engine, Anthropic Messages & OpenAI Responses/Chat SSE codecs, Side-Request Router, default-on ToS/PII redactor, `/__mockdog/verify` CI gate, and the `mockdog` Rust CLI (`init`, `validate`, `serve`). Gemini SSE, redacted `--record` / `--replay` tape proxy, and the browser `crates/wasm` timeline visualizer are on the `0.1.0` roadmap.

Testing hooks (`PreToolUse`, `PostToolUse`, `Stop`), MCP servers, and skills against real coding agents (`Claude Code`, `Codex CLI`, `Gemini CLI`, `OpenCode`) with live model APIs is slow, expensive, and non-deterministic. `mockdog` plays scripted `tool_use` turns over native HTTP/SSE so your real harness executes tools, triggers hooks, and sends results back in under a second at $0 cost.

## Why `mockdog`

- **Built for real coding harnesses (Side-Request Router):** coding CLIs emit background requests without tools (session title generation, classifiers, `/v1/messages/count_tokens`). `mockdog` handles them automatically without consuming scripted main-loop turns.
- **One scenario across protocols:** write a single TOML or JSON scenario and point Anthropic Messages (`/v1/messages`), OpenAI Responses (`/v1/responses`), or OpenAI Chat (`/v1/chat/completions`) clients at the same server.
- **CI-ready verification (`/__mockdog/verify`):** returns `200 OK` only if all scripted turns were consumed and every `expect` assertion passed, or `422` with structured failure details — works with a plain `curl -f` in bash.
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

## Verifying against a real harness

Standard `cargo test --workspace` runs completely offline with zero external dependencies. If you have `claude` installed locally, you can also run the opt-in real-harness E2E tests (isolated in `/dev/shm` with a dummy API key, ~0.1s total):

```bash
cargo test -p mockdog --test claude_code_e2e -- --ignored --nocapture
```

It runs two real `claude -p` sessions against `mockdog`:
1. `PreToolUse` blocks an `Edit` (`exit 2`), leaves the file untouched, and feeds the rejection back into Turn 2.
2. `Read` → `Edit` modifies the file on disk and fires a real `PostToolUse` hook.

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
