//! Hook conformance suite: a table of cases, each run in every harness.
//!
//! A case describes a hook once (`Hook`) and what the model must see. Each harness adapter
//! turns the hook into that harness's own config: Claude Code `settings.json`, Codex
//! `config.toml`, Gemini CLI `settings.json`, Antigravity CLI `hooks.json`, an OpenCode
//! plugin, or `.claude/settings.json` read by the OpenCode bridge plugin. The model is the same
//! scripted mockdog scenario everywhere, so a different result comes from the harness.
//!
//! Each cell of the README matrix comes from `Case::plan`. A cell that says the harness can
//! do something is checked by running it.

#![allow(dead_code)]

use crate::common::{Run, Sandbox, run_against_mockdog, write_hook_script};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

const BRIDGE_JS: &str = include_str!("../fixtures/opencode-claude-hooks-bridge.js");

/// The prompt every run sends. The transcript must never contain it.
pub const PROMPT: &str = "do the task";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenCodeProtocol {
    Chat,
    Responses,
    Anthropic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    ClaudeCode,
    Codex,
    GeminiCli,
    Antigravity,
    /// OpenCode 2 with hooks written as a native plugin.
    OpenCode(OpenCodeProtocol),
    /// OpenCode 2 running Claude Code hooks from `.claude/settings.json` through the bridge.
    OpenCodeBridge,
}

/// How a harness expresses hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialect {
    /// Claude Code contract: shell command, JSON on stdin, `exit 2` or JSON decisions.
    Claude,
    Codex,
    Gemini,
    Antigravity,
    OpenCodePlugin,
}

impl Harness {
    /// Matrix columns, in README order.
    pub const COLUMNS: [Harness; 6] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::GeminiCli,
        Harness::Antigravity,
        Harness::OpenCode(OpenCodeProtocol::Chat),
        Harness::OpenCodeBridge,
    ];

    pub fn column(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "Claude Code",
            Harness::Codex => "Codex",
            Harness::GeminiCli => "Gemini CLI",
            Harness::Antigravity => "Antigravity CLI",
            Harness::OpenCode(_) => "OpenCode plugin",
            Harness::OpenCodeBridge => "OpenCode + Claude hooks bridge",
        }
    }

    fn dialect(self) -> Dialect {
        match self {
            Harness::ClaudeCode | Harness::OpenCodeBridge => Dialect::Claude,
            Harness::Codex => Dialect::Codex,
            Harness::GeminiCli => Dialect::Gemini,
            Harness::Antigravity => Dialect::Antigravity,
            Harness::OpenCode(_) => Dialect::OpenCodePlugin,
        }
    }

    /// Shell tool name and its TOML input for `command`.
    pub fn shell(self, command: &str) -> (&'static str, String) {
        let cmd = format!("{command:?}");
        match self {
            Harness::ClaudeCode => ("Bash", format!("command = {cmd}")),
            Harness::Codex => ("exec_command", format!("cmd = {cmd}")),
            Harness::GeminiCli => ("run_shell_command", format!("command = {cmd}")),
            Harness::Antigravity => (
                "run_command",
                format!(
                    "CommandLine = {cmd}\ntoolSummary = \"run a command\"\nWaitMsBeforeAsync = 5000"
                ),
            ),
            Harness::OpenCode(_) | Harness::OpenCodeBridge => ("shell", format!("command = {cmd}")),
        }
    }

    /// Write tool name and its TOML input, when the harness has one.
    pub fn write_file(self, path: &str, content: &str) -> Option<(&'static str, String)> {
        let (p, c) = (format!("{path:?}"), format!("{content:?}"));
        match self {
            Harness::ClaudeCode => Some(("Write", format!("file_path = {p}\ncontent = {c}"))),
            Harness::GeminiCli => Some(("write_file", format!("file_path = {p}\ncontent = {c}"))),
            Harness::Antigravity => Some(("write_file", format!("Path = {p}\nContent = {c}"))),
            Harness::OpenCode(_) | Harness::OpenCodeBridge => {
                Some(("write", format!("path = {p}\ncontent = {c}")))
            }
            Harness::Codex => None,
        }
    }

    /// Edit tool name and its TOML input, when the harness has one.
    pub fn edit_file(self, path: &str, old: &str, new: &str) -> Option<(&'static str, String)> {
        let (p, o, n) = (format!("{path:?}"), format!("{old:?}"), format!("{new:?}"));
        match self {
            Harness::ClaudeCode => Some((
                "Edit",
                format!("file_path = {p}\nold_string = {o}\nnew_string = {n}"),
            )),
            Harness::GeminiCli => Some((
                "replace",
                format!(
                    "file_path = {p}\nold_string = {o}\nnew_string = {n}\ninstruction = \"apply the edit\""
                ),
            )),
            Harness::OpenCode(_) | Harness::OpenCodeBridge => Some((
                "edit",
                format!("path = {p}\noldString = {o}\nnewString = {n}"),
            )),
            Harness::Codex | Harness::Antigravity => None,
        }
    }

    /// Tool that hands a task to a subagent in the foreground, with its TOML input. `None`
    /// when the suite does not cover it for this harness.
    pub fn delegate(self, prompt: &str) -> Option<(&'static str, String)> {
        match self {
            // `run_in_background = false`: by default the subagent runs in the background and
            // its result comes later as a separate notification.
            Harness::ClaudeCode => Some((
                "Agent",
                format!(
                    "description = \"delegate\"\nprompt = {prompt:?}\nrun_in_background = false"
                ),
            )),
            _ => None,
        }
    }

    /// Read tool name and its TOML input, when the harness has one.
    pub fn read_file(self, path: &str) -> Option<(&'static str, String)> {
        let p = format!("{path:?}");
        match self {
            Harness::ClaudeCode => Some(("Read", format!("file_path = {p}"))),
            Harness::GeminiCli => Some(("read_file", format!("file_path = {p}"))),
            Harness::Antigravity => Some(("read_file", format!("Path = {p}"))),
            Harness::OpenCode(_) | Harness::OpenCodeBridge => Some(("read", format!("path = {p}"))),
            Harness::Codex => None,
        }
    }
}

