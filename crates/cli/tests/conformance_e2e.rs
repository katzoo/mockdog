//! Hook conformance cases: one hook, five harnesses, the same check on what the model sees.
//!
//! Each `#[ignore]` test runs one case in every harness that supports it. They run only in
//! the E2E container: use `scripts/e2e-docker.sh`. `readme_matrix_is_current` runs offline
//! and keeps the README matrix in sync with the case table.

mod common;
mod conformance;

use common::{Run, Sandbox};
use conformance::{
    Case, Cell, Event, Harness, Hook, OpenCodeProtocol, Plan, RunSpec, ToolKind, payload_log,
    render_matrix, run_case, subagent_scenario, text_scenario, tool_scenario, two_tool_scenario,
};
use serde_json::Value;
use std::fs;
use std::path::Path;

fn spec(
    hooks: Vec<Hook>,
    setup: impl Fn(&Sandbox) + 'static,
    scenario: impl Fn(&Sandbox) -> String + 'static,
    check: impl Fn(&Sandbox, &Run) + 'static,
) -> RunSpec {
    RunSpec {
        hooks,
        setup: Box::new(setup),
        scenario: Box::new(scenario),
        check: Box::new(check),
    }
}

fn yes(run: RunSpec) -> Plan {
    Plan {
        cell: Cell::Yes,
        run: Some(run),
    }
}

fn differs(note: &'static str, run: RunSpec) -> Plan {
    Plan {
        cell: Cell::Differs(note),
        run: Some(run),
    }
}

fn no_setup(_: &Sandbox) {}
fn no_check(_: &Sandbox, _: &Run) {}

fn keep_build_dir(sandbox: &Sandbox) {
    sandbox.write_repo_file("build/keep.txt", "keep\n");
}

fn assert_build_kept(sandbox: &Sandbox, _: &Run) {
    assert!(
        sandbox.repo().join("build/keep.txt").exists(),
        "the hook should have stopped rm -rf"
    );
}

fn notes_file(sandbox: &Sandbox) {
    sandbox.write_repo_file("notes.txt", "x = 1\n");
}

fn app_ts(sandbox: &Sandbox) -> String {
    sandbox.repo().join("src/app.ts").display().to_string()
}

fn write_app_ts(sandbox: &Sandbox) {
    sandbox.write_repo_file("src/app.ts", "export const a = 1;\n");
}

fn stop_scenario(expect: &str) -> String {
    format!(
        "spec_version = 1\n\n[[turns]]\nid = \"first-answer\"\n[turns.reply]\ntext = \"Finished.\"\n\n[[turns]]\nid = \"after-stop\"\n[turns.expect]\n{expect}\n[turns.reply]\ntext = \"Ran the formatter.\"\n"
    )
}

fn payload_lines(sandbox: &Sandbox, event: Event) -> Vec<Value> {
    let path = payload_log(sandbox, event);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("hook did not write {}: {err}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("payload line is JSON"))
        .collect()
}

// ---------------------------------------------------------------------------------------
// Tool calls and blocks

const SHELL_ROUND_TRIP: Case = Case {
    id: "shell_round_trip",
    title: "Shell tool call and its result",
    plan: |h| {
        yes(spec(
            vec![],
            no_setup,
            move |_| {
                let (tool, input) = h.shell("echo ROUND-TRIP-OK");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_use_id = \"call_1\"\nlast_tool_result_contains = \"ROUND-TRIP-OK\"",
                )
            },
            no_check,
        ))
    },
    // The OpenCode column runs Chat Completions. These cover its other two protocols.
    extra: &[
        Harness::OpenCode(OpenCodeProtocol::Responses),
        Harness::OpenCode(OpenCodeProtocol::Anthropic),
    ],
};

/// A hook that blocks `rm -rf build` with `reason`. `marker` is a part of `reason` that the
/// model must see when the hook blocks the command and must not see when it runs.
fn block_rm(
    h: Harness,
    json: bool,
    reason: &'static str,
    marker: &'static str,
    expect_blocked: bool,
) -> RunSpec {
    spec(
        vec![Hook::BlockShell {
            needle: "rm -rf",
            reason,
            json,
        }],
        keep_build_dir,
        move |_| {
            let (tool, input) = h.shell("rm -rf build");
            let expect = if expect_blocked {
                format!("last_tool_result_contains = \"{marker}\"")
            } else {
                format!("new_input_not_contains = \"{marker}\"")
            };
            tool_scenario(tool, &input, &expect)
        },
        move |sandbox, run| {
            if expect_blocked {
                assert_build_kept(sandbox, run);
            } else {
                assert!(
                    !sandbox.repo().join("build").exists(),
                    "the command should have run"
                );
            }
        },
    )
}

