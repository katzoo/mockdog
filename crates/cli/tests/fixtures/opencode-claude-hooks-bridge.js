// Reference bridge: runs Claude Code command hooks from `.claude/settings.json` inside
// OpenCode 2. The differential E2E tests (hook_bridge_e2e.rs) run the same hooks and
// scenarios in Claude Code and in OpenCode with this plugin. They expect the same result.
//
// Contract: Claude Code's hook behavior. Hook scripts see Claude Code tool names and input
// fields. They decide with `exit 2` or JSON on stdout. The result reaches the model the way
// OpenCode allows (tool error, tool output, synthetic message).
import { spawnSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"

// OpenCode tool name -> Claude Code tool name.
const TOOL_NAMES = {
  shell: "Bash",
  read: "Read",
  write: "Write",
  edit: "Edit",
  glob: "Glob",
  grep: "Grep",
  webfetch: "WebFetch",
}

// OpenCode input field -> Claude Code input field. A hook that reads `file_path` must see
// the path, or a guard on writes lets every write through without an error.
const FIELD_NAMES = {
  path: "file_path",
  oldString: "old_string",
  newString: "new_string",
  replaceAll: "replace_all",
}
const FIELD_NAMES_BACK = Object.fromEntries(Object.entries(FIELD_NAMES).map(([a, b]) => [b, a]))

function renameKeys(input, names) {
  if (!input || typeof input !== "object") return input
  return Object.fromEntries(Object.entries(input).map(([k, v]) => [names[k] ?? k, v]))
}

// Tool output is a string or a list of parts (`{ type: "text", text }` and files).
function outputText(content) {
  if (typeof content === "string") return content
  if (!Array.isArray(content)) return ""
  return content
    .filter((part) => part.type === "text")
    .map((part) => part.text)
    .join("\n")
}

function appendText(content, text) {
  if (Array.isArray(content)) return [...content, { type: "text", text }]
  return [typeof content === "string" ? content : "", text].filter(Boolean).join("\n")
}

function loadHooks(dir) {
  try {
    return JSON.parse(readFileSync(join(dir, ".claude", "settings.json"), "utf8")).hooks ?? {}
  } catch {
    return {}
  }
}

// Command hooks for `event`. A missing, empty or "*" matcher matches every tool. Any other
// matcher is a regex on the Claude Code tool name, as in Claude Code.
function commandsFor(hooks, event, toolName) {
  const out = []
  for (const group of hooks[event] ?? []) {
    const m = group.matcher
    const matches =
      toolName === undefined || !m || m === "*" || new RegExp(`^(?:${m})$`).test(toolName)
    if (!matches) continue
    for (const h of group.hooks ?? []) if (h.type === "command") out.push(h)
  }
  return out
}

function runHook(hook, payload, dir) {
  const res = spawnSync("sh", ["-c", hook.command], {
    input: JSON.stringify(payload),
    encoding: "utf8",
    cwd: dir,
    env: { ...process.env, CLAUDE_PROJECT_DIR: dir },
    timeout: (hook.timeout ?? 60) * 1000,
  })
  let json = null
  if (res.status === 0 && res.stdout.trim().startsWith("{")) {
    try {
      json = JSON.parse(res.stdout)
    } catch {
      json = null
    }
  }
  return { status: res.status, stderr: (res.stderr ?? "").trim(), json }
}

// Returns the block reason, or null when the hook lets the action go ahead. Exit codes other
// than 0 and 2 are hook errors and do not block, as in Claude Code.
function blockReason(result) {
  if (result.status === 2) return result.stderr || "blocked by hook"
  const out = result.json
  if (!out) return null
  const specific = out.hookSpecificOutput ?? {}
  if (specific.permissionDecision === "deny") {
    return specific.permissionDecisionReason ?? out.reason ?? "blocked by hook"
  }
  if (out.decision === "block") return out.reason ?? "blocked by hook"
  return null
}

export default {
  id: "claude-hooks-bridge",
  async setup(ctx) {
    const dir = process.cwd()
    const continuing = new Set()

    await ctx.tool.hook("execute.before", (event) => {
      const hooks = loadHooks(dir)
      const toolName = TOOL_NAMES[event.tool] ?? event.tool
      for (const hook of commandsFor(hooks, "PreToolUse", toolName)) {
        const result = runHook(
          hook,
          {
            session_id: event.sessionID,
            cwd: dir,
            hook_event_name: "PreToolUse",
            tool_name: toolName,
            tool_input: renameKeys(event.input, FIELD_NAMES),
            tool_use_id: event.id,
          },
          dir,
        )
        const reason = blockReason(result)
        if (reason) throw new Error(reason)
        const updated = result.json?.hookSpecificOutput?.updatedInput
        if (updated) event.input = renameKeys(updated, FIELD_NAMES_BACK)
      }
    })

    await ctx.tool.hook("execute.after", (event) => {
      if (event.status !== "completed") return
      const hooks = loadHooks(dir)
      const toolName = TOOL_NAMES[event.tool] ?? event.tool
      const extra = []
      for (const hook of commandsFor(hooks, "PostToolUse", toolName)) {
        const result = runHook(
          hook,
          {
            session_id: event.sessionID,
            cwd: dir,
            hook_event_name: "PostToolUse",
            tool_name: toolName,
            tool_input: renameKeys(event.input, FIELD_NAMES),
            tool_response: outputText(event.result?.content),
            tool_use_id: event.id,
          },
          dir,
        )
        // OpenCode has no separate message for hook context, so it goes into the tool output.
        const context = result.json?.hookSpecificOutput?.additionalContext
        if (context) extra.push(context)
        const reason = blockReason(result)
        if (reason) extra.push(reason)
      }
      if (extra.length > 0) {
        event.result = { ...event.result, content: appendText(event.result.content, extra.join("\n")) }
      }
    })

    await ctx.session.hook("experimental.idle", async (event) => {
      const hooks = loadHooks(dir)
      const active = continuing.has(event.sessionID)
      for (const hook of commandsFor(hooks, "Stop", undefined)) {
        const result = runHook(
          hook,
          {
            session_id: event.sessionID,
            cwd: dir,
            hook_event_name: "Stop",
            stop_hook_active: active,
          },
          dir,
        )
        const reason = blockReason(result)
        if (reason) {
          continuing.add(event.sessionID)
          await ctx.session.synthetic({ sessionID: event.sessionID, text: reason })
          return
        }
      }
      continuing.delete(event.sessionID)
    })
  },
}