/// Where in the session a hook runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    PreTool,
    PostTool,
    Stop,
    PromptSubmit,
    SessionStart,
    SessionEnd,
    SubagentStart,
    SubagentStop,
}

/// Which tool a tool hook watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Shell,
    Write,
    Edit,
}

/// A hook described once. Each dialect turns it into its own script or plugin code.
#[derive(Clone, Debug)]
pub enum Hook {
    /// Before the shell tool: block when the command contains `needle`. `json` picks a JSON
    /// decision with exit 0 instead of `exit 2` (Claude dialects, Gemini, Antigravity).
    BlockShell {
        needle: &'static str,
        reason: &'static str,
        json: bool,
    },
    /// After the shell tool: exit with `code` and print `stderr`, never a decision.
    FailAfterShell { code: i32, stderr: &'static str },
    /// Before the shell tool: replace a command that contains `from` with `to`.
    RewriteShell {
        from: &'static str,
        to: &'static str,
    },
    /// After the shell tool: add `text` for the model.
    ContextAfterShell { text: &'static str },
    /// After the shell tool: replace the output the model sees with `text`.
    ReplaceShellOutput { text: &'static str },
    /// At the end of the turn: block once with `reason`, then let the next stop through.
    BlockStopOnce { reason: &'static str },
    /// At the end of the turn: let it end.
    PassStop,
    /// When the prompt is submitted: add `text` for the model.
    ContextOnPrompt { text: &'static str },
    /// When the session starts: add `text` for the model.
    ContextOnSessionStart { text: &'static str },
    /// When a subagent starts: add `text` for the subagent's model.
    ContextOnSubagentStart { text: &'static str },
    /// Before a file write: block when the path ends with `suffix`.
    GuardWritePath {
        suffix: &'static str,
        reason: &'static str,
    },
    /// Before a file edit: block when the new text contains `needle`.
    GuardEditContent {
        needle: &'static str,
        reason: &'static str,
    },
    /// Append the hook input to `payload-<event>.jsonl` in the sandbox root.
    LogPayload {
        event: Event,
        tool: Option<ToolKind>,
    },
}

impl Hook {
    /// Texts this hook may send to the model. The transcript must never contain them.
    fn texts(&self) -> Vec<&'static str> {
        match self {
            Hook::BlockShell { reason, .. }
            | Hook::BlockStopOnce { reason }
            | Hook::GuardWritePath { reason, .. }
            | Hook::GuardEditContent { reason, .. } => vec![reason],
            Hook::FailAfterShell { stderr, .. } => vec![stderr],
            Hook::ContextAfterShell { text }
            | Hook::ReplaceShellOutput { text }
            | Hook::ContextOnPrompt { text }
            | Hook::ContextOnSessionStart { text }
            | Hook::ContextOnSubagentStart { text } => vec![text],
            Hook::RewriteShell { .. } | Hook::PassStop | Hook::LogPayload { .. } => vec![],
        }
    }
}

pub fn payload_log(sandbox: &Sandbox, event: Event) -> PathBuf {
    sandbox.root().join(format!("payload-{event:?}.jsonl"))
}

/// What the README matrix shows for a harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Yes,
    /// Works with a different mechanism or result. The run checks what really happens.
    Differs(&'static str),
    /// The harness cannot do it.
    No(&'static str),
    NotTested(&'static str),
}

pub type Setup = Box<dyn Fn(&Sandbox)>;
pub type ScenarioFn = Box<dyn Fn(&Sandbox) -> String>;
pub type Check = Box<dyn Fn(&Sandbox, &Run)>;

pub struct RunSpec {
    pub hooks: Vec<Hook>,
    pub setup: Setup,
    pub scenario: ScenarioFn,
    pub check: Check,
}

pub struct Plan {
    pub cell: Cell,
    pub run: Option<RunSpec>,
}

impl Plan {
    pub fn skip(cell: Cell) -> Self {
        Plan { cell, run: None }
    }
}

pub struct Case {
    pub id: &'static str,
    /// Short row title for the README matrix.
    pub title: &'static str,
    pub plan: fn(Harness) -> Plan,
    /// Extra harness variants that run this case but have no matrix column.
    pub extra: &'static [Harness],
}

// ---------------------------------------------------------------------------------------
// Scenarios

/// One tool call, then a turn with `expect` checks.
pub fn tool_scenario(tool: &str, input_toml: &str, expect: &str) -> String {
    format!(
        "spec_version = 1\n\n[[turns]]\nid = \"call-tool\"\n[[turns.reply.tool_calls]]\nid = \"call_1\"\nname = \"{tool}\"\n[turns.reply.tool_calls.input]\n{input_toml}\n\n[[turns]]\nid = \"after-tool\"\n[turns.expect]\n{expect}\n[turns.reply]\ntext = \"Done.\"\n"
    )
}

/// One text-only turn with `expect` checks on the first request.
pub fn text_scenario(expect: &str) -> String {
    format!(
        "spec_version = 1\n\n[[turns]]\nid = \"answer\"\n[turns.expect]\n{expect}\n[turns.reply]\ntext = \"Finished.\"\n"
    )
}

/// The main agent hands `prompt` to a subagent. The subagent's first request carries
/// `prompt`, so a `when` turn takes it wherever it arrives. Then the main agent finishes.
pub fn subagent_scenario(tool: &str, input_toml: &str, marker: &str, sub_expect: &str) -> String {
    format!(
        "spec_version = 1\n\n[[turns]]\nid = \"main-delegates\"\n[[turns.reply.tool_calls]]\nid = \"call_1\"\nname = \"{tool}\"\n[turns.reply.tool_calls.input]\n{input_toml}\n\n[[turns]]\nid = \"subagent-answers\"\n[turns.when]\nfirst_user_contains = {marker:?}\n[turns.expect]\n{sub_expect}\n[turns.reply]\ntext = \"SUBAGENT-RESULT\"\n\n[[turns]]\nid = \"main-finishes\"\n[turns.expect]\nlast_tool_use_id = \"call_1\"\nlast_tool_result_contains = \"SUBAGENT-RESULT\"\n[turns.reply]\ntext = \"Done.\"\n"
    )
}

/// Two tool calls in a row (`first` then `second`). `expect_mid` checks the request that
/// carries the first result, `expect_end` the one that carries the second.
pub fn two_tool_scenario(
    first: (&str, &str),
    second: (&str, &str),
    expect_mid: &str,
    expect_end: &str,
) -> String {
    format!(
        "spec_version = 1\n\n[[turns]]\nid = \"first-tool\"\n[[turns.reply.tool_calls]]\nid = \"call_1\"\nname = \"{}\"\n[turns.reply.tool_calls.input]\n{}\n\n[[turns]]\nid = \"second-tool\"\n[turns.expect]\nlast_tool_use_id = \"call_1\"\n{expect_mid}\n[[turns.reply.tool_calls]]\nid = \"call_2\"\nname = \"{}\"\n[turns.reply.tool_calls.input]\n{}\n\n[[turns]]\nid = \"after-tools\"\n[turns.expect]\n{expect_end}\n[turns.reply]\ntext = \"Done.\"\n",
        first.0, first.1, second.0, second.1
    )
}

// ---------------------------------------------------------------------------------------
// Hook scripts per dialect

fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Shell snippet: print `json` on stdout.
fn print_json(json: &Value) -> String {
    format!("printf '%s' {}", sh_quote(&json.to_string()))
}

fn stop_guard(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Antigravity => {
            "if printf '%s' \"$input\" | grep -Eq '\"continuationActive\" *: *true'; then exit 0; fi"
        }
        _ => {
            "if printf '%s' \"$input\" | grep -Eq '\"stop_hook_active\" *: *true'; then exit 0; fi"
        }
    }
}

/// Shell snippet that blocks a tool call with `reason`. Antigravity treats any non-zero exit
/// as a hook failure, so it needs a JSON decision.
fn guard_block(dialect: Dialect, reason: &str) -> String {
    match dialect {
        Dialect::Antigravity => print_json(&json!({ "decision": "deny", "reason": reason })),
        _ => format!("echo {} >&2; exit 2", sh_quote(reason)),
    }
}

/// Field that holds a file path in a write or edit tool input.
fn path_field(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Antigravity => "Path",
        _ => "file_path",
    }
}

/// Event name, tool matcher and script body for a hook in a shell-hook dialect.
fn script_hook(
    dialect: Dialect,
    hook: &Hook,
    sandbox: &Sandbox,
) -> (Event, Option<ToolKind>, String) {
    let block_json = |reason: &str| match dialect {
        Dialect::Claude | Dialect::Codex => json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason
        }}),
        Dialect::Gemini | Dialect::Antigravity => json!({ "decision": "deny", "reason": reason }),
        Dialect::OpenCodePlugin => unreachable!(),
    };
    match hook {
        Hook::BlockShell {
            needle,
            reason,
            json,
        } => {
            let decide = if *json {
                print_json(&block_json(reason))
            } else {
                format!("echo {} >&2; exit 2", sh_quote(reason))
            };
            (
                Event::PreTool,
                Some(ToolKind::Shell),
                format!(
                    "input=$(cat)\ncase \"$input\" in *{}*) {decide};; esac\nexit 0",
                    sh_quote(needle)
                ),
            )
        }
        Hook::FailAfterShell { code, stderr } => (
            Event::PostTool,
            Some(ToolKind::Shell),
            format!(
                "cat > /dev/null\necho {} >&2\nexit {code}",
                sh_quote(stderr)
            ),
        ),
        Hook::RewriteShell { from, to } => {
            let out = match dialect {
                Dialect::Claude | Dialect::Codex => json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "allow",
                    "updatedInput": { "command": to }
                }}),
                Dialect::Gemini => json!({ "hookSpecificOutput": {
                    "hookEventName": "BeforeTool",
                    "tool_input": { "command": to }
                }}),
                Dialect::Antigravity => json!({ "overwrite": { "CommandLine": to } }),
                Dialect::OpenCodePlugin => unreachable!(),
            };
            (
                Event::PreTool,
                Some(ToolKind::Shell),
                format!(
                    "input=$(cat)\ncase \"$input\" in *{}*) {};; esac\nexit 0",
                    sh_quote(from),
                    print_json(&out)
                ),
            )
        }
        Hook::ContextAfterShell { text } => {
            let event_name = if dialect == Dialect::Gemini {
                "AfterTool"
            } else {
                "PostToolUse"
            };
            (
                Event::PostTool,
                Some(ToolKind::Shell),
                format!(
                    "cat > /dev/null\n{}",
                    print_json(&json!({ "hookSpecificOutput": {
                        "hookEventName": event_name,
                        "additionalContext": text
                    }}))
                ),
            )
        }
        Hook::ReplaceShellOutput { text } => {
            assert_eq!(
                dialect,
                Dialect::Antigravity,
                "only Antigravity can replace output"
            );
            (
                Event::PostTool,
                Some(ToolKind::Shell),
                format!(
                    "cat > /dev/null\n{}",
                    print_json(&json!({ "overwriteResult": text }))
                ),
            )
        }
        Hook::BlockStopOnce { reason } => {
            let decide = match dialect {
                Dialect::Claude | Dialect::Codex => {
                    format!("echo {} >&2; exit 2", sh_quote(reason))
                }
                Dialect::Gemini => print_json(&json!({ "decision": "deny", "reason": reason })),
                Dialect::Antigravity => {
                    print_json(&json!({ "decision": "continue", "reason": reason }))
                }
                Dialect::OpenCodePlugin => unreachable!(),
            };
            (
                Event::Stop,
                None,
                format!("input=$(cat)\n{}\n{decide}", stop_guard(dialect)),
            )
        }
        Hook::PassStop => (Event::Stop, None, "cat > /dev/null\nexit 0".to_string()),
        Hook::ContextOnPrompt { text } => {
            let out = match dialect {
                Dialect::Claude | Dialect::Codex => json!({ "hookSpecificOutput": {
                    "hookEventName": "UserPromptSubmit", "additionalContext": text
                }}),
                Dialect::Gemini => json!({ "hookSpecificOutput": {
                    "hookEventName": "BeforeAgent", "additionalContext": text
                }}),
                Dialect::Antigravity => json!({ "injectSteps": [
                    { "systemMessage": { "systemMessage": text } }
                ]}),
                Dialect::OpenCodePlugin => unreachable!(),
            };
            (
                Event::PromptSubmit,
                None,
                format!("cat > /dev/null\n{}", print_json(&out)),
            )
        }
        Hook::ContextOnSessionStart { text } => {
            let out = match dialect {
                Dialect::Antigravity => json!({ "injectSteps": [
                    { "systemMessage": { "systemMessage": text } }
                ]}),
                _ => json!({ "hookSpecificOutput": {
                    "hookEventName": "SessionStart", "additionalContext": text
                }}),
            };
            (
                Event::SessionStart,
                None,
                format!("cat > /dev/null\n{}", print_json(&out)),
            )
        }
        Hook::ContextOnSubagentStart { text } => (
            Event::SubagentStart,
            None,
            format!(
                "cat > /dev/null\n{}",
                print_json(&json!({ "hookSpecificOutput": {
                    "hookEventName": "SubagentStart", "additionalContext": text
                }}))
            ),
        ),
        Hook::GuardWritePath { suffix, reason } => (
            Event::PreTool,
            Some(ToolKind::Write),
            format!(
                "input=$(cat)\nif printf '%s' \"$input\" | grep -Eq '\"{}\" *: *\"[^\"]*{}\"'; then {}; fi\nexit 0",
                path_field(dialect),
                suffix.replace('.', "\\."),
                guard_block(dialect, reason)
            ),
        ),
        Hook::GuardEditContent { needle, reason } => (
            Event::PreTool,
            Some(ToolKind::Edit),
            format!(
                "input=$(cat)\nif printf '%s' \"$input\" | grep -Eq '\"new_string\" *: *\"[^\"]*{}'; then {}; fi\nexit 0",
                needle,
                guard_block(dialect, reason)
            ),
        ),
        Hook::LogPayload { event, tool } => (
            *event,
            *tool,
            format!(
                "cat >> {}\necho >> {}",
                sh_quote(&payload_log(sandbox, *event).display().to_string()),
                sh_quote(&payload_log(sandbox, *event).display().to_string())
            ),
        ),
    }
}