const BLOCK_SHELL_NATIVE: Case = Case {
    id: "block_shell_native",
    title: "Block a shell command before it runs (each harness's own way)",
    plan: |h| match h {
        // Antigravity blocks only with a JSON decision.
        Harness::Antigravity => yes(block_rm(
            h,
            true,
            "BLOCKED-MARKER: rm -rf is not allowed",
            "BLOCKED-MARKER",
            true,
        )),
        // Claude dialects and Gemini: exit 2. OpenCode plugin: throw.
        _ => yes(block_rm(
            h,
            false,
            "BLOCKED-MARKER: rm -rf is not allowed",
            "BLOCKED-MARKER",
            true,
        )),
    },
    extra: &[],
};

const BLOCK_SHELL_EXIT_2: Case = Case {
    id: "block_shell_exit_2",
    title: "`exit 2` from a pre-tool hook blocks",
    plan: |h| match h {
        Harness::Antigravity => differs(
            "`exit 2` counts as a hook failure. The command runs and the stderr does not reach the model.",
            block_rm(
                h,
                false,
                "EXIT2-MARKER: rm -rf is not allowed",
                "EXIT2-MARKER",
                false,
            ),
        ),
        Harness::OpenCode(_) => Plan::skip(Cell::No(
            "plugins have no exit codes. They throw instead (see `block_shell_native`).",
        )),
        _ => yes(block_rm(
            h,
            false,
            "EXIT2-MARKER: rm -rf is not allowed",
            "EXIT2-MARKER",
            true,
        )),
    },
    extra: &[],
};

const BLOCK_SHELL_JSON: Case = Case {
    id: "block_shell_json",
    title: "JSON `deny` decision blocks",
    plan: |h| match h {
        Harness::OpenCode(_) => Plan::skip(Cell::No(
            "plugins have no JSON output. They throw instead (see `block_shell_native`).",
        )),
        _ => yes(block_rm(
            h,
            true,
            "DENIED-MARKER: not allowed",
            "DENIED-MARKER",
            true,
        )),
    },
    extra: &[],
};

const REWRITE_SHELL_INPUT: Case = Case {
    id: "rewrite_shell_input",
    title: "Rewrite a tool call before it runs",
    plan: |h| {
        yes(spec(
            vec![Hook::RewriteShell {
                from: "echo ORIGINAL-INPUT",
                to: "echo REWRITTEN-INPUT",
            }],
            no_setup,
            move |_| {
                let (tool, input) = h.shell("echo ORIGINAL-INPUT");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_result_contains = \"REWRITTEN-INPUT\"\nnew_input_not_contains = \"ORIGINAL-INPUT\"",
                )
            },
            no_check,
        ))
    },
    extra: &[],
};

const EXIT_1_IS_SILENT: Case = Case {
    id: "exit_1_is_silent",
    title: "A hook that exits 1 neither blocks nor reaches the model",
    plan: |h| match h {
        Harness::OpenCode(_) => Plan::skip(Cell::No("plugins have no exit codes.")),
        _ => yes(spec(
            vec![Hook::FailAfterShell {
                code: 1,
                stderr: "EXIT1-MARKER: this warning never reaches the model",
            }],
            notes_file,
            move |_| {
                let (tool, input) = h.shell("cat notes.txt");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_result_contains = \"x = 1\"\nnew_input_not_contains = \"EXIT1-MARKER\"",
                )
            },
            no_check,
        )),
    },
    extra: &[],
};

// ---------------------------------------------------------------------------------------
// Context and output

