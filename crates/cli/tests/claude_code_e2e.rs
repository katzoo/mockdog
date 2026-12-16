//! Real end-to-end tests against an installed `claude` CLI binary.
//!
//! Kept `#[ignore]` so default `cargo test` works in CI without external CLIs.
//! Run locally with:
//! `cargo test -p mockdog --test claude_code_e2e -- --ignored --nocapture`

mod common;

use common::{Run, Sandbox, run_against_mockdog, stop_once_hook_body, write_hook_script};
use serde_json::{Value, json};
use std::fs;

fn write_settings(sandbox: &Sandbox, hooks: Value) {
    let settings = json!({ "hooks": hooks });
    sandbox.write_repo_file(
        ".claude/settings.json",
        &serde_json::to_string_pretty(&settings).unwrap(),
    );
}

fn command_hook(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

async fn run_claude(sandbox: &Sandbox, scenario_toml: &str, prompt: &str) -> Run {
    let prompt = prompt.to_string();
    run_against_mockdog(scenario_toml, |base_url| {
        let mut cmd = sandbox.command("claude");
        cmd.args([
            "-p",
            prompt.as_str(),
            "--output-format",
            "json",
            "--permission-mode",
            "bypassPermissions",
            "--no-session-persistence",
        ])
        .env("ANTHROPIC_BASE_URL", base_url)
        .env("ANTHROPIC_API_KEY", "sk-ant-mockdog")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        cmd
    })
    .await
}

#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_runs_pre_tool_use_hook_and_blocks_edit() {
    let sandbox = Sandbox::new("mockdog-claude-pre-");
    let original = "export const a = 1;\n";
    let app_ts = sandbox.write_repo_file("src/app.ts", original);

    // Blocks any Edit that introduces `: any` (exit 2 = Claude Code block).
    write_settings(
        &sandbox,
        json!({
            "PreToolUse": [{
                "matcher": "Edit",
                "hooks": [command_hook(
                    "sh -c 'input=$(cat); case \"$input\" in *\": any\"*) echo \"Blocked by mockdog-e2e gate: no-any\" >&2; exit 2;; esac'"
                )]
            }]
        }),
    );

    let scenario = format!(
        r#"
spec_version = 1
name = "real-claude-pre-tool-use-block"

[[turns]]
id = "trigger-bad-edit"
[[turns.reply.tool_calls]]
id = "toolu_mockdog_edit_1"
name = "Edit"
[turns.reply.tool_calls.input]
file_path = "{app_ts}"
old_string = "export const a = 1;"
new_string = "export const a: any = 1;"

[[turns]]
id = "ack-block"
[turns.expect]
last_tool_result_contains = "no-any"
last_tool_result_is_error = true
last_tool_use_id = "toolu_mockdog_edit_1"
[turns.reply]
text = "Understood, the PreToolUse hook blocked the edit."
"#
    );

    let run = run_claude(&sandbox, &scenario, "edit src/app.ts").await;
    run.assert_scenario_passed();

    assert_eq!(
        fs::read_to_string(&app_ts).unwrap(),
        original,
        "PreToolUse hook should have prevented Edit from modifying src/app.ts"
    );

    // The transcript keeps no request text: not the prompt, not the hook's block reason.
    run.assert_transcript_omits(&["edit src/app.ts", "Blocked by mockdog-e2e gate"]);
}

/// Allow path: real `claude` executes `Edit`, modifies the file on disk, triggers
/// `PostToolUse`, and finishes cleanly.
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_applies_edit_and_runs_post_tool_use_hook() {
    let sandbox = Sandbox::new("mockdog-claude-post-");
    let app_ts = sandbox.write_repo_file("src/app.ts", "export const a = 1;\n");
    let marker = sandbox.root().join("post-hook-payload.json");

    write_settings(
        &sandbox,
        json!({
            "PostToolUse": [{
                "matcher": "Edit",
                "hooks": [command_hook(&format!("sh -c 'cat > \"{}\"'", marker.display()))]
            }]
        }),
    );

    // Read -> Edit -> end_turn, matching the real read-before-edit lifecycle.
    let scenario = format!(
        r#"
spec_version = 1
name = "real-claude-post-tool-use"

[[turns]]
id = "read-first"
[[turns.reply.tool_calls]]
id = "toolu_read_1"
name = "Read"
[turns.reply.tool_calls.input]
file_path = "{app_ts}"

[[turns]]
id = "apply-clean-edit"
[turns.expect]
last_tool_result_contains = "export const a = 1;"
last_tool_result_is_error = false
last_tool_use_id = "toolu_read_1"
[[turns.reply.tool_calls]]
id = "toolu_edit_2"
name = "Edit"
[turns.reply.tool_calls.input]
file_path = "{app_ts}"
old_string = "export const a = 1;"
new_string = "export const a: number = 2;"

[[turns]]
id = "finish"
[turns.expect]
last_tool_result_is_error = false
last_tool_use_id = "toolu_edit_2"
[turns.reply]
text = "Updated src/app.ts cleanly."
"#
    );

    let run = run_claude(&sandbox, &scenario, "update src/app.ts").await;
    run.assert_scenario_passed();

    assert_eq!(
        fs::read_to_string(&app_ts).unwrap(),
        "export const a: number = 2;\n"
    );
    let hook_payload = fs::read_to_string(&marker)
        .expect("PostToolUse hook should have written its stdin payload");
    assert!(hook_payload.contains("PostToolUse"));
    assert!(hook_payload.contains("Edit"));
}