fn event_name(dialect: Dialect, event: Event) -> &'static str {
    match (dialect, event) {
        (Dialect::Gemini, Event::PreTool) => "BeforeTool",
        (Dialect::Gemini, Event::PostTool) => "AfterTool",
        (Dialect::Gemini, Event::Stop) => "AfterAgent",
        (Dialect::Gemini, Event::PromptSubmit) => "BeforeAgent",
        (Dialect::Antigravity, Event::PromptSubmit) => "PreInvocation",
        (_, Event::PreTool) => "PreToolUse",
        (_, Event::PostTool) => "PostToolUse",
        (_, Event::Stop) => "Stop",
        (_, Event::PromptSubmit) => "UserPromptSubmit",
        (_, Event::SessionStart) => "SessionStart",
        (_, Event::SessionEnd) => "SessionEnd",
        (_, Event::SubagentStart) => "SubagentStart",
        (_, Event::SubagentStop) => "SubagentStop",
    }
}

fn matcher(dialect: Dialect, tool: ToolKind) -> &'static str {
    match (dialect, tool) {
        (Dialect::Claude | Dialect::Codex, ToolKind::Shell) => "Bash",
        (Dialect::Claude | Dialect::Codex, ToolKind::Write) => "Write|Edit",
        (Dialect::Claude | Dialect::Codex, ToolKind::Edit) => "Edit",
        (Dialect::Gemini, ToolKind::Shell) => "run_shell_command",
        (Dialect::Gemini, ToolKind::Write) => "write_file|replace",
        (Dialect::Gemini, ToolKind::Edit) => "replace",
        (Dialect::Antigravity, ToolKind::Shell) => "run_command",
        (Dialect::Antigravity, ToolKind::Write) => "write_file",
        (Dialect::Antigravity, ToolKind::Edit) => "edit_file",
        (Dialect::OpenCodePlugin, _) => unreachable!(),
    }
}

