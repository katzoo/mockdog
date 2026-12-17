//! Real end-to-end tests against the `gemini` CLI (Gemini API `generateContent`).
//!
//! Kept `#[ignore]`: they run only in the E2E container. Use `scripts/e2e-docker.sh`.

mod common;

use common::{Run, Sandbox, run_against_mockdog, write_hook_script};
use serde_json::{Value, json};
use std::fs;

/// One hook group for `event`: a single command handler, optional tool matcher.
fn hook_group(matcher: Option<&str>, command: &str) -> Value {
    let mut group =
        json!({ "hooks": [{ "type": "command", "command": command, "timeout": 5000 }] });
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    group
}

/// Writes `~/.gemini/settings.json` in the sandbox home: API key auth, no usage statistics,
/// no auto update, and the given hooks.
fn write_settings(sandbox: &Sandbox, hooks: Value) {
    let dir = sandbox.home().join(".gemini");
    fs::create_dir_all(&dir).expect("create .gemini");
    let settings = json!({
        "security": { "auth": { "selectedType": "gemini-api-key" } },
        "privacy": { "usageStatisticsEnabled": false },
        "general": { "enableAutoUpdate": false },
        "hooks": hooks
    });
    fs::write(dir.join("settings.json"), settings.to_string()).expect("write settings.json");
}

/// Runs `gemini -p` against mockdog. `-m` names the model: with the default `auto` model,
/// Gemini CLI first sends a model classifier request that would use a scripted turn.
async fn run_gemini(sandbox: &Sandbox, scenario_toml: &str, prompt: &str) -> Run {
    let prompt = prompt.to_string();
    run_against_mockdog(scenario_toml, |base_url| {
        let mut cmd = sandbox.command("gemini");
        cmd.args([
            "-m",
            "gemini-mockdog",
            "--approval-mode",
            "yolo",
            "-p",
            prompt.as_str(),
        ])
        .env("GEMINI_API_KEY", "gemini-mockdog-key")
        .env("GOOGLE_GEMINI_BASE_URL", base_url)
        // Headless runs stop in an untrusted folder. The sandbox repo is throwaway.
        .env("GEMINI_CLI_TRUST_WORKSPACE", "true")
        .stdin(std::process::Stdio::null());
        cmd
    })
    .await
}

/// A BeforeTool hook that exits 2 stops `run_shell_command`. Its stderr comes back to the
/// model in the `functionResponse` and the command never runs.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn gemini_before_tool_hook_blocks_command() {
    let sandbox = Sandbox::new("mockdog-gemini-pre-");
    let victim = sandbox.write_repo_file("build/keep.txt", "keep\n");
    let guard = write_hook_script(
        &sandbox,
        "hooks/guard.sh",
        "input=$(cat)\n\
         case \"$input\" in *'rm -rf'*) echo 'BLOCKED-MARKER: rm -rf is not allowed' >&2; exit 2;; esac\n\
         exit 0",
    );
    write_settings(
        &sandbox,
        json!({ "BeforeTool": [hook_group(Some("run_shell_command"), &guard)] }),
    );

    let scenario = r#"
spec_version = 1
name = "real-gemini-before-tool-block"

[[turns]]
id = "run-rm"
[[turns.reply.tool_calls]]
id = "call_rm_1"
name = "run_shell_command"
[turns.reply.tool_calls.input]
command = "rm -rf build"

[[turns]]
id = "after-block"
[turns.expect]
last_tool_use_id = "call_rm_1"
last_tool_result_contains = "BLOCKED-MARKER"
[turns.reply]
text = "The hook blocked rm -rf."
"#;

    let run = run_gemini(&sandbox, scenario, "clean the build dir").await;
    run.assert_scenario_passed();
    assert!(
        std::path::Path::new(&victim).exists(),
        "BeforeTool hook should have stopped rm -rf"
    );
    run.assert_transcript_omits(&["clean the build dir", "BLOCKED-MARKER"]);
}

/// AfterTool `additionalContext` reaches the model inside the tool result itself, not as a
/// separate message. Stderr of a hook that exits 1 does not reach the model.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn gemini_after_tool_context_lands_in_tool_result_and_drops_exit_1_output() {
    let sandbox = Sandbox::new("mockdog-gemini-channels-");
    sandbox.write_repo_file("notes.txt", "x = 1\n");
    let advise = write_hook_script(
        &sandbox,
        "hooks/advise.sh",
        r#"cat > /dev/null
printf '%s' '{"hookSpecificOutput":{"hookEventName":"AfterTool","additionalContext":"ADVISE-MARKER: check exports"}}'"#,
    );
    let broken = write_hook_script(
        &sandbox,
        "hooks/broken.sh",
        "cat > /dev/null\necho 'EXIT1-MARKER: this warning never reaches the model' >&2\nexit 1",
    );
    write_settings(
        &sandbox,
        json!({ "AfterTool": [
            hook_group(Some("run_shell_command"), &advise),
            hook_group(Some("run_shell_command"), &broken)
        ]}),
    );

    let scenario = r#"
spec_version = 1
name = "real-gemini-hook-channels"

[[turns]]
id = "run-cat"
[[turns.reply.tool_calls]]
id = "call_cat_1"
name = "run_shell_command"
[turns.reply.tool_calls.input]
command = "cat notes.txt"

[[turns]]
id = "after-cat"
[turns.expect]
last_tool_use_id = "call_cat_1"
last_tool_result_contains = "ADVISE-MARKER"
new_input_contains = "x = 1"
new_input_not_contains = "EXIT1-MARKER"
[turns.reply]
text = "Read notes.txt."
"#;

    let run = run_gemini(&sandbox, scenario, "show notes.txt").await;
    run.assert_scenario_passed();
}

/// An AfterAgent hook that denies once makes Gemini CLI send one more request with the
/// reason as a user message. `stop_hook_active` then lets the second stop through.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn gemini_after_agent_deny_adds_one_turn_with_reason() {
    let sandbox = Sandbox::new("mockdog-gemini-stop-");
    let gate = write_hook_script(
        &sandbox,
        "hooks/stop.sh",
        r#"input=$(cat)
if printf '%s' "$input" | grep -Eq '"stop_hook_active" *: *true'; then exit 0; fi
printf '%s' '{"decision":"deny","reason":"STOP-GATE: run the formatter"}'"#,
    );
    write_settings(&sandbox, json!({ "AfterAgent": [hook_group(None, &gate)] }));

    let scenario = r#"
spec_version = 1
name = "real-gemini-after-agent"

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

    let run = run_gemini(&sandbox, scenario, "finish the task").await;
    run.assert_scenario_passed();
    run.assert_transcript_omits(&["STOP-GATE", "finish the task"]);
}