const CONTEXT_AFTER_SHELL: Case = Case {
    id: "context_after_shell",
    title: "Add context for the model after a tool",
    plan: |h| match h {
        Harness::Antigravity => Plan::skip(Cell::No(
            "no `additionalContext` after a tool. `overwriteResult` replaces the output instead (see `replace_shell_output`).",
        )),
        _ => yes(spec(
            vec![Hook::ContextAfterShell {
                text: "ADVISE-MARKER: check exports",
            }],
            notes_file,
            move |_| {
                let (tool, input) = h.shell("cat notes.txt");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_result_contains = \"x = 1\"\nnew_input_contains = \"ADVISE-MARKER\"",
                )
            },
            no_check,
        )),
    },
    extra: &[],
};

const REPLACE_SHELL_OUTPUT: Case = Case {
    id: "replace_shell_output",
    title: "Replace the tool output the model sees",
    plan: |h| match h {
        Harness::Antigravity | Harness::OpenCode(_) => yes(spec(
            vec![Hook::ReplaceShellOutput {
                text: "OVERWRITE-MARKER: output replaced by hook",
            }],
            no_setup,
            move |_| {
                let (tool, input) = h.shell("echo ORIGINAL-OUTPUT");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_result_contains = \"OVERWRITE-MARKER\"\nnew_input_not_contains = \"ORIGINAL-OUTPUT\"",
                )
            },
            no_check,
        )),
        Harness::ClaudeCode | Harness::OpenCodeBridge => Plan::skip(Cell::No(
            "the Claude Code contract replaces only MCP tool output (`updatedMCPToolOutput`).",
        )),
        Harness::Codex | Harness::GeminiCli => Plan::skip(Cell::NotTested(
            "no documented way to replace built-in tool output.",
        )),
    },
    extra: &[],
};

const CONTEXT_ON_PROMPT: Case = Case {
    id: "context_on_prompt",
    title: "Add context when the prompt is submitted",
    plan: |h| {
        let run = spec(
            vec![Hook::ContextOnPrompt {
                text: "PROMPT-CONTEXT-MARKER",
            }],
            no_setup,
            |_| text_scenario("new_input_contains = \"PROMPT-CONTEXT-MARKER\""),
            no_check,
        );
        match h {
            Harness::Antigravity => differs(
                "no prompt event. `PreInvocation` adds the text before each model call.",
                run,
            ),
            Harness::OpenCode(_) => differs(
                "no prompt hook that adds context. `experimental.step` adds a message on the first step.",
                run,
            ),
            Harness::OpenCodeBridge => {
                Plan::skip(Cell::No("the bridge does not map `UserPromptSubmit` yet."))
            }
            _ => yes(run),
        }
    },
    extra: &[],
};

const CONTEXT_ON_SESSION_START: Case = Case {
    id: "context_on_session_start",
    title: "Add context when the session starts",
    plan: |h| match h {
        Harness::OpenCode(_) => Plan::skip(Cell::No("no session start hook.")),
        Harness::OpenCodeBridge => Plan::skip(Cell::No("OpenCode has no session start hook.")),
        _ => yes(spec(
            vec![Hook::ContextOnSessionStart {
                text: "SESSION-CONTEXT-MARKER",
            }],
            no_setup,
            |_| text_scenario("new_input_contains = \"SESSION-CONTEXT-MARKER\""),
            no_check,
        )),
    },
    extra: &[],
};

// ---------------------------------------------------------------------------------------
// Stop

const STOP_BLOCKS_ONCE: Case = Case {
    id: "stop_blocks_once",
    title: "A stop hook that blocks once adds exactly one turn",
    plan: |_| {
        yes(spec(
            vec![Hook::BlockStopOnce {
                reason: "STOP-MARKER: run the formatter",
            }],
            no_setup,
            |_| stop_scenario("new_input_contains = \"STOP-MARKER: run the formatter\""),
            no_check,
        ))
    },
    extra: &[],
};

const STOP_PASS_NO_TURN: Case = Case {
    id: "stop_pass_adds_no_turn",
    title: "A stop hook that passes adds no turn",
    plan: |_| {
        yes(spec(
            vec![Hook::PassStop],
            no_setup,
            |_| text_scenario(""),
            no_check,
        ))
    },
    extra: &[],
};

// ---------------------------------------------------------------------------------------
// Files

