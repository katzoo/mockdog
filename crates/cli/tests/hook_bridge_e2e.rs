//! Differential tests: the same Claude Code hooks and checks, run in Claude Code and in
//! OpenCode 2 with the reference bridge plugin (`fixtures/opencode-claude-hooks-bridge.js`).
//!
//! The model is the same scripted mockdog scenario in both runs. Any difference in the
//! result comes from how each harness (or the bridge) turns hook output into what the model
//! sees. Kept `#[ignore]`: they run only in the E2E container. Use `scripts/e2e-docker.sh`.

mod common;

use common::{Run, Sandbox, run_against_mockdog, stop_once_hook_body, write_hook_script};
use serde_json::{Value, json};
use std::fs;

const BRIDGE: &str = include_str!("fixtures/opencode-claude-hooks-bridge.js");

/// The two harnesses a case runs in, with the tool names each one uses.
#[derive(Clone, Copy, Debug)]
enum Harness {
    ClaudeCode,
    OpenCode,
}

impl Harness {
    fn shell_tool(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Bash",
            Self::OpenCode => "shell",
        }
    }

    /// Tool name and input field for writing a file.
    fn write_tool(self) -> (&'static str, &'static str) {
        match self {
            Self::ClaudeCode => ("Write", "file_path"),
            Self::OpenCode => ("write", "path"),
        }
    }
}

fn write_claude_settings(sandbox: &Sandbox, hooks: &Value) {
    sandbox.write_repo_file(
        ".claude/settings.json",
        &serde_json::to_string_pretty(&json!({ "hooks": hooks })).unwrap(),
    );
}

async fn run_in(harness: Harness, sandbox: &Sandbox, scenario: &str) -> Run {
    match harness {
        Harness::ClaudeCode => {
            run_against_mockdog(scenario, |base_url| {
                let mut cmd = sandbox.command("claude");
                cmd.args([
                    "-p",
                    "do the task",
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
        Harness::OpenCode => {
            run_against_mockdog(scenario, |base_url| {
                let dir = sandbox.home().join(".config/opencode");
                fs::create_dir_all(dir.join("plugins")).expect("create plugins dir");
                let config = json!({
                    "model": "mockdog/mock-model",
                    "providers": { "mockdog": {
                        "name": "mockdog",
                        "env": ["MOCKDOG_API_KEY"],
                        "package": "@opencode/ai/providers/anthropic-compatible",
                        "settings": { "baseURL": format!("{base_url}/v1") },
                        "models": { "mock-model": { "name": "Mock model" } }
                    }}
                });
                fs::write(dir.join("opencode.jsonc"), config.to_string()).expect("write config");
                fs::write(dir.join("plugins/claude-hooks-bridge.js"), BRIDGE)
                    .expect("write bridge plugin");
                let mut cmd = sandbox.command("opencode");
                cmd.args([
                    "run",
                    "--standalone",
                    "--auto",
                    "--title",
                    "mockdog",
                    "do the task",
                ])
                .env("MOCKDOG_API_KEY", "opencode-mockdog-key")
                .stdin(std::process::Stdio::null());
                cmd
            })
            .await
        }
    }
}

/// One tool call, then a turn with `expect` checks.
fn tool_scenario(tool: &str, input_toml: &str, expect: &str) -> String {
    format!(
        r#"
spec_version = 1

[[turns]]
id = "call-tool"
[[turns.reply.tool_calls]]
id = "call_1"
name = "{tool}"
[turns.reply.tool_calls.input]
{input_toml}

[[turns]]
id = "after-tool"
[turns.expect]
{expect}
[turns.reply]
text = "Done."
"#
    )
}

/// Runs `case` in both harnesses with fresh sandboxes. `case` sets up hooks and files and
/// returns the scenario. `check` runs after each harness on the sandbox it used.
async fn in_both(
    name: &str,
    case: impl Fn(Harness, &Sandbox) -> String,
    check: impl Fn(Harness, &Sandbox),
) {
    for harness in [Harness::ClaudeCode, Harness::OpenCode] {
        let sandbox = Sandbox::new(&format!("mockdog-bridge-{name}-"));
        let scenario = case(harness, &sandbox);
        let run = run_in(harness, &sandbox, &scenario).await;
        let context = format!("harness: {harness:?}");
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.assert_scenario_passed()
        }))
        .unwrap_or_else(|_| panic!("scenario failed in {context}"));
        check(harness, &sandbox);
    }
}

const RM_GUARD_EXIT_2: &str = "input=$(cat)\n\
     case \"$input\" in *'rm -rf'*) echo 'BLOCKED-MARKER: rm -rf is not allowed' >&2; exit 2;; esac\n\
     exit 0";

/// PreToolUse `exit 2` on `Bash` stops `rm -rf`. The stderr reaches the model.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn bridge_pre_tool_use_exit_2_blocks_in_both() {
    in_both(
        "exit2",
        |harness, sandbox| {
            sandbox.write_repo_file("build/keep.txt", "keep\n");
            let guard = write_hook_script(sandbox, "hooks/guard.sh", RM_GUARD_EXIT_2);
            write_claude_settings(
                sandbox,
                &json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": guard }] }] }),
            );
            tool_scenario(
                harness.shell_tool(),
                "command = \"rm -rf build\"",
                "last_tool_result_contains = \"BLOCKED-MARKER\"",
            )
        },
        |harness, sandbox| {
            assert!(
                sandbox.repo().join("build/keep.txt").exists(),
                "{harness:?}: rm -rf ran"
            );
        },
    )
    .await;
}

/// PreToolUse JSON `permissionDecision: deny` with exit 0 blocks too, with its reason.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn bridge_pre_tool_use_json_deny_blocks_in_both() {
    in_both(
        "deny",
        |harness, sandbox| {
            sandbox.write_repo_file("build/keep.txt", "keep\n");
            let guard = write_hook_script(
                sandbox,
                "hooks/deny.sh",
                r#"cat > /dev/null
printf '%s' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"DENIED-MARKER: not allowed"}}'"#,
            );
            write_claude_settings(
                sandbox,
                &json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": guard }] }] }),
            );
            tool_scenario(
                harness.shell_tool(),
                "command = \"rm -rf build\"",
                "last_tool_result_contains = \"DENIED-MARKER\"",
            )
        },
        |harness, sandbox| {
            assert!(
                sandbox.repo().join("build/keep.txt").exists(),
                "{harness:?}: rm -rf ran"
            );
        },
    )
    .await;
}