/// `(event name, matcher, command)` for each hook of a shell-hook dialect.
fn shell_hooks(
    dialect: Dialect,
    hooks: &[Hook],
    sandbox: &Sandbox,
) -> Vec<(&'static str, Option<&'static str>, String)> {
    hooks
        .iter()
        .enumerate()
        .map(|(idx, hook)| {
            let (event, tool, body) = script_hook(dialect, hook, sandbox);
            let command = write_hook_script(sandbox, &format!("hooks/hook-{idx}.sh"), &body);
            (
                event_name(dialect, event),
                tool.map(|t| matcher(dialect, t)),
                command,
            )
        })
        .collect()
}

/// Claude Code and Gemini CLI `hooks` object: event -> list of groups.
fn hooks_json(
    entries: &[(&'static str, Option<&'static str>, String)],
    timeout: Option<u64>,
) -> Value {
    let mut out = serde_json::Map::new();
    for (event, matcher, command) in entries {
        let mut handler = json!({ "type": "command", "command": command });
        if let Some(t) = timeout {
            handler["timeout"] = json!(t);
        }
        let mut group = json!({ "hooks": [handler] });
        if let Some(m) = matcher {
            group["matcher"] = json!(m);
        }
        out.entry(event.to_string())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("array")
            .push(group);
    }
    Value::Object(out)
}

