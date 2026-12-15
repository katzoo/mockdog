use mockdog::server::start_server;
use mockdog_core::{
    RedactionConfig, Scenario, SideRequestPolicy, ToolCall, Turn, TurnExpect, TurnReply,
};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let base = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = base.join(format!("{prefix}{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Real end-to-end proof against an installed `claude` CLI binary.
///
/// Kept `#[ignore]` so default `cargo test` works in CI without external CLIs.
/// Run locally with:
/// `cargo test -p mockdog --test claude_code_e2e -- --ignored --nocapture`
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_runs_pre_tool_use_hook_and_blocks_edit() {
    let tmp = TempDirGuard::new("mockdog-claude-e2e-");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(home.join(".config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();

    let app_ts = repo.join("src/app.ts");
    let original_content = "export const a = 1;\n";
    fs::write(&app_ts, original_content).unwrap();

    // Real PreToolUse hook that blocks any Edit introducing `: any` (exit 2 = Claude Code block).
    let settings = json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Edit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "sh -c 'input=$(cat); case \"$input\" in *\": any\"*) echo \"Blocked by mockdog-e2e gate: no-any\" >&2; exit 2;; esac'"
                        }
                    ]
                }
            ]
        }
    });
    fs::write(
        repo.join(".claude/settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let scenario = Scenario {
        spec_version: 1,
        name: Some("real-claude-pre-tool-use-block".into()),
        side_requests: SideRequestPolicy::default(),
        turns: vec![
            Turn {
                id: "trigger-bad-edit".into(),
                expect: None,
                reply: TurnReply {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "toolu_mockdog_edit_1".into(),
                        name: "Edit".into(),
                        input: json!({
                            "file_path": app_ts.to_string_lossy(),
                            "old_string": "export const a = 1;",
                            "new_string": "export const a: any = 1;"
                        }),
                    }],
                },
                chaos: None,
            },
            Turn {
                id: "ack-block".into(),
                expect: Some(TurnExpect {
                    last_tool_result_contains: Some("no-any".into()),
                    last_tool_result_is_error: Some(true),
                    last_tool_use_id: Some("toolu_mockdog_edit_1".into()),
                    ..Default::default()
                }),
                reply: TurnReply {
                    text: "Understood, the PreToolUse hook blocked the edit.".into(),
                    tool_calls: Vec::new(),
                },
                chaos: None,
            },
        ],
    };

    let server = start_server("127.0.0.1", 0, scenario, RedactionConfig::default())
        .await
        .expect("start mockdog server");

    let mut cmd = Command::new("claude");
    cmd.args([
        "-p",
        "edit src/app.ts",
        "--output-format",
        "json",
        "--permission-mode",
        "bypassPermissions",
        "--no-session-persistence",
    ])
    .current_dir(&repo)
    .env_clear();

    for key in ["PATH", "LANG", "LC_ALL", "TERM"] {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("ANTHROPIC_BASE_URL", server.base_url())
        .env("ANTHROPIC_API_KEY", "sk-ant-mockdog")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");

    let output = tokio::task::spawn_blocking(move || cmd.output())
        .await
        .expect("join claude")
        .expect("spawn claude");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let summary = server.summary();
    server.shutdown().await;

    assert!(
        output.status.success(),
        "claude exited with {}\nstdout: {stdout}\nstderr: {stderr}\nsummary: {summary:#?}",
        output.status
    );

    // 1. Real file on disk must remain untouched because PreToolUse blocked Edit.
    let after_content = fs::read_to_string(&app_ts).unwrap();
    assert_eq!(
        after_content, original_content,
        "PreToolUse hook should have prevented Edit from modifying src/app.ts"
    );

    // 2. Real Claude Code must have consumed both scripted turns and fed hook stderr back into Turn 2.
    assert_eq!(
        summary.main_turns_consumed, 2,
        "expected 2 main turns consumed, got summary: {summary:#?}"
    );
    assert!(
        summary.all_expectations_passed,
        "turn expectations failed: {summary:#?}"
    );

    // 3. Default ToS redaction must have stripped Claude Code's system prompt from the transcript.
    let main_rec = summary
        .records
        .iter()
        .find(|r| !r.is_side_request)
        .expect("at least one main turn");
    if main_rec.redacted_body.get("system").is_some() {
        assert_eq!(main_rec.redacted_body["system"], "[REDACTED_SYSTEM_PROMPT]");
    }
}

