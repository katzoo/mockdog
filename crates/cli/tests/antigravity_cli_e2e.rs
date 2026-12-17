//! Real end-to-end tests against Antigravity CLI (`agy`, Gemini API `generateContent`).
//!
//! Kept `#[ignore]`: they run only in the E2E container. Use `scripts/e2e-docker.sh`.
//! `agy` is closed source. These tests use only its documented settings and hooks. The
//! transcript keeps none of its request text.

mod common;

use common::{Run, Sandbox, run_against_mockdog, write_hook_script};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// Writes the sandbox home config: `settings.json` for API key mode without telemetry plus
/// the global `hooks.json` with the given hook groups.
fn write_config(sandbox: &Sandbox, hooks: Value) {
    let gemini = sandbox.home().join(".gemini");
    fs::create_dir_all(gemini.join("antigravity-cli")).expect("create antigravity-cli");
    fs::create_dir_all(gemini.join("config")).expect("create config");
    let settings = json!({ "modelProvider": "gemini", "enableTelemetry": false });
    fs::write(
        gemini.join("antigravity-cli/settings.json"),
        settings.to_string(),
    )
    .expect("write settings.json");
    fs::write(gemini.join("config/hooks.json"), hooks.to_string()).expect("write hooks.json");
}

/// One named hook group with a tool event (`PreToolUse`, `PostToolUse`) for `run_command`.
fn tool_hook(event: &str, command: &str) -> Value {
    json!({ "mockdog": { event: [{
        "matcher": "run_command",
        "hooks": [{ "type": "command", "command": command, "timeout": 10 }]
    }]}})
}

async fn run_agy(sandbox: &Sandbox, scenario_toml: &str, prompt: &str) -> Run {
    let prompt = prompt.to_string();
    run_against_mockdog(scenario_toml, |base_url| {
        let mut cmd = sandbox.command("agy");
        cmd.args(["-p", prompt.as_str(), "--dangerously-skip-permissions"])
            .env("GEMINI_API_KEY", "agy-mockdog-key")
            .env("GOOGLE_GEMINI_BASE_URL", base_url)
            .stdin(std::process::Stdio::null());
        cmd
    })
    .await
}

/// Scenario with one `run_command` call, then a turn with the given checks.
fn command_scenario(name: &str, command_line: &str, expect: &str) -> String {
    format!(
        r#"
spec_version = 1
name = "{name}"

[[turns]]
id = "run"
[[turns.reply.tool_calls]]
id = "call_1"
name = "run_command"
[turns.reply.tool_calls.input]
CommandLine = "{command_line}"
toolSummary = "run a command"
WaitMsBeforeAsync = 5000

[[turns]]
id = "after-run"
[turns.expect]
last_tool_use_id = "call_1"
{expect}
[turns.reply]
text = "Done."
"#
    )
}

/// A PreToolUse hook blocks only with exit 0 and `{"decision":"deny"}`. The reason comes back
/// as an error tool result and the command never runs.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn agy_pre_tool_use_deny_blocks_command() {
    let sandbox = Sandbox::new("mockdog-agy-deny-");
    let gate = write_hook_script(
        &sandbox,
        "hooks/deny.sh",
        r#"cat > /dev/null
printf '%s' '{"decision":"deny","reason":"BLOCKED-MARKER: not allowed"}'"#,
    );
    write_config(&sandbox, tool_hook("PreToolUse", &gate));
    let scenario = command_scenario(
        "real-agy-pre-tool-use-deny",
        "echo ran > ran.txt",
        "last_tool_result_is_error = true\nlast_tool_result_contains = \"BLOCKED-MARKER\"",
    );

    let run = run_agy(&sandbox, &scenario, "write ran.txt").await;
    run.assert_scenario_passed();
    assert!(
        !sandbox.repo().join("ran.txt").exists(),
        "deny should stop the command"
    );
    run.assert_transcript_omits(&["write ran.txt", "BLOCKED-MARKER"]);
}

/// Unlike Claude Code, `exit 2` does not block: any non-zero exit is a hook failure and the
/// tool call goes ahead. A Claude Code hook copied as is would let the command through.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn agy_pre_tool_use_exit_2_does_not_block() {
    let sandbox = Sandbox::new("mockdog-agy-exit2-");
    let gate = write_hook_script(
        &sandbox,
        "hooks/exit2.sh",
        "cat > /dev/null\necho 'EXIT2-MARKER: blocked?' >&2\nexit 2",
    );
    write_config(&sandbox, tool_hook("PreToolUse", &gate));
    let scenario = command_scenario(
        "real-agy-pre-tool-use-exit-2",
        "echo ran > ran.txt",
        "last_tool_result_is_error = false\nnew_input_not_contains = \"EXIT2-MARKER\"",
    );

    let run = run_agy(&sandbox, &scenario, "write ran.txt").await;
    run.assert_scenario_passed();
    assert!(
        Path::new(&sandbox.repo().join("ran.txt")).exists(),
        "exit 2 does not block in agy, the command should have run"
    );
}

/// PostToolUse `overwriteResult` replaces the tool output the model sees.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn agy_post_tool_use_overwrite_result_replaces_output() {
    let sandbox = Sandbox::new("mockdog-agy-post-");
    sandbox.write_repo_file("notes.txt", "SECRET-IN-FILE\n");
    let redact = write_hook_script(
        &sandbox,
        "hooks/redact.sh",
        r#"cat > /dev/null
printf '%s' '{"overwriteResult":"OVERWRITE-MARKER: output replaced by hook"}'"#,
    );
    write_config(&sandbox, tool_hook("PostToolUse", &redact));
    let scenario = command_scenario(
        "real-agy-post-tool-use-overwrite",
        "cat notes.txt",
        "last_tool_result_contains = \"OVERWRITE-MARKER\"\nnew_input_not_contains = \"SECRET-IN-FILE\"",
    );

    let run = run_agy(&sandbox, &scenario, "show notes.txt").await;
    run.assert_scenario_passed();
}

/// A Stop hook that returns `{"decision":"continue"}` once makes agy send one more request
/// with the reason. `continuationActive` then lets the second stop through.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn agy_stop_continue_adds_one_turn_with_reason() {
    let sandbox = Sandbox::new("mockdog-agy-stop-");
    let gate = write_hook_script(
        &sandbox,
        "hooks/stop.sh",
        r#"input=$(cat)
if printf '%s' "$input" | grep -Eq '"continuationActive" *: *true'; then exit 0; fi
printf '%s' '{"decision":"continue","reason":"STOP-GATE: run the formatter"}'"#,
    );
    write_config(
        &sandbox,
        json!({ "mockdog": { "Stop": [{ "type": "command", "command": gate, "timeout": 10 }] } }),
    );
    let scenario = r#"
spec_version = 1
name = "real-agy-stop-continue"

[[turns]]
id = "first-answer"
[turns.reply]
text = "Finished."

[[turns]]
id = "after-stop-feedback"
[turns.expect]
new_input_contains = "STOP-GATE: run the formatter"
[turns.reply]
text = "Ran the formatter."
"#;

    let run = run_agy(&sandbox, scenario, "finish the task").await;
    run.assert_scenario_passed();
    run.assert_transcript_omits(&["STOP-GATE", "finish the task"]);
}