/// Antigravity CLI `hooks.json`: one named group. Tool events take matcher groups, the
/// other events take handlers directly.
fn antigravity_hooks_json(entries: &[(&'static str, Option<&'static str>, String)]) -> Value {
    let mut events = serde_json::Map::new();
    for (event, matcher, command) in entries {
        let handler = json!({ "type": "command", "command": command, "timeout": 10 });
        let item = match matcher {
            Some(m) => json!({ "matcher": m, "hooks": [handler] }),
            None => handler,
        };
        events
            .entry(event.to_string())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("array")
            .push(item);
    }
    json!({ "mockdog": events })
}

fn codex_hooks_toml(entries: &[(&'static str, Option<&'static str>, String)]) -> String {
    let mut out = String::new();
    for (event, matcher, command) in entries {
        out.push_str(&format!("\n[[hooks.{event}]]\n"));
        if let Some(m) = matcher {
            out.push_str(&format!("matcher = {m:?}\n"));
        }
        out.push_str(&format!(
            "[[hooks.{event}.hooks]]\ntype = \"command\"\ncommand = {command:?}\n"
        ));
    }
    out
}

// ---------------------------------------------------------------------------------------
// OpenCode plugin dialect

fn js(text: &str) -> String {
    serde_json::to_string(text).expect("JSON string")
}

