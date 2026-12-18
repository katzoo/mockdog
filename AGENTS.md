# Working in mockdog

`mockdog` is a scripted mock LLM server (HTTP/SSE). Coding CLIs (Claude Code, Codex CLI, Gemini CLI, Antigravity CLI, OpenCode) talk to it instead of a real model, so their hooks, MCP servers and skills can be tested deterministically. User docs are in `README.md`. `CLAUDE.md` only imports this file, so edit this file.

## Layout

| Path | What |
|---|---|
| `crates/core/` | `mockdog-core`: scenario parsing and validation, engine, protocol codecs. No I/O, no tokio. It must keep building for `wasm32-unknown-unknown`. |
| `crates/cli/` | `mockdog` binary: CLI (`init`, `validate`, `serve`, `run`) behind the default `cli` feature. The hyper/tokio server is a library (`mockdog::server`) for Rust tests |
| `crates/cli/tests/` | server tests (offline), the hook conformance suite (`conformance_e2e.rs` with adapters in `conformance/mod.rs`, bridge plugin in `fixtures/`), container checks (`sandbox_e2e.rs`) and shared setup in `common/mod.rs` |
| `examples/` | sample scenarios, synthetic only |
| `npm/mockdog/` | `npx` launcher for the `@mockdog/*` platform packages. Also the TS/JS API (`startMockdog` in `lib/`, tests in `test/`). It runs the binary and keeps no engine logic of its own |