/// Verifies the allow path: real `claude` executes `Edit`, modifies the file on disk,
/// triggers `PostToolUse`, and finishes cleanly on Turn 2.
#[tokio::test]
#[ignore = "requires local `claude` CLI; run with -- --ignored --nocapture"]
async fn claude_code_applies_edit_and_runs_post_tool_use_hook() {
    let tmp = TempDirGuard::new("mockdog-claude-e2e-post-");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(home.join(".config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();

    let app_ts = repo.join("src/app.ts");
    let marker = repo.join(".post-hook-fired");
    fs::write(&app_ts, "export const a = 1;\n").unwrap();

    let settings = json!({
        "hooks": {
            "PostToolUse": [
                {
                    "matcher": "Edit",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("sh -c 'cat > \"{}\"'", marker.to_string_lossy())
                        }
                    ]
                }
            ]
        }
    });
    fs::write(
        repo.join(".claude/settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    // Claude Code requires reading a file before editing it when enforcing read-before-edit,
    // or Edit works directly; test Read -> Edit -> end_turn to match real harness lifecycle.
    let scenario = Scenario {
        spec_version: 1,
        name: Some("real-claude-post-tool-use".into()),
        side_requests: SideRequestPolicy::default(),
        turns: vec![
            Turn {
                id: "read-first".into(),
                expect: None,
                reply: TurnReply {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "toolu_read_1".into(),
                        name: "Read".into(),
                        input: json!({ "file_path": app_ts.to_string_lossy() }),
                    }],
                },
                chaos: None,
            },
            Turn {
                id: "apply-clean-edit".into(),
                expect: Some(TurnExpect {
                    last_tool_result_contains: Some("export const a = 1;".into()),
                    last_tool_result_is_error: Some(false),
                    last_tool_use_id: Some("toolu_read_1".into()),
                    ..Default::default()
                }),
                reply: TurnReply {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "toolu_edit_2".into(),
                        name: "Edit".into(),
                        input: json!({
                            "file_path": app_ts.to_string_lossy(),
                            "old_string": "export const a = 1;",
                            "new_string": "export const a: number = 2;"
                        }),
                    }],
                },
                chaos: None,
            },
            Turn {
                id: "finish".into(),
                expect: Some(TurnExpect {
                    last_tool_result_is_error: Some(false),
                    last_tool_use_id: Some("toolu_edit_2".into()),
                    ..Default::default()
                }),
                reply: TurnReply {
                    text: "Updated src/app.ts cleanly.".into(),
                    tool_calls: Vec::new(),
                },
                chaos: None,
            },
        ],
    };

    let server = start_server("127.0.0.1", 0, scenario, RedactionConfig::default())
        .await
        .expect("start mockdog server");

    let mut cmd = Command::new("claude");
    cmd.args([
        "-p",
        "update src/app.ts",
        "--output-format",
        "json",
        "--permission-mode",
        "bypassPermissions",
        "--no-session-persistence",
    ])
    .current_dir(&repo)
    .env_clear();

    for key in ["PATH", "LANG", "LC_ALL", "TERM"] {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("ANTHROPIC_BASE_URL", server.base_url())
        .env("ANTHROPIC_API_KEY", "sk-ant-mockdog")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");

    let output = tokio::task::spawn_blocking(move || cmd.output())
        .await
        .expect("join claude")
        .expect("spawn claude");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let summary = server.summary();
    server.shutdown().await;

    assert!(
        output.status.success(),
        "claude exited with {}\nstdout: {stdout}\nstderr: {stderr}\nsummary: {summary:#?}",
        output.status
    );
    assert_eq!(
        fs::read_to_string(&app_ts).unwrap(),
        "export const a: number = 2;\n"
    );
    assert!(
        marker.exists(),
        "PostToolUse hook should have fired and written stdin payload to marker file"
    );
    let hook_payload = fs::read_to_string(&marker).unwrap();
    assert!(hook_payload.contains("PostToolUse"));
    assert!(hook_payload.contains("Edit"));
    assert_eq!(summary.main_turns_consumed, 3);
    assert!(summary.all_expectations_passed);
}