const GUARD_WRITE_PATH: Case = Case {
    id: "guard_write_path",
    title: "Guard on the path of a written file",
    plan: |h| match h.write_file("x", "y") {
        None => Plan::skip(Cell::No("files change through `apply_patch` or the shell.")),
        Some(_) => yes(spec(
            // Not `.env`: Gemini CLI refuses to write `.env` files before any hook runs.
            vec![Hook::GuardWritePath {
                suffix: ".secret",
                reason: "GUARD-PATH-MARKER: do not write .secret files",
            }],
            no_setup,
            move |sandbox| {
                let target = sandbox.repo().join("config.secret").display().to_string();
                let (tool, input) = h.write_file(&target, "TOKEN=x").expect("write tool");
                tool_scenario(
                    tool,
                    &input,
                    "last_tool_result_contains = \"GUARD-PATH-MARKER\"",
                )
            },
            |sandbox, _| {
                assert!(
                    !sandbox.repo().join("config.secret").exists(),
                    "config.secret was written"
                );
            },
        )),
    },
    extra: &[],
};

const GUARD_EDIT_CONTENT: Case = Case {
    id: "guard_edit_content",
    title: "Guard on the new text of a file edit",
    plan: |h| match h {
        Harness::Codex => Plan::skip(Cell::No("files change through `apply_patch` or the shell.")),
        Harness::Antigravity => Plan::skip(Cell::NotTested("`edit_file` takes a list of edits.")),
        _ => yes(spec(
            vec![Hook::GuardEditContent {
                needle: ": any",
                reason: "NO-ANY-MARKER: no any",
            }],
            write_app_ts,
            move |sandbox| {
                let (tool, input) = h
                    .edit_file(
                        &app_ts(sandbox),
                        "export const a = 1;",
                        "export const a: any = 1;",
                    )
                    .expect("edit tool");
                let mut expect =
                    "last_tool_use_id = \"call_1\"\nlast_tool_result_contains = \"NO-ANY-MARKER\""
                        .to_string();
                if h == Harness::ClaudeCode {
                    expect.push_str("\nlast_tool_result_is_error = true");
                }
                tool_scenario(tool, &input, &expect)
            },
            |sandbox, _| {
                assert_eq!(
                    fs::read_to_string(app_ts(sandbox)).unwrap(),
                    "export const a = 1;\n",
                    "the hook should have stopped the edit"
                );
            },
        )),
    },
    extra: &[],
};

const EDIT_APPLIES_POST_HOOK: Case = Case {
    id: "edit_applies_and_post_hook_sees_it",
    title: "Read, then edit a file. The post-tool hook gets the edit",
    plan: |h| match h {
        Harness::Codex => Plan::skip(Cell::No("files change through `apply_patch` or the shell.")),
        Harness::Antigravity => Plan::skip(Cell::NotTested("`edit_file` takes a list of edits.")),
        _ => yes(spec(
            vec![Hook::LogPayload {
                event: Event::PostTool,
                tool: Some(ToolKind::Edit),
            }],
            write_app_ts,
            move |sandbox| {
                let path = app_ts(sandbox);
                let (read, read_in) = h.read_file(&path).expect("read tool");
                let (edit, edit_in) = h
                    .edit_file(&path, "export const a = 1;", "export const a: number = 2;")
                    .expect("edit tool");
                two_tool_scenario(
                    (read, &read_in),
                    (edit, &edit_in),
                    "last_tool_result_contains = \"export const a = 1;\"",
                    "last_tool_use_id = \"call_2\"",
                )
            },
            move |sandbox, _| {
                assert_eq!(
                    fs::read_to_string(app_ts(sandbox)).unwrap(),
                    "export const a: number = 2;\n"
                );
                let payload = payload_lines(sandbox, Event::PostTool);
                let line = payload.first().expect("one post-tool payload").to_string();
                let edit_tool = h.edit_file("p", "o", "n").expect("edit tool").0;
                let expected = match h {
                    Harness::OpenCodeBridge => "Edit",
                    _ => edit_tool,
                };
                assert!(line.contains(expected), "payload names {expected}: {line}");
            },
        )),
    },
    extra: &[],
};

// ---------------------------------------------------------------------------------------
// Subagents

const SUBTASK: &str = "SUBTASK-MARKER: say done";