## Commands

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                                       # offline, what CI runs
scripts/e2e-docker.sh                                        # real CLI tests in Docker (pinned CLI versions)
cargo build -p mockdog-core --target wasm32-unknown-unknown  # core must stay I/O-free
scripts/check-npm-package.sh                                 # npm API: types, tests, tsc (after cargo build -p mockdog)
```

Run the real CLI tests after any change to the engine, the codecs or expectations. The tests take a few seconds once the image and the build cache exist.

Before a release tag, bump the CLI versions in `e2e/Dockerfile` to the latest ones and run `scripts/e2e-docker.sh`. Then update the versions in `README.md` (the CLI table, the hook output table and the OpenCode note) and regenerate the matrix. The release workflow runs CI and the real CLI tests on the tagged commit and stops if they fail. The tag must match the version in `Cargo.toml` (also bump the `mockdog-core` dependency in `crates/cli/Cargo.toml`). The workflow checks it before it publishes to crates.io and npm.

## Facts that are easy to get wrong

- Hook output reaches the model in a different place per CLI. Claude Code puts PostToolUse `additionalContext` in a `system` message, Codex in a `developer` message, Gemini CLI adds AfterTool `additionalContext` to the `functionResponse` itself. Stop hook feedback (Gemini: AfterAgent `deny`) is a new user message in all three. Stderr of a hook that exits 1 never reaches the model. Expectations that check hook output use `new_input_contains`, which ignores the role.
- Add a hook test as a `Case` in `conformance_e2e.rs`, not as a test for one CLI. `Case::plan` returns a cell for every harness: `Yes` and `Differs` run the real CLI, `No` and `NotTested` explain why not. After changing cases, regenerate the README matrix with `MOCKDOG_WRITE_MATRIX=1 cargo test -p mockdog --test conformance_e2e readme_matrix`.
- Real CLI tests run only in the container from `e2e/Dockerfile` (`scripts/e2e-docker.sh`), with `--network none` and no host mounts besides the read-only repo and two volumes. `Sandbox::command` panics outside the image (`/etc/mockdog-e2e-image`) or when it sees a network interface besides `lo`. The container user is not root, because Claude Code refuses `bypassPermissions` as root. Never push the image: it contains vendor CLIs.
- `/dev/shm` and many temp dirs are mounted `noexec`. Test hooks run as `sh <path>`. A hook that cannot start fails silently in the CLI.
- Gemini CLI refuses to write `.env` files before any hook runs ("Path not in workspace"). Hook tests on file paths use another name.
- Gemini puts the model and the stream flag in the URL (`/v1beta/models/{model}:streamGenerateContent`). The server copies them into the body as `model` and `stream` before the engine reads it. Gemini CLI tests pass `-m`: the default `auto` model first sends a classifier request that would use a scripted turn.
- Antigravity CLI (`agy`) sends tool results as `functionResponse` parts in a `model` content. A `functionResponse` is tool input whatever its role. Its hooks decide only through JSON with exit 0. `exit 2` does not block. It is closed source: use only its documented settings, never print its prompt or tool descriptions.
- OpenCode 2 is `@opencode/cli` (`opencode-ai` is OpenCode 1). Its hooks are JS/TS plugins, not shell commands. Tests run `opencode run --standalone --title ...`: without `--standalone` it uses a background service, without `--title` it sends a title request that eats a turn in text-only scenarios.
- Codex runs hooks from `config.toml` only after they are trusted. Tests pass `--dangerously-bypass-hook-trust` in a throwaway `CODEX_HOME`. `codex exec` reads stdin when it is not a terminal, so tests close it.
- Scenario types use `deny_unknown_fields`. A typo in a check name must fail, never switch the check off. After changing scenario or transcript fields, regenerate the JSON Schemas with `MOCKDOG_WRITE_SCHEMA=1 cargo test -p mockdog-core schema_is_current`, then the TypeScript types with `scripts/generate-npm-types.sh`.
- Turns with `[turns.when]` take the first request that matches (today: `first_user_contains`), wherever it arrives. Turns without it keep their order. This is how subagent requests get their own turns.
- `mockdog::server::start_server` runs on the caller's tokio runtime. A test that runs the CLI with a blocking call (`std::process::Command`) on that runtime's thread starves the server. The CLI then gets no answer. Use `mockdog::server::spawn` (own thread) or run the CLI with `spawn_blocking`, as `tests/common/mod.rs` does. `parse_scenario` validates. `TranscriptSummary::problems` is the one place that decides what `verify` reports.
- A server must not outlive the process that started it. The npm API starts `serve --exit-on-stdin-close` and keeps stdin open, because signals skip Node's `exit` hook. `mockdog run` kills its command on SIGTERM. The tests in `cli_smoke.rs` and `npm/mockdog/test/` kill the parent with SIGTERM and SIGKILL to check this.
- A request that no unused turn takes is recorded as unexpected and answered with a plain `end_turn` reply, never a `5xx`. A `5xx` makes the CLIs retry.
- `NormalizedRequest` holds request text. It has no `Serialize` and its `Debug` prints lengths only, both on purpose. The transcript uses `RequestFacts`, an allowlist. A new protocol field never reaches it unless someone adds it there.

## Rules

1. Point CLIs at `mockdog` only through their documented base URL settings. Never emulate a vendor's private backend.
2. Run CLI binaries as installed. Never patch them or bundle them into a package.
3. Use dummy API keys in tests and docs. Never use or store OAuth or subscription tokens. The planned `--record` proxy accepts API keys only.
4. Never commit or print the system prompt or built-in tool descriptions of a closed-source CLI: not in fixtures, snapshots, test output, docs or issues. Keep test scenarios synthetic. Transcripts and failure messages never contain request text: `RecordedTurn` keeps only `RequestFacts` (names, counts, lengths). Do not add a field that copies request text. Do not derive `Serialize` on `NormalizedRequest`. `transcript_never_contains_request_text_on_any_path` must keep passing. Expectations run on the full request in memory.
5. Run real CLIs only in the E2E container: no network besides loopback to mockdog, nothing from the host besides the repo. Also turn off CLI telemetry in tests (`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`).
6. No private project names, personal data or local paths outside the repo in code, tests, docs or commit messages.

## Style

- Conventional commits (`feat(core): ...`, `test(e2e): ...`, `docs: ...`), with the reason in the body.
- Every fix gets a test that fails without it.
- Docs and comments in plain English for readers who are not native speakers: short sentences, common words, active voice.
