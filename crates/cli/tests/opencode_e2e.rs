//! Real end-to-end tests against OpenCode 2 (`@opencode/cli`).
//!
//! Kept `#[ignore]`: they run only in the E2E container. Use `scripts/e2e-docker.sh`.
//! OpenCode has no shell hooks. Its hooks are plugins (`.js` or `.ts`) with the V2 API, so
//! each test writes a small plugin into the sandbox config.

mod common;

use common::{Run, Sandbox, run_against_mockdog, write_hook_script};
use serde_json::json;
use std::fs;

/// Provider packages OpenCode 2 uses for each wire protocol.
const CHAT: &str = "@opencode/ai/providers/openai-compatible";
const RESPONSES: &str = "@opencode/ai/providers/openai-compatible/responses";
const ANTHROPIC: &str = "@opencode/ai/providers/anthropic-compatible";

/// Writes `opencode.jsonc` with one custom provider for `package` and the given plugin.
fn write_config(sandbox: &Sandbox, base_url: &str, package: &str, plugin_js: &str) {
    let dir = sandbox.home().join(".config/opencode");
    fs::create_dir_all(dir.join("plugins")).expect("create plugins dir");
    let config = json!({
        "$schema": "https://opencode.ai/config.json",
        "model": "mockdog/mock-model",
        "providers": { "mockdog": {
            "name": "mockdog",
            "env": ["MOCKDOG_API_KEY"],
            "package": package,
            // All three packages add their own path (`/chat/completions`, `/responses`,
            // `/messages`) to the base URL.
            "settings": { "baseURL": format!("{base_url}/v1") },
            "models": { "mock-model": { "name": "Mock model" } }
        }}
    });
    fs::write(dir.join("opencode.jsonc"), config.to_string()).expect("write opencode.jsonc");
    fs::write(dir.join("plugins/mockdog.js"), plugin_js).expect("write plugin");
}

/// Runs `opencode run` with a private server (`--standalone`, no background service),
/// auto-approved tools and a fixed title. Without `--title`, OpenCode first sends a title
/// request that would use a scripted turn in a text-only scenario.
async fn run_opencode(
    sandbox: &Sandbox,
    package: &str,
    plugin_js: &str,
    scenario_toml: &str,
) -> Run {
    let package = package.to_string();
    let plugin_js = plugin_js.to_string();
    run_against_mockdog(scenario_toml, |base_url| {
        write_config(sandbox, base_url, &package, &plugin_js);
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

const RM_SCENARIO: &str = r#"
spec_version = 1
name = "real-opencode-block-rm"

[[turns]]
id = "run-rm"
[[turns.reply.tool_calls]]
id = "call_rm_1"
name = "shell"
input = { command = "rm -rf build" }

[[turns]]
id = "after-block"
[turns.expect]
last_tool_use_id = "call_rm_1"
last_tool_result_contains = "BLOCKED-MARKER"
[turns.reply]
text = "The plugin blocked rm -rf."
"#;

/// An `execute.before` hook that throws stops the call. The error message comes back to the
/// model as the tool result. Runs over OpenAI Chat Completions.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn opencode_before_hook_throw_blocks_command() {
    let sandbox = Sandbox::new("mockdog-opencode-before-");
    let victim = sandbox.write_repo_file("build/keep.txt", "keep\n");
    let plugin = r#"export default { id: "mockdog-before", async setup(ctx) {
  await ctx.tool.hook("execute.before", (event) => {
    if (event.tool === "shell" && String(event.input && event.input.command).includes("rm -rf")) {
      throw new Error("BLOCKED-MARKER: rm -rf is not allowed")
    }
  })
} }"#;

    let run = run_opencode(&sandbox, CHAT, plugin, RM_SCENARIO).await;
    run.assert_scenario_passed();
    assert!(
        std::path::Path::new(&victim).exists(),
        "the plugin should have stopped rm -rf"
    );
    run.assert_transcript_omits(&["do the task", "BLOCKED-MARKER"]);
}