/// A native OpenCode 2 plugin that does what `hooks` describe.
fn opencode_plugin(hooks: &[Hook], sandbox: &Sandbox) -> String {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut idle = Vec::new();
    let mut step = Vec::new();
    for hook in hooks {
        match hook {
            Hook::BlockShell { needle, reason, .. } => before.push(format!(
                "if (event.tool === \"shell\" && String(event.input?.command).includes({})) throw new Error({})",
                js(needle),
                js(reason)
            )),
            Hook::RewriteShell { from, to } => before.push(format!(
                "if (event.tool === \"shell\" && String(event.input?.command).includes({})) event.input = {{ ...event.input, command: {} }}",
                js(from),
                js(to)
            )),
            Hook::GuardWritePath { suffix, reason } => before.push(format!(
                "if ((event.tool === \"write\" || event.tool === \"edit\") && String(event.input?.path).endsWith({})) throw new Error({})",
                js(suffix),
                js(reason)
            )),
            Hook::GuardEditContent { needle, reason } => before.push(format!(
                "if (event.tool === \"edit\" && String(event.input?.newString).includes({})) throw new Error({})",
                js(needle),
                js(reason)
            )),
            Hook::ContextAfterShell { text } => after.push(format!(
                "if (event.tool === \"shell\" && event.status === \"completed\") event.result = {{ ...event.result, content: appendText(event.result.content, {}) }}",
                js(text)
            )),
            Hook::ReplaceShellOutput { text } => after.push(format!(
                "if (event.tool === \"shell\" && event.status === \"completed\") event.result = {{ ...event.result, content: {} }}",
                js(text)
            )),
            Hook::BlockStopOnce { reason } => idle.push(format!(
                "if (!stopped.has(event.sessionID)) {{ stopped.add(event.sessionID); await ctx.session.synthetic({{ sessionID: event.sessionID, text: {} }}) }}",
                js(reason)
            )),
            Hook::PassStop => idle.push("void event".to_string()),
            Hook::ContextOnPrompt { text } => {
                step.push(format!("if (event.first) event.messages.push({{ text: {} }})", js(text)))
            }
            Hook::LogPayload { event, tool } => {
                let file = js(&payload_log(sandbox, *event).display().to_string());
                let name = match tool {
                    Some(ToolKind::Shell) => "shell",
                    Some(ToolKind::Write) => "write",
                    Some(ToolKind::Edit) => "edit",
                    None => "",
                };
                let line = format!(
                    "if ({} === \"\" || event.tool === {}) appendFileSync({file}, JSON.stringify({{ tool: event.tool, input: event.input, sessionID: event.sessionID }}) + \"\\n\")",
                    js(name),
                    js(name)
                );
                match event {
                    Event::PreTool => before.push(line),
                    Event::PostTool => after.push(line),
                    other => panic!("OpenCode plugin has no {other:?} log"),
                }
            }
            other => panic!("no OpenCode plugin form for {other:?}"),
        }
    }
    format!(
        r#"import {{ appendFileSync }} from "node:fs"
function appendText(content, text) {{
  if (Array.isArray(content)) return [...content, {{ type: "text", text }}]
  return [typeof content === "string" ? content : "", text].filter(Boolean).join("\n")
}}
export default {{ id: "mockdog-conformance", async setup(ctx) {{
  const stopped = new Set()
  await ctx.tool.hook("execute.before", (event) => {{ {} }})
  await ctx.tool.hook("execute.after", (event) => {{ {} }})
  await ctx.session.hook("experimental.idle", async (event) => {{ {} }})
  await ctx.session.hook("experimental.step", (event) => {{ {} }})
}} }}
"#,
        before.join("\n    "),
        after.join("\n    "),
        idle.join("\n    "),
        step.join("\n    ")
    )
}

