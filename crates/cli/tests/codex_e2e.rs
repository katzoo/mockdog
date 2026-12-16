//! Real end-to-end tests against an installed `codex` CLI binary (OpenAI Responses API).
//!
//! Kept `#[ignore]` so default `cargo test` works in CI without external CLIs.
//! Run locally with:
//! `cargo test -p mockdog --test codex_e2e -- --ignored --nocapture`

mod common;

use common::{Run, Sandbox, run_against_mockdog, stop_once_hook_body, write_hook_script};
use std::fs;

/// One `[[hooks.<Event>]]` group with a single command handler and no matcher (all tools).
fn hook_group(event: &str, command: &str) -> String {
    format!(
        "\n[[hooks.{event}]]\n[[hooks.{event}.hooks]]\ntype = \"command\"\ncommand = {}\n",
        toml_string(command)
    )
}

/// TOML basic string; Rust's `{:?}` escaping of `"` and `\\` matches TOML for ASCII paths.
fn toml_string(value: &str) -> String {
    format!("{value:?}")
}

/// Writes `config.toml` into an isolated `CODEX_HOME`: a custom Responses provider pointing
/// at mockdog, no retries, no approvals, hooks enabled.
fn write_codex_config(sandbox: &Sandbox, base_url: &str, hooks: &str) -> std::path::PathBuf {
    let codex_home = sandbox.root().join("codex-home");
    fs::create_dir_all(&codex_home).expect("create CODEX_HOME");
    let config = format!(
        r#"model = "mockdog-model"
model_provider = "mockdog"
approval_policy = "never"
sandbox_mode = "danger-full-access"

[model_providers.mockdog]
name = "mockdog"
base_url = "{base_url}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0

[features]
hooks = true
{hooks}"#
    );
    fs::write(codex_home.join("config.toml"), config).expect("write config.toml");
    codex_home
}

async fn run_codex(sandbox: &Sandbox, scenario_toml: &str, hooks: &str, prompt: &str) -> Run {
    let prompt = prompt.to_string();
    let hooks = hooks.to_string();
    run_against_mockdog(scenario_toml, |base_url| {
        let codex_home = write_codex_config(sandbox, base_url, &hooks);
        let mut cmd = sandbox.command("codex");
        cmd.args([
            "exec",
            "--skip-git-repo-check",
            // Hooks from config.toml need persisted trust; the sandbox is throwaway.
            "--dangerously-bypass-hook-trust",
            prompt.as_str(),
        ])
        .env("CODEX_HOME", codex_home)
        .stdin(std::process::Stdio::null());
        cmd
    })
    .await
}

/// Codex runs a scripted `exec_command`, sends its output back as `function_call_output`,
/// and delivers PostToolUse `additionalContext` (as a `developer` message). Stderr of a hook
/// that exits 1 does not reach the model.
#[tokio::test]
#[ignore = "requires local `codex` CLI; run with -- --ignored --nocapture"]
async fn codex_delivers_additional_context_and_drops_exit_1_output() {
    let sandbox = Sandbox::new("mockdog-codex-channels-");
    sandbox.write_repo_file("notes.txt", "x = 1\n");
    let advise = write_hook_script(
        &sandbox,
        "hooks/advise.sh",
        r#"cat > /dev/null
printf '%s' '{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"ADVISE-MARKER: check exports"}}'"#,
    );
    let broken = write_hook_script(
        &sandbox,
        "hooks/broken.sh",
        "cat > /dev/null\necho 'EXIT1-MARKER: this warning never reaches the model' >&2\nexit 1",
    );
    let hooks = hook_group("PostToolUse", &advise) + &hook_group("PostToolUse", &broken);

    let scenario = r#"
spec_version = 1
name = "real-codex-hook-channels"

[[turns]]
id = "run-cat"
[[turns.reply.tool_calls]]
id = "call_cat_1"
name = "exec_command"
[turns.reply.tool_calls.input]
cmd = "cat notes.txt"

[[turns]]
id = "after-cat"
[turns.expect]
last_tool_use_id = "call_cat_1"
last_tool_result_contains = "x = 1"
new_input_contains = "ADVISE-MARKER"
new_input_not_contains = "EXIT1-MARKER"
[turns.reply]
text = "Read notes.txt."
"#;

    let run = run_codex(&sandbox, scenario, &hooks, "show notes.txt").await;
    run.assert_scenario_passed();
}

/// A PreToolUse hook that exits 2 stops `exec_command`; its stderr comes back to the model
/// in the tool output and the command never runs.
#[tokio::test]
#[ignore = "requires local `codex` CLI; run with -- --ignored --nocapture"]
async fn codex_pre_tool_use_hook_blocks_command() {
    let sandbox = Sandbox::new("mockdog-codex-pre-");
    let victim = sandbox.write_repo_file("build/keep.txt", "keep\n");
    let guard = write_hook_script(
        &sandbox,
        "hooks/guard.sh",
        "input=$(cat)\n\
         case \"$input\" in *'rm -rf'*) echo 'BLOCKED-MARKER: rm -rf is not allowed' >&2; exit 2;; esac\n\
         exit 0",
    );
    let hooks = hook_group("PreToolUse", &guard);

    let scenario = r#"
spec_version = 1
name = "real-codex-pre-tool-use-block"

[[turns]]
id = "dangerous"
[[turns.reply.tool_calls]]
id = "call_rm_1"
name = "exec_command"
[turns.reply.tool_calls.input]
cmd = "rm -rf build"

[[turns]]
id = "after-block"
[turns.expect]
last_tool_use_id = "call_rm_1"
last_tool_result_contains = "BLOCKED-MARKER"
[turns.reply]
text = "The hook blocked rm -rf."
"#;

    let run = run_codex(&sandbox, scenario, &hooks, "clean the build dir").await;
    run.assert_scenario_passed();
    assert!(
        std::path::Path::new(&victim).exists(),
        "PreToolUse hook should have stopped rm -rf"
    );
    run.assert_transcript_omits(&["clean the build dir", "BLOCKED-MARKER"]);
}

/// A Stop hook that exits 2 makes Codex send one more request carrying the feedback (as a
/// `<hook_prompt>` user message); `stop_hook_active` then lets the second stop through.
#[tokio::test]
#[ignore = "requires local `codex` CLI; run with -- --ignored --nocapture"]
async fn codex_stop_hook_block_adds_one_turn_with_feedback() {
    let sandbox = Sandbox::new("mockdog-codex-stop-");
    let stop = write_hook_script(
        &sandbox,
        "hooks/stop.sh",
        &stop_once_hook_body("STOP-GATE: run the formatter before finishing"),
    );
    let hooks = hook_group("Stop", &stop);

    let scenario = r#"
spec_version = 1
name = "real-codex-stop-block"

[[turns]]
id = "first-stop"
[turns.reply]
text = "All done."

[[turns]]
id = "after-stop-feedback"
[turns.expect]
new_input_contains = "STOP-GATE: run the formatter"
[turns.reply]
text = "Ran the formatter."
"#;

    let run = run_codex(&sandbox, scenario, &hooks, "finish the task").await;
    run.assert_scenario_passed();
}