/// A plugin can run a Claude Code style shell hook: JSON on stdin, `exit 2` blocks with the
/// stderr. This is the shape a generated hook bridge for OpenCode takes.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn opencode_plugin_runs_a_shell_hook_and_blocks_on_exit_2() {
    let sandbox = Sandbox::new("mockdog-opencode-bridge-");
    let victim = sandbox.write_repo_file("build/keep.txt", "keep\n");
    let guard = write_hook_script(
        &sandbox,
        "hooks/guard.sh",
        "input=$(cat)\n\
         case \"$input\" in *'rm -rf'*) echo 'BLOCKED-MARKER: rm -rf is not allowed' >&2; exit 2;; esac\n\
         exit 0",
    );
    let plugin = format!(
        r#"import {{ spawnSync }} from "node:child_process"
export default {{ id: "mockdog-bridge", async setup(ctx) {{
  await ctx.tool.hook("execute.before", (event) => {{
    const payload = JSON.stringify({{ hook_event_name: "PreToolUse", tool_name: event.tool, tool_input: event.input }})
    const res = spawnSync("sh", ["-c", {guard:?}], {{ input: payload, encoding: "utf8" }})
    if (res.status === 2) throw new Error(res.stderr.trim())
  }})
}} }}"#
    );

    let run = run_opencode(&sandbox, CHAT, &plugin, RM_SCENARIO).await;
    run.assert_scenario_passed();
    assert!(
        std::path::Path::new(&victim).exists(),
        "the shell hook should have stopped rm -rf"
    );
}

/// An `execute.after` hook that replaces `result.content` changes what the model sees.
/// Runs over OpenAI Responses.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn opencode_after_hook_replaces_tool_output() {
    let sandbox = Sandbox::new("mockdog-opencode-after-");
    let plugin = r#"export default { id: "mockdog-after", async setup(ctx) {
  await ctx.tool.hook("execute.after", (event) => {
    if (event.tool === "shell" && event.status === "completed") {
      event.result = { ...event.result, content: "OVERWRITE-MARKER: output replaced by plugin" }
    }
  })
} }"#;
    let scenario = r#"
spec_version = 1
name = "real-opencode-after-hook"

[[turns]]
id = "run-echo"
[[turns.reply.tool_calls]]
id = "call_echo_1"
name = "shell"
input = { command = "echo ORIGINAL-OUTPUT" }

[[turns]]
id = "after-echo"
[turns.expect]
last_tool_use_id = "call_echo_1"
last_tool_result_contains = "OVERWRITE-MARKER"
new_input_not_contains = "ORIGINAL-OUTPUT"
[turns.reply]
text = "Done."
"#;

    let run = run_opencode(&sandbox, RESPONSES, plugin, scenario).await;
    run.assert_scenario_passed();
}

/// The `experimental.idle` hook can add one synthetic message, which makes OpenCode send
/// one more request. The plugin bounds its own loop. Runs over Anthropic Messages.
#[tokio::test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
async fn opencode_idle_hook_adds_one_turn() {
    let sandbox = Sandbox::new("mockdog-opencode-idle-");
    let plugin = r#"export default { id: "mockdog-idle", async setup(ctx) {
  let nudged = false
  await ctx.session.hook("experimental.idle", async (event) => {
    if (nudged) return
    nudged = true
    await ctx.session.synthetic({ sessionID: event.sessionID, text: "STOP-GATE: run the formatter" })
  })
} }"#;
    let scenario = r#"
spec_version = 1
name = "real-opencode-idle"

[[turns]]
id = "first-answer"
[turns.reply]
text = "Finished."

[[turns]]
id = "after-idle"
[turns.expect]
new_input_contains = "STOP-GATE: run the formatter"
[turns.reply]
text = "Ran the formatter."
"#;

    let run = run_opencode(&sandbox, ANTHROPIC, plugin, scenario).await;
    run.assert_scenario_passed();
    run.assert_transcript_omits(&["STOP-GATE"]);
}