// ---------------------------------------------------------------------------------------
// Running

fn opencode_package(protocol: OpenCodeProtocol) -> &'static str {
    match protocol {
        OpenCodeProtocol::Chat => "@opencode/ai/providers/openai-compatible",
        OpenCodeProtocol::Responses => "@opencode/ai/providers/openai-compatible/responses",
        OpenCodeProtocol::Anthropic => "@opencode/ai/providers/anthropic-compatible",
    }
}

fn write_opencode_config(sandbox: &Sandbox, base_url: &str, protocol: OpenCodeProtocol) {
    let dir = sandbox.home().join(".config/opencode");
    fs::create_dir_all(dir.join("plugins")).expect("create plugins dir");
    let config = json!({
        "model": "mockdog/mock-model",
        "providers": { "mockdog": {
            "name": "mockdog",
            "env": ["MOCKDOG_API_KEY"],
            "package": opencode_package(protocol),
            // All three packages add their own path to the base URL.
            "settings": { "baseURL": format!("{base_url}/v1") },
            "models": { "mock-model": { "name": "Mock model" } }
        }}
    });
    fs::write(dir.join("opencode.jsonc"), config.to_string()).expect("write opencode.jsonc");
}

/// Writes the harness config for `hooks` and returns the CLI command.
fn command_for(
    harness: Harness,
    sandbox: &Sandbox,
    base_url: &str,
    hooks: &[Hook],
) -> std::process::Command {
    match harness {
        Harness::ClaudeCode => {
            let entries = shell_hooks(Dialect::Claude, hooks, sandbox);
            sandbox.write_repo_file(
                ".claude/settings.json",
                &json!({ "hooks": hooks_json(&entries, None) }).to_string(),
            );
            let mut cmd = sandbox.command("claude");
            cmd.args([
                "-p",
                PROMPT,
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
        }
        Harness::Codex => {
            let entries = shell_hooks(Dialect::Codex, hooks, sandbox);
            let codex_home = sandbox.root().join("codex-home");
            fs::create_dir_all(&codex_home).expect("create CODEX_HOME");
            let config = format!(
                "model = \"mockdog-model\"\nmodel_provider = \"mockdog\"\napproval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n\n[model_providers.mockdog]\nname = \"mockdog\"\nbase_url = \"{base_url}/v1\"\nwire_api = \"responses\"\nrequest_max_retries = 0\nstream_max_retries = 0\n\n[features]\nhooks = true\n{}",
                codex_hooks_toml(&entries)
            );
            fs::write(codex_home.join("config.toml"), config).expect("write config.toml");
            let mut cmd = sandbox.command("codex");
            cmd.args([
                "exec",
                "--skip-git-repo-check",
                // Hooks from config.toml need persisted trust. The sandbox is throwaway.
                "--dangerously-bypass-hook-trust",
                PROMPT,
            ])
            .env("CODEX_HOME", codex_home)
            .stdin(std::process::Stdio::null());
            cmd
        }
        Harness::GeminiCli => {
            let entries = shell_hooks(Dialect::Gemini, hooks, sandbox);
            let dir = sandbox.home().join(".gemini");
            fs::create_dir_all(&dir).expect("create .gemini");
            let settings = json!({
                "security": { "auth": { "selectedType": "gemini-api-key" } },
                "privacy": { "usageStatisticsEnabled": false },
                "general": { "enableAutoUpdate": false },
                "hooks": hooks_json(&entries, Some(5000))
            });
            fs::write(dir.join("settings.json"), settings.to_string()).expect("write settings");
            let mut cmd = sandbox.command("gemini");
            // `-m`: the default `auto` model first sends a classifier request that would use a
            // scripted turn.
            cmd.args([
                "-m",
                "gemini-mockdog",
                "--approval-mode",
                "yolo",
                "-p",
                PROMPT,
            ])
            .env("GEMINI_API_KEY", "gemini-mockdog-key")
            .env("GOOGLE_GEMINI_BASE_URL", base_url)
            .env("GEMINI_CLI_TRUST_WORKSPACE", "true")
            .stdin(std::process::Stdio::null());
            cmd
        }
        Harness::Antigravity => {
            let entries = shell_hooks(Dialect::Antigravity, hooks, sandbox);
            let gemini = sandbox.home().join(".gemini");
            fs::create_dir_all(gemini.join("antigravity-cli")).expect("create antigravity-cli");
            fs::create_dir_all(gemini.join("config")).expect("create config");
            fs::write(
                gemini.join("antigravity-cli/settings.json"),
                json!({ "modelProvider": "gemini", "enableTelemetry": false }).to_string(),
            )
            .expect("write settings");
            fs::write(
                gemini.join("config/hooks.json"),
                antigravity_hooks_json(&entries).to_string(),
            )
            .expect("write hooks.json");
            let mut cmd = sandbox.command("agy");
            cmd.args(["-p", PROMPT, "--dangerously-skip-permissions"])
                .env("GEMINI_API_KEY", "agy-mockdog-key")
                .env("GOOGLE_GEMINI_BASE_URL", base_url)
                .stdin(std::process::Stdio::null());
            cmd
        }
        Harness::OpenCode(protocol) => {
            write_opencode_config(sandbox, base_url, protocol);
            fs::write(
                sandbox.home().join(".config/opencode/plugins/hooks.js"),
                opencode_plugin(hooks, sandbox),
            )
            .expect("write plugin");
            opencode_command(sandbox)
        }
        Harness::OpenCodeBridge => {
            write_opencode_config(sandbox, base_url, OpenCodeProtocol::Anthropic);
            fs::write(
                sandbox
                    .home()
                    .join(".config/opencode/plugins/claude-hooks-bridge.js"),
                BRIDGE_JS,
            )
            .expect("write bridge");
            let entries = shell_hooks(Dialect::Claude, hooks, sandbox);
            sandbox.write_repo_file(
                ".claude/settings.json",
                &json!({ "hooks": hooks_json(&entries, None) }).to_string(),
            );
            opencode_command(sandbox)
        }
    }
}

/// `--standalone` skips the background service. `--title` skips the title request, which
/// would use a scripted turn in a scenario without tool calls.
fn opencode_command(sandbox: &Sandbox) -> std::process::Command {
    let mut cmd = sandbox.command("opencode");
    cmd.args([
        "run",
        "--standalone",
        "--auto",
        "--title",
        "mockdog",
        PROMPT,
    ])
    .env("MOCKDOG_API_KEY", "opencode-mockdog-key")
    .stdin(std::process::Stdio::null());
    cmd
}

/// Runs `case` in every harness that can run it and panics with every failure at once.
pub async fn run_case(case: &Case) {
    let mut failures = Vec::new();
    for harness in Harness::COLUMNS.iter().chain(case.extra.iter()).copied() {
        let plan = (case.plan)(harness);
        let Some(spec) = plan.run else { continue };
        let sandbox = Sandbox::new(&format!("mockdog-{}-", case.id.replace('_', "-")));
        (spec.setup)(&sandbox);
        let scenario = (spec.scenario)(&sandbox);
        let hooks = spec.hooks.clone();
        let run = run_against_mockdog(&scenario, |base_url| {
            command_for(harness, &sandbox, base_url, &hooks)
        })
        .await;
        let mut omitted: Vec<&str> = vec![PROMPT];
        omitted.extend(spec.hooks.iter().flat_map(Hook::texts));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.assert_scenario_passed();
            run.assert_transcript_omits(&omitted);
            (spec.check)(&sandbox, &run);
        }));
        if let Err(err) = result {
            let msg = err
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            failures.push(format!("--- {harness:?} ({:?})\n{msg}", plan.cell));
        }
    }
    assert!(
        failures.is_empty(),
        "case {} failed in {} harness(es):\n{}",
        case.id,
        failures.len(),
        failures.join("\n")
    );
}

