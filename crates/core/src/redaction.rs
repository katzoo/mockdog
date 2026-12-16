use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "cookie",
    "set-cookie",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RedactionConfig {
    /// Strips auth/session headers (`authorization`, `x-api-key`, `cookie`, etc.).
    pub redact_auth_headers: bool,
    /// Strips vendor `system` / `instructions` prompts so recorded transcripts never leak
    /// proprietary harness system prompts into repositories.
    pub redact_system_prompts: bool,
    /// Replaces built-in tool description strings with `[REDACTED_TOOL_DESCRIPTION]` while
    /// keeping tool names and input schema keys inspectable.
    pub redact_tool_descriptions: bool,
}

impl Default for RedactionConfig {
    fn default() -> Self {
        Self {
            redact_auth_headers: true,
            redact_system_prompts: true,
            redact_tool_descriptions: true,
        }
    }
}

pub fn redact_headers(
    headers: &BTreeMap<String, String>,
    cfg: &RedactionConfig,
) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| {
            let lower = k.to_ascii_lowercase();
            let redacted = if cfg.redact_auth_headers
                && (SENSITIVE_HEADERS.contains(&lower.as_str())
                    || lower.contains("token")
                    || lower.contains("secret"))
            {
                "[REDACTED]".to_string()
            } else {
                v.clone()
            };
            (lower, redacted)
        })
        .collect()
}

pub fn redact_request_body(body: &Value, cfg: &RedactionConfig) -> Value {
    let mut cloned = body.clone();
    let Some(obj) = cloned.as_object_mut() else {
        return cloned;
    };

    if cfg.redact_system_prompts {
        // Anthropic `system`, OpenAI Responses `instructions`, Gemini `systemInstruction`
        for key in [
            "system",
            "instructions",
            "systemInstruction",
            "system_instruction",
        ] {
            if obj.contains_key(key) {
                obj.insert(
                    key.to_string(),
                    Value::String("[REDACTED_SYSTEM_PROMPT]".into()),
                );
            }
        }

        // `system` / `developer` messages inside Anthropic or OpenAI Chat `messages` and
        // OpenAI Responses `input` (Codex sends its instructions there).
        for key in ["messages", "input"] {
            let Some(messages) = obj.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            for msg in messages {
                let is_system_role = msg
                    .get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r == "system" || r == "developer");
                if is_system_role && let Some(msg_obj) = msg.as_object_mut() {
                    msg_obj.insert(
                        "content".to_string(),
                        Value::String("[REDACTED_SYSTEM_PROMPT]".into()),
                    );
                }
            }
        }
    }

    if cfg.redact_tool_descriptions
        && let Some(tools) = obj.get_mut("tools").and_then(Value::as_array_mut)
    {
        for tool in tools {
            redact_tool_object(tool);
        }
    }

    cloned
}

fn redact_tool_object(tool: &mut Value) {
    let Some(obj) = tool.as_object_mut() else {
        return;
    };
    redact_description_field(obj);
    if let Some(func) = obj.get_mut("function").and_then(Value::as_object_mut) {
        redact_description_field(func);
    }
}

fn redact_description_field(obj: &mut Map<String, Value>) {
    if obj.contains_key("description") {
        obj.insert(
            "description".to_string(),
            Value::String("[REDACTED_TOOL_DESCRIPTION]".into()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_auth_headers_and_system_prompts_by_default() {
        let mut headers = BTreeMap::new();
        headers.insert("X-Api-Key".into(), "sk-ant-secret".into());
        headers.insert("Authorization".into(), "Bearer eyJ...".into());
        headers.insert("Content-Type".into(), "application/json".into());

        let cfg = RedactionConfig::default();
        let clean_headers = redact_headers(&headers, &cfg);
        assert_eq!(
            clean_headers.get("x-api-key").map(String::as_str),
            Some("[REDACTED]")
        );
        assert_eq!(
            clean_headers.get("authorization").map(String::as_str),
            Some("[REDACTED]")
        );
        assert_eq!(
            clean_headers.get("content-type").map(String::as_str),
            Some("application/json")
        );

        let body = json!({
            "model": "claude-sonnet-4-6",
            "system": "Proprietary harness system prompt",
            "tools": [
                { "name": "Edit", "description": "Long vendor tool prompt", "input_schema": {} }
            ],
            "messages": [
                { "role": "user", "content": "fix bug" }
            ]
        });

        let clean_body = redact_request_body(&body, &cfg);
        assert_eq!(clean_body["system"], "[REDACTED_SYSTEM_PROMPT]");
        assert_eq!(clean_body["tools"][0]["name"], "Edit");
        assert_eq!(
            clean_body["tools"][0]["description"],
            "[REDACTED_TOOL_DESCRIPTION]"
        );
        assert_eq!(clean_body["messages"][0]["content"], "fix bug");
    }

    #[test]
    fn redacts_developer_messages_in_responses_input() {
        let body = json!({
            "model": "gpt-5",
            "instructions": "Proprietary harness instructions",
            "input": [
                { "type": "message", "role": "developer",
                  "content": [{ "type": "input_text", "text": "vendor skills prompt" }] },
                { "type": "message", "role": "user",
                  "content": [{ "type": "input_text", "text": "fix bug" }] },
                { "type": "function_call_output", "call_id": "call_1", "output": "ok" }
            ]
        });

        let clean = redact_request_body(&body, &RedactionConfig::default());
        assert_eq!(clean["instructions"], "[REDACTED_SYSTEM_PROMPT]");
        assert_eq!(clean["input"][0]["content"], "[REDACTED_SYSTEM_PROMPT]");
        assert_eq!(clean["input"][1]["content"][0]["text"], "fix bug");
        assert_eq!(clean["input"][2]["output"], "ok");
    }
}