/// Hook output channels: JSON `additionalContext` on exit 0 reaches the model; stderr on
/// exit 1 does not (Claude Code only shows it to the user).
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_delivers_additional_context_and_drops_exit_1_output() {
    let sandbox = Sandbox::new("mockdog-claude-channels-");
    let notes = sandbox.write_repo_file("notes.txt", "x = 1\n");
    let advise = write_hook_script(
        &sandbox,
        ".claude/hooks/advise.sh",
        r#"cat > /dev/null
printf '%s' '{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"ADVISE-MARKER: check exports"}}'"#,
    );
    let broken = write_hook_script(
        &sandbox,
        ".claude/hooks/broken.sh",
        "cat > /dev/null\necho 'EXIT1-MARKER: this warning never reaches the model' >&2\nexit 1",
    );

    write_settings(
        &sandbox,
        json!({
            "PostToolUse": [{
                "matcher": "Read",
                "hooks": [command_hook(&advise), command_hook(&broken)]
            }]
        }),
    );

    let scenario = format!(
        r#"
spec_version = 1
name = "real-claude-hook-channels"

[[turns]]
id = "read"
[[turns.reply.tool_calls]]
id = "toolu_read_1"
name = "Read"
[turns.reply.tool_calls.input]
file_path = "{notes}"

[[turns]]
id = "after-read"
[turns.expect]
last_tool_use_id = "toolu_read_1"
new_input_contains = "ADVISE-MARKER"
new_input_not_contains = "EXIT1-MARKER"
[turns.reply]
text = "Read notes.txt."
"#
    );

    let run = run_claude(&sandbox, &scenario, "read notes.txt").await;
    run.assert_scenario_passed();
}

/// A Stop hook that exits 2 makes Claude Code send one more request carrying the feedback;
/// `stop_hook_active` then lets the second stop through.
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_stop_hook_block_adds_one_turn_with_feedback() {
    let sandbox = Sandbox::new("mockdog-claude-stop-block-");
    let stop = write_hook_script(
        &sandbox,
        ".claude/hooks/stop.sh",
        &stop_once_hook_body("STOP-GATE: run the formatter before finishing"),
    );
    write_settings(
        &sandbox,
        json!({ "Stop": [{ "hooks": [command_hook(&stop)] }] }),
    );

    let scenario = r#"
spec_version = 1
name = "real-claude-stop-block"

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

    let run = run_claude(&sandbox, scenario, "finish the task").await;
    run.assert_scenario_passed();

    // Claude Code wraps the Stop feedback (and its own instructions) in <system-reminder>
    // spans. None of that text reaches the transcript.
    run.assert_transcript_omits(&["system-reminder", "STOP-GATE", "finish the task"]);
}

/// A Stop hook that passes must not add a turn: any extra request would show up as
/// `unexpected_requests` and fail the scenario.
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_passing_stop_hook_adds_no_turn() {
    let sandbox = Sandbox::new("mockdog-claude-stop-pass-");
    let marker = sandbox.root().join("stop-hook-ran");
    let stop = write_hook_script(
        &sandbox,
        ".claude/hooks/stop.sh",
        &format!("cat > '{}'\nexit 0", marker.display()),
    );
    write_settings(
        &sandbox,
        json!({ "Stop": [{ "hooks": [command_hook(&stop)] }] }),
    );

    let scenario = r#"
spec_version = 1
name = "real-claude-stop-pass"

[[turns]]
id = "only"
[turns.reply]
text = "All done."
"#;

    let run = run_claude(&sandbox, scenario, "finish the task").await;
    run.assert_scenario_passed();
    assert!(marker.exists(), "Stop hook should have run");
}