/// The README capability matrix, generated from the case table.
pub fn render_matrix(cases: &[&Case]) -> String {
    let mut notes: Vec<String> = Vec::new();
    let mut out = String::from("| Case |");
    for h in Harness::COLUMNS {
        out.push_str(&format!(" {} |", h.column()));
    }
    out.push_str("\n|---|");
    out.push_str(&"---|".repeat(Harness::COLUMNS.len()));
    out.push('\n');
    for case in cases {
        out.push_str(&format!("| {} (`{}`) |", case.title, case.id));
        for h in Harness::COLUMNS {
            let cell = match (case.plan)(h).cell {
                Cell::Yes => "yes".to_string(),
                Cell::Differs(n) => {
                    notes.push(n.to_string());
                    format!("differs ({})", notes.len())
                }
                Cell::No(n) => {
                    notes.push(n.to_string());
                    format!("no ({})", notes.len())
                }
                Cell::NotTested(n) => {
                    notes.push(n.to_string());
                    format!("not tested ({})", notes.len())
                }
            };
            out.push_str(&format!(" {cell} |"));
        }
        out.push('\n');
    }
    out.push('\n');
    for (idx, note) in notes.iter().enumerate() {
        out.push_str(&format!("{}. {note}\n", idx + 1));
    }
    out
}