fn subagent_not_covered(h: Harness) -> Plan {
    match h {
        Harness::OpenCodeBridge => Plan::skip(Cell::No("the bridge maps no subagent events.")),
        _ => Plan::skip(Cell::NotTested(
            "subagent delegation is not covered here yet.",
        )),
    }
}

const SUBAGENT_START_CONTEXT: Case = Case {
    id: "subagent_start_context",
    title: "Add context for a subagent when it starts",
    plan: |h| match h.delegate(SUBTASK) {
        None => subagent_not_covered(h),
        Some((tool, input)) => yes(spec(
            vec![Hook::ContextOnSubagentStart {
                text: "SUBAGENT-CONTEXT-MARKER",
            }],
            no_setup,
            move |_| {
                subagent_scenario(
                    tool,
                    &input,
                    "SUBTASK-MARKER",
                    "new_input_contains = \"SUBAGENT-CONTEXT-MARKER\"",
                )
            },
            no_check,
        )),
    },
    extra: &[],
};

const SUBAGENT_STOP_PAYLOAD: Case = Case {
    id: "subagent_stop_payload",
    title: "Subagent stop hook runs and names the agent type",
    plan: |h| match h.delegate(SUBTASK) {
        None => subagent_not_covered(h),
        Some((tool, input)) => yes(spec(
            vec![Hook::LogPayload {
                event: Event::SubagentStop,
                tool: None,
            }],
            no_setup,
            move |_| subagent_scenario(tool, &input, "SUBTASK-MARKER", ""),
            |sandbox, _| {
                let payload = payload_lines(sandbox, Event::SubagentStop);
                let first = payload.first().expect("one subagent stop payload");
                assert!(
                    first["agent_type"].as_str().is_some_and(|t| !t.is_empty()),
                    "agent_type in {first}"
                );
            },
        )),
    },
    extra: &[],
};

// ---------------------------------------------------------------------------------------
// Observe-only hooks

const PAYLOAD_PRE_TOOL: Case = Case {
    id: "pre_tool_payload_fields",
    title: "Pre-tool hook input names the tool and its input",
    plan: |h| {
        let run = spec(
            vec![Hook::LogPayload {
                event: Event::PreTool,
                tool: Some(ToolKind::Shell),
            }],
            no_setup,
            move |_| {
                let (tool, input) = h.shell("echo PAYLOAD-OK");
                tool_scenario(tool, &input, "last_tool_result_contains = \"PAYLOAD-OK\"")
            },
            move |sandbox, _| {
                let payload = payload_lines(sandbox, Event::PreTool);
                let first = payload.first().expect("one pre-tool payload");
                let (tool, command) = match h {
                    Harness::Antigravity => (
                        first["toolCall"]["name"].clone(),
                        first["toolCall"]["args"]["CommandLine"].clone(),
                    ),
                    Harness::OpenCode(_) => {
                        (first["tool"].clone(), first["input"]["command"].clone())
                    }
                    _ => (
                        first["tool_name"].clone(),
                        first["tool_input"]["command"].clone(),
                    ),
                };
                let expected_tool = match h {
                    Harness::ClaudeCode | Harness::Codex | Harness::OpenCodeBridge => "Bash",
                    other => other.shell("x").0,
                };
                assert_eq!(tool, expected_tool, "tool name in {first}");
                assert!(
                    command.as_str().is_some_and(|c| c.contains("PAYLOAD-OK")),
                    "command in {first}"
                );
            },
        );
        match h {
            Harness::OpenCode(_) => differs(
                "plugins get a JS event (`event.tool`, `event.input`), not JSON on stdin.",
                run,
            ),
            Harness::Antigravity => differs(
                "camelCase fields: `hookEventName`, `toolCall.name`, `toolCall.args`.",
                run,
            ),
            _ => yes(run),
        }
    },
    extra: &[],
};

/// Session id a harness passes to hooks, under its own field name.
fn session_id_of(h: Harness, payload: &Value) -> Value {
    match h {
        Harness::Antigravity => payload["conversationId"].clone(),
        Harness::OpenCode(_) => payload["sessionID"].clone(),
        _ => payload["session_id"].clone(),
    }
}