/// A guard that reads `tool_input.file_path` must see the path in OpenCode too, where the
/// tool field is `path`. Without the mapping the write goes through without an error.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn bridge_write_guard_sees_file_path_in_both() {
    in_both(
        "write",
        |harness, sandbox| {
            let guard = write_hook_script(
                sandbox,
                "hooks/env-guard.sh",
                "input=$(cat)\n\
                 if printf '%s' \"$input\" | grep -Eq '\"file_path\" *: *\"[^\"]*\\.env\"'; then\n\
                   echo 'ENV-MARKER: do not write .env files' >&2; exit 2\n\
                 fi\n\
                 exit 0",
            );
            write_claude_settings(
                sandbox,
                &json!({ "PreToolUse": [{ "matcher": "Write|Edit", "hooks": [{ "type": "command", "command": guard }] }] }),
            );
            let (tool, field) = harness.write_tool();
            let target = sandbox.repo().join(".env");
            tool_scenario(
                tool,
                &format!("{field} = {:?}\ncontent = \"TOKEN=x\"", target.display().to_string()),
                "last_tool_result_contains = \"ENV-MARKER\"",
            )
        },
        |harness, sandbox| {
            assert!(
                !sandbox.repo().join(".env").exists(),
                "{harness:?}: .env was written"
            );
        },
    )
    .await;
}

/// PostToolUse `additionalContext` reaches the model. Claude Code sends it as a separate
/// message, the bridge adds it to the tool output. `new_input_contains` sees both.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn bridge_post_tool_use_context_reaches_model_in_both() {
    in_both(
        "post",
        |harness, sandbox| {
            sandbox.write_repo_file("notes.txt", "x = 1\n");
            let advise = write_hook_script(
                sandbox,
                "hooks/advise.sh",
                r#"cat > /dev/null
printf '%s' '{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"ADVISE-MARKER: check exports"}}'"#,
            );
            write_claude_settings(
                sandbox,
                &json!({ "PostToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": advise }] }] }),
            );
            tool_scenario(
                harness.shell_tool(),
                "command = \"cat notes.txt\"",
                "last_tool_result_contains = \"x = 1\"\nnew_input_contains = \"ADVISE-MARKER\"",
            )
        },
        |_, _| {},
    )
    .await;
}

/// A Stop hook that blocks once with `exit 2` adds exactly one turn with its stderr.
/// `stop_hook_active` lets the second stop through in both harnesses.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn bridge_stop_hook_adds_one_turn_in_both() {
    in_both(
        "stop",
        |_, sandbox| {
            let gate = write_hook_script(
                sandbox,
                "hooks/stop.sh",
                &stop_once_hook_body("STOP-MARKER: run the formatter"),
            );
            write_claude_settings(
                sandbox,
                &json!({ "Stop": [{ "hooks": [{ "type": "command", "command": gate }] }] }),
            );
            r#"
spec_version = 1

[[turns]]
id = "first-answer"
[turns.reply]
text = "Finished."

[[turns]]
id = "after-stop"
[turns.expect]
new_input_contains = "STOP-MARKER: run the formatter"
[turns.reply]
text = "Ran the formatter."
"#
            .to_string()
        },
        |_, _| {},
    )
    .await;
}