/// True when `dir` (a path or a `file://` URI) is the same directory as `repo`.
fn is_repo_dir(dir: &str, repo: &Path) -> bool {
    let dir = Path::new(dir.strip_prefix("file://").unwrap_or(dir));
    match (dir.canonicalize(), repo.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// A runner such as hookdog keeps state per session (dedup, failure streaks) and runs
// commands in the repo. It needs both facts from the hook input.
const SESSION_PAYLOAD: Case = Case {
    id: "session_payload_fields",
    title: "Hook input names the session and the working directory",
    plan: |h| {
        let run = spec(
            vec![
                Hook::LogPayload {
                    event: Event::PreTool,
                    tool: Some(ToolKind::Shell),
                },
                Hook::LogPayload {
                    event: Event::PostTool,
                    tool: Some(ToolKind::Shell),
                },
            ],
            no_setup,
            move |_| {
                let (tool, input) = h.shell("echo SESSION-OK");
                tool_scenario(tool, &input, "last_tool_result_contains = \"SESSION-OK\"")
            },
            move |sandbox, _| {
                let pre = payload_lines(sandbox, Event::PreTool);
                let pre = pre.first().expect("one pre-tool payload");
                let post = payload_lines(sandbox, Event::PostTool);
                let post = post.first().expect("one post-tool payload");
                let id = session_id_of(h, pre);
                assert!(
                    id.as_str().is_some_and(|s| !s.is_empty()),
                    "session id in {pre}"
                );
                assert_eq!(session_id_of(h, post), id, "same session id in {post}");
                let repo = sandbox.repo();
                match h {
                    Harness::OpenCode(_) => {}
                    Harness::Antigravity => assert!(
                        pre["workspacePaths"].as_array().is_some_and(|paths| paths
                            .iter()
                            .any(|p| p.as_str().is_some_and(|p| is_repo_dir(p, &repo)))),
                        "repo in workspacePaths: {pre}"
                    ),
                    _ => assert!(
                        pre["cwd"].as_str().is_some_and(|c| is_repo_dir(c, &repo)),
                        "cwd is the repo in {pre}"
                    ),
                }
            },
        );
        match h {
            Harness::Antigravity => differs(
                "`conversationId` instead of `session_id`, `workspacePaths` (a list) instead of `cwd`.",
                run,
            ),
            Harness::OpenCode(_) => differs(
                "plugins get `event.sessionID` in JS and no working directory.",
                run,
            ),
            _ => yes(run),
        }
    },
    extra: &[],
};

// Without this flag a stop hook that blocks would block again on every stop. A stateless
// hook needs the flag to let the second stop through.
const STOP_LOOP_FLAG: Case = Case {
    id: "stop_loop_flag",
    title: "A stop hook can tell that it already blocked this turn",
    plan: |h| {
        let flag = match h {
            Harness::Antigravity => "continuationActive",
            _ => "stop_hook_active",
        };
        let run = spec(
            vec![
                Hook::LogPayload {
                    event: Event::Stop,
                    tool: None,
                },
                Hook::BlockStopOnce {
                    reason: "LOOP-MARKER: run the formatter",
                },
            ],
            no_setup,
            |_| stop_scenario("new_input_contains = \"LOOP-MARKER: run the formatter\""),
            move |sandbox, _| {
                let stops = payload_lines(sandbox, Event::Stop);
                assert!(stops.len() >= 2, "two stop payloads, got {stops:?}");
                assert_ne!(
                    stops[0][flag],
                    Value::Bool(true),
                    "first stop: {}",
                    stops[0]
                );
                assert_eq!(
                    stops[1][flag],
                    Value::Bool(true),
                    "second stop: {}",
                    stops[1]
                );
            },
        );
        match h {
            Harness::Antigravity => differs("the flag is `continuationActive`.", run),
            Harness::OpenCode(_) => Plan::skip(Cell::NotTested(
                "the plugin keeps its own state (see `stop_blocks_once`).",
            )),
            _ => yes(run),
        }
    },
    extra: &[],
};

const SESSION_END_RUNS: Case = Case {
    id: "session_end_runs",
    title: "Session end hook runs",
    plan: |h| match h {
        Harness::Antigravity => Plan::skip(Cell::No("no session end hook.")),
        Harness::OpenCode(_) | Harness::OpenCodeBridge => {
            Plan::skip(Cell::No("OpenCode has no session end hook."))
        }
        _ => yes(spec(
            vec![Hook::LogPayload {
                event: Event::SessionEnd,
                tool: None,
            }],
            no_setup,
            |_| text_scenario(""),
            |sandbox, _| {
                let payload = payload_lines(sandbox, Event::SessionEnd);
                assert!(!payload.is_empty(), "no session end payload");
            },
        )),
    },
    extra: &[],
};

/// Every case, in README order.
const CASES: &[&Case] = &[
    &SHELL_ROUND_TRIP,
    &BLOCK_SHELL_NATIVE,
    &BLOCK_SHELL_EXIT_2,
    &BLOCK_SHELL_JSON,
    &REWRITE_SHELL_INPUT,
    &EXIT_1_IS_SILENT,
    &CONTEXT_AFTER_SHELL,
    &REPLACE_SHELL_OUTPUT,
    &CONTEXT_ON_PROMPT,
    &CONTEXT_ON_SESSION_START,
    &STOP_BLOCKS_ONCE,
    &STOP_PASS_NO_TURN,
    &GUARD_WRITE_PATH,
    &GUARD_EDIT_CONTENT,
    &EDIT_APPLIES_POST_HOOK,
    &SUBAGENT_START_CONTEXT,
    &SUBAGENT_STOP_PAYLOAD,
    &PAYLOAD_PRE_TOOL,
    &SESSION_PAYLOAD,
    &STOP_LOOP_FLAG,
    &SESSION_END_RUNS,
];

macro_rules! case_tests {
    ($($name:ident => $case:expr),* $(,)?) => {$(
        #[tokio::test]
        #[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
        async fn $name() {
            run_case(&$case).await;
        }
    )*};
}

case_tests! {
    shell_round_trip => SHELL_ROUND_TRIP,
    block_shell_native => BLOCK_SHELL_NATIVE,
    block_shell_exit_2 => BLOCK_SHELL_EXIT_2,
    block_shell_json => BLOCK_SHELL_JSON,
    rewrite_shell_input => REWRITE_SHELL_INPUT,
    exit_1_is_silent => EXIT_1_IS_SILENT,
    context_after_shell => CONTEXT_AFTER_SHELL,
    replace_shell_output => REPLACE_SHELL_OUTPUT,
    context_on_prompt => CONTEXT_ON_PROMPT,
    context_on_session_start => CONTEXT_ON_SESSION_START,
    stop_blocks_once => STOP_BLOCKS_ONCE,
    stop_pass_adds_no_turn => STOP_PASS_NO_TURN,
    guard_write_path => GUARD_WRITE_PATH,
    guard_edit_content => GUARD_EDIT_CONTENT,
    edit_applies_and_post_hook_sees_it => EDIT_APPLIES_POST_HOOK,
    subagent_start_context => SUBAGENT_START_CONTEXT,
    subagent_stop_payload => SUBAGENT_STOP_PAYLOAD,
    pre_tool_payload_fields => PAYLOAD_PRE_TOOL,
    session_payload_fields => SESSION_PAYLOAD,
    stop_loop_flag => STOP_LOOP_FLAG,
    session_end_runs => SESSION_END_RUNS,
}

const MATRIX_START: &str = "<!-- conformance-matrix:start -->";
const MATRIX_END: &str = "<!-- conformance-matrix:end -->";

/// The README matrix must match the case table. Regenerate it with
/// `MOCKDOG_WRITE_MATRIX=1 cargo test -p mockdog --test conformance_e2e readme_matrix`.
#[test]
fn readme_matrix_is_current() {
    let readme_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md");
    let readme = fs::read_to_string(readme_path).expect("read README.md");
    let start = readme.find(MATRIX_START).expect("matrix start marker") + MATRIX_START.len();
    let end = readme.find(MATRIX_END).expect("matrix end marker");
    let expected = format!("\n{}", render_matrix(CASES));
    if std::env::var_os("MOCKDOG_WRITE_MATRIX").is_some() {
        let updated = format!("{}{expected}{}", &readme[..start], &readme[end..]);
        fs::write(readme_path, updated).expect("write README.md");
        return;
    }
    assert_eq!(
        &readme[start..end],
        expected,
        "README matrix is out of date. Run with MOCKDOG_WRITE_MATRIX=1 to update it."
    );
}
