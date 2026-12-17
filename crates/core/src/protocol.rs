use crate::scenario::{ChaosConfig, TurnReply};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    AnthropicMessages,
    OpenAiResponses,
    OpenAiChat,
}

/// The last tool result in a request. Holds request text, so it has no `Serialize` and its
/// `Debug` prints lengths only: it is for matching and never reaches a transcript or a log.
#[derive(Clone, PartialEq, Eq)]
pub struct NormalizedToolResult {
    pub tool_use_id: Option<String>,
    pub is_error: bool,
    pub content: String,
}

/// What the engine reads from a request to match turns and check expectations.
///
/// Holds request text, which can include the harness's own prompt anywhere (system fields,
/// injected user messages, wrapped tool results). It has no `Serialize` on purpose: the
/// transcript keeps only [`crate::RequestFacts`], built from names, counts and lengths, and
/// `Debug` prints lengths instead of text.
#[derive(Clone, PartialEq, Eq)]
pub struct NormalizedRequest {
    pub protocol: Protocol,
    pub model: String,
    pub stream: bool,
    pub has_tools: bool,
    pub tool_names: Vec<String>,
    pub last_user_text: Option<String>,
    pub last_tool_result: Option<NormalizedToolResult>,
    /// Text of everything the harness appended after the model's last output: tool results,
    /// user text, and `system` / `developer` messages. Hook output lands here (for example
    /// `additionalContext` or Stop hook feedback), whichever role the harness puts it in.
    pub new_input_text: String,
    /// Kind and length of each part of `new_input_text`, without the text.
    pub new_input_parts: Vec<InputPart>,
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

impl fmt::Debug for NormalizedToolResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NormalizedToolResult")
            .field("tool_use_id", &self.tool_use_id)
            .field("is_error", &self.is_error)
            .field("content_chars", &char_count(&self.content))
            .finish()
    }
}

impl fmt::Debug for NormalizedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NormalizedRequest")
            .field("protocol", &self.protocol)
            .field("model", &self.model)
            .field("stream", &self.stream)
            .field("tool_names", &self.tool_names)
            .field(
                "last_user_text_chars",
                &self.last_user_text.as_deref().map(char_count),
            )
            .field("last_tool_result", &self.last_tool_result)
            .field("new_input_text_chars", &char_count(&self.new_input_text))
            .field("new_input_parts", &self.new_input_parts)
            .finish_non_exhaustive()
    }
}

/// Where a part of the new input came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputKind {
    User,
    System,
    Developer,
    ToolResult,
    Other,
}

impl InputKind {
    fn from_role(role: Option<&str>) -> Self {
        match role {
            Some("user") => Self::User,
            Some("system") => Self::System,
            Some("developer") => Self::Developer,
            Some("tool") => Self::ToolResult,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
            Self::Developer => "developer",
            Self::ToolResult => "tool_result",
            Self::Other => "other",
        }
    }
}

/// One part of the new input: its kind and length in characters, never its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPart {
    pub kind: InputKind,
    pub chars: usize,
}

impl InputPart {
    fn new(kind: InputKind, text: &str) -> Self {
        Self {
            kind,
            chars: char_count(text),
        }
    }
}

/// Short text like `tool_result 12 chars, system 40 chars` for failure messages.
pub fn describe_input_parts(parts: &[InputPart]) -> String {
    if parts.is_empty() {
        return "nothing".to_string();
    }
    parts
        .iter()
        .map(|p| format!("{} {} chars", p.kind.label(), p.chars))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

impl SseFrame {
    pub fn encode(&self) -> String {
        match &self.event {
            Some(ev) => format!("event: {ev}\ndata: {}\n\n", self.data),
            None => format!("data: {}\n\n", self.data),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WireResponse {
    Json {
        status: u16,
        headers: Vec<(String, String)>,
        body: Value,
    },
    Sse {
        status: u16,
        frames: Vec<SseFrame>,
        chaos: ChaosConfig,
    },
}

pub fn normalize_request(protocol: Protocol, body: &Value) -> NormalizedRequest {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("mockdog-model")
        .to_string();
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let tool_names: Vec<String> = body
        .get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    t.get("name")
                        .and_then(Value::as_str)
                        .or_else(|| {
                            t.get("function")
                                .and_then(|f| f.get("name"))
                                .and_then(Value::as_str)
                        })
                        .map(ToString::to_string)
                })
                .collect()
        })
        .unwrap_or_default();

    let has_tools = !tool_names.is_empty();

    let (last_user_text, last_tool_result) = match protocol {
        Protocol::AnthropicMessages => extract_anthropic_last_signals(body),
        Protocol::OpenAiResponses => extract_openai_responses_signals(body),
        Protocol::OpenAiChat => extract_openai_chat_signals(body),
    };
    let (new_input_text, new_input_parts) = extract_new_input(protocol, body);

    NormalizedRequest {
        protocol,
        model,
        stream,
        has_tools,
        tool_names,
        last_user_text,
        last_tool_result,
        new_input_text,
        new_input_parts,
    }
}

/// Collects the text of all input items after the last model output item, and the kind and
/// length of each part.
fn extract_new_input(protocol: Protocol, body: &Value) -> (String, Vec<InputPart>) {
    let (items, is_model_output): (&[Value], fn(&Value) -> bool) = match protocol {
        Protocol::AnthropicMessages | Protocol::OpenAiChat => (
            body.get("messages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default(),
            |msg| msg.get("role").and_then(Value::as_str) == Some("assistant"),
        ),
        Protocol::OpenAiResponses => match body.get("input") {
            Some(Value::String(s)) => {
                return (s.clone(), vec![InputPart::new(InputKind::User, s)]);
            }
            Some(Value::Array(items)) => (items.as_slice(), is_responses_model_output),
            _ => return (String::new(), Vec::new()),
        },
    };

    let start = items
        .iter()
        .rposition(is_model_output)
        .map_or(0, |idx| idx + 1);

    let mut parts: Vec<(InputKind, String)> = Vec::new();
    for item in &items[start..] {
        let role_kind = InputKind::from_role(item.get("role").and_then(Value::as_str));
        match protocol {
            Protocol::AnthropicMessages => parts.extend(anthropic_message_parts(item, role_kind)),
            Protocol::OpenAiChat => {
                parts.push((role_kind, flatten_content_value(item.get("content"))));
            }
            Protocol::OpenAiResponses => match item.get("output") {
                Some(output) => {
                    parts.push((InputKind::ToolResult, flatten_content_value(Some(output))));
                }
                None => parts.push((role_kind, flatten_content_value(item.get("content")))),
            },
        }
    }
    parts.retain(|(_, text)| !text.is_empty());

    let summary = parts
        .iter()
        .map(|(kind, text)| InputPart::new(*kind, text))
        .collect();
    let text = parts
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n");
    (text, summary)
}

/// Responses API items produced by the model: assistant messages, reasoning, and every
/// `*_call` item (`function_call`, `custom_tool_call`, `local_shell_call`, ...).
fn is_responses_model_output(item: &Value) -> bool {
    if item.get("role").and_then(Value::as_str) == Some("assistant") {
        return true;
    }
    item.get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t == "reasoning" || t.ends_with("_call"))
}

fn anthropic_message_parts(msg: &Value, role_kind: InputKind) -> Vec<(InputKind, String)> {
    match msg.get("content") {
        Some(Value::String(s)) => vec![(role_kind, s.clone())],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|block| match block.get("type").and_then(Value::as_str) {
                Some("tool_result") => (
                    InputKind::ToolResult,
                    flatten_content_value(block.get("content")),
                ),
                _ => (
                    role_kind,
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn extract_anthropic_last_signals(body: &Value) -> (Option<String>, Option<NormalizedToolResult>) {
    let mut last_user_text = None;
    let mut last_tool_result = None;

    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            if msg.get("role").and_then(Value::as_str) != Some("user") {
                continue;
            }
            match msg.get("content") {
                Some(Value::String(s)) => {
                    last_user_text = Some(s.clone());
                }
                Some(Value::Array(blocks)) => {
                    let mut text_parts = Vec::new();
                    for block in blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") => {
                                if let Some(t) = block.get("text").and_then(Value::as_str) {
                                    text_parts.push(t.to_string());
                                }
                            }
                            Some("tool_result") => {
                                let tool_use_id = block
                                    .get("tool_use_id")
                                    .and_then(Value::as_str)
                                    .map(ToString::to_string);
                                let is_error = block
                                    .get("is_error")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let content = flatten_content_value(block.get("content"));
                                last_tool_result = Some(NormalizedToolResult {
                                    tool_use_id,
                                    is_error,
                                    content,
                                });
                            }
                            _ => {}
                        }
                    }
                    if !text_parts.is_empty() {
                        last_user_text = Some(text_parts.join("\n"));
                    }
                }
                _ => {}
            }
        }
    }

    (last_user_text, last_tool_result)
}

fn extract_openai_responses_signals(
    body: &Value,
) -> (Option<String>, Option<NormalizedToolResult>) {
    let mut last_user_text = None;
    let mut last_tool_result = None;

    match body.get("input") {
        Some(Value::String(s)) => {
            last_user_text = Some(s.clone());
        }
        Some(Value::Array(items)) => {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("function_call_output") => {
                        let tool_use_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .map(ToString::to_string);
                        let content = flatten_content_value(item.get("output"));
                        let is_error = item
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        last_tool_result = Some(NormalizedToolResult {
                            tool_use_id,
                            is_error,
                            content,
                        });
                    }
                    _ => {
                        if item.get("role").and_then(Value::as_str) == Some("user") {
                            let text = flatten_content_value(item.get("content"));
                            if !text.is_empty() {
                                last_user_text = Some(text);
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }

    (last_user_text, last_tool_result)
}

fn extract_openai_chat_signals(body: &Value) -> (Option<String>, Option<NormalizedToolResult>) {
    let mut last_user_text = None;
    let mut last_tool_result = None;

    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            match msg.get("role").and_then(Value::as_str) {
                Some("user") => {
                    let text = flatten_content_value(msg.get("content"));
                    if !text.is_empty() {
                        last_user_text = Some(text);
                    }
                }
                Some("tool") => {
                    let tool_use_id = msg
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    let content = flatten_content_value(msg.get("content"));
                    last_tool_result = Some(NormalizedToolResult {
                        tool_use_id,
                        is_error: false,
                        content,
                    });
                }
                _ => {}
            }
        }
    }

    (last_user_text, last_tool_result)
}

fn flatten_content_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .or_else(|| part.as_str().map(ToString::to_string))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

pub fn encode_reply(
    req: &NormalizedRequest,
    reply: &TurnReply,
    turn_seq: usize,
    chaos: ChaosConfig,
) -> WireResponse {
    match req.protocol {
        Protocol::AnthropicMessages => encode_anthropic(req, reply, turn_seq, chaos),
        Protocol::OpenAiResponses => encode_openai_responses(req, reply, turn_seq, chaos),
        Protocol::OpenAiChat => encode_openai_chat(req, reply, turn_seq, chaos),
    }
}

pub fn encode_error(
    protocol: Protocol,
    status: u16,
    retry_after_secs: Option<u64>,
) -> WireResponse {
    let mut headers = Vec::new();
    if let Some(secs) = retry_after_secs {
        headers.push(("retry-after".to_string(), secs.to_string()));
    }

    let body = match protocol {
        Protocol::AnthropicMessages => {
            let err_type = match status {
                429 => "rate_limit_error",
                529 => "overloaded_error",
                _ => "api_error",
            };
            json!({
                "type": "error",
                "error": {
                    "type": err_type,
                    "message": format!("mockdog injected HTTP {status}")
                }
            })
        }
        Protocol::OpenAiResponses | Protocol::OpenAiChat => json!({
            "error": {
                "message": format!("mockdog injected HTTP {status}"),
                "type": if status == 429 { "rate_limit_error" } else { "server_error" },
                "code": status.to_string()
            }
        }),
    };

    WireResponse::Json {
        status,
        headers,
        body,
    }
}

fn encode_anthropic(
    req: &NormalizedRequest,
    reply: &TurnReply,
    turn_seq: usize,
    chaos: ChaosConfig,
) -> WireResponse {
    let msg_id = format!("msg_mockdog_{turn_seq}");
    let stop_reason = if reply.tool_calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };

    if !req.stream {
        let mut content = Vec::new();
        if !reply.text.is_empty() {
            content.push(json!({ "type": "text", "text": reply.text }));
        }
        for call in &reply.tool_calls {
            content.push(json!({
                "type": "tool_use",
                "id": call.id,
                "name": call.name,
                "input": call.input
            }));
        }
        return WireResponse::Json {
            status: 200,
            headers: Vec::new(),
            body: json!({
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": req.model,
                "content": content,
                "stop_reason": stop_reason,
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": 120,
                    "output_tokens": 32,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }),
        };
    }

    let mut frames = Vec::new();
    frames.push(SseFrame {
        event: Some("message_start".into()),
        data: json!({
            "type": "message_start",
            "message": {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "content": [],
                "model": req.model,
                "stop_reason": Value::Null,
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": 120,
                    "output_tokens": 1,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        })
        .to_string(),
    });

    let mut block_index = 0usize;
    if !reply.text.is_empty() {
        frames.push(SseFrame {
            event: Some("content_block_start".into()),
            data: json!({
                "type": "content_block_start",
                "index": block_index,
                "content_block": { "type": "text", "text": "" }
            })
            .to_string(),
        });
        for chunk in split_utf8_chunks(&reply.text, 24) {
            frames.push(SseFrame {
                event: Some("content_block_delta".into()),
                data: json!({
                    "type": "content_block_delta",
                    "index": block_index,
                    "delta": { "type": "text_delta", "text": chunk }
                })
                .to_string(),
            });
        }
        frames.push(SseFrame {
            event: Some("content_block_stop".into()),
            data: json!({ "type": "content_block_stop", "index": block_index }).to_string(),
        });
        block_index += 1;
    }

    for call in &reply.tool_calls {
        frames.push(SseFrame {
            event: Some("content_block_start".into()),
            data: json!({
                "type": "content_block_start",
                "index": block_index,
                "content_block": {
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": {}
                }
            })
            .to_string(),
        });

        let input_json = call.input.to_string();
        for chunk in split_utf8_chunks(&input_json, 32) {
            frames.push(SseFrame {
                event: Some("content_block_delta".into()),
                data: json!({
                    "type": "content_block_delta",
                    "index": block_index,
                    "delta": { "type": "input_json_delta", "partial_json": chunk }
                })
                .to_string(),
            });
        }

        frames.push(SseFrame {
            event: Some("content_block_stop".into()),
            data: json!({ "type": "content_block_stop", "index": block_index }).to_string(),
        });
        block_index += 1;
    }

    frames.push(SseFrame {
        event: Some("message_delta".into()),
        data: json!({
            "type": "message_delta",
            "delta": { "stop_reason": stop_reason, "stop_sequence": Value::Null },
            "usage": { "output_tokens": 32 }
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("message_stop".into()),
        data: json!({ "type": "message_stop" }).to_string(),
    });

    WireResponse::Sse {
        status: 200,
        frames,
        chaos,
    }
}

fn encode_openai_responses(
    req: &NormalizedRequest,
    reply: &TurnReply,
    turn_seq: usize,
    chaos: ChaosConfig,
) -> WireResponse {
    let resp_id = format!("resp_mockdog_{turn_seq}");
    let mut output_items = Vec::new();

    if !reply.text.is_empty() {
        output_items.push(json!({
            "id": format!("msg_mockdog_{turn_seq}"),
            "type": "message",
            "status": "completed",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": reply.text, "annotations": [] }]
        }));
    }
    for (idx, call) in reply.tool_calls.iter().enumerate() {
        output_items.push(json!({
            "id": format!("fc_mockdog_{turn_seq}_{idx}"),
            "type": "function_call",
            "status": "completed",
            "call_id": call.id,
            "name": call.name,
            "arguments": call.input.to_string()
        }));
    }

    let completed_response = json!({
        "id": resp_id,
        "object": "response",
        "status": "completed",
        "model": req.model,
        "output": output_items,
        "usage": { "input_tokens": 120, "output_tokens": 32, "total_tokens": 152 }
    });

    if !req.stream {
        return WireResponse::Json {
            status: 200,
            headers: Vec::new(),
            body: completed_response,
        };
    }

    let mut frames = Vec::new();
    frames.push(SseFrame {
        event: Some("response.created".into()),
        data: json!({
            "type": "response.created",
            "response": {
                "id": resp_id,
                "object": "response",
                "status": "in_progress",
                "model": req.model,
                "output": []
            }
        })
        .to_string(),
    });

    let mut out_idx = 0usize;
    if !reply.text.is_empty() {
        let item_id = format!("msg_mockdog_{turn_seq}");
        frames.push(SseFrame {
            event: Some("response.output_item.added".into()),
            data: json!({
                "type": "response.output_item.added",
                "output_index": out_idx,
                "item": {
                    "id": item_id,
                    "type": "message",
                    "status": "in_progress",
                    "role": "assistant",
                    "content": []
                }
            })
            .to_string(),
        });
        for chunk in split_utf8_chunks(&reply.text, 24) {
            frames.push(SseFrame {
                event: Some("response.output_text.delta".into()),
                data: json!({
                    "type": "response.output_text.delta",
                    "item_id": item_id,
                    "output_index": out_idx,
                    "content_index": 0,
                    "delta": chunk
                })
                .to_string(),
            });
        }
        frames.push(SseFrame {
            event: Some("response.output_item.done".into()),
            data: json!({
                "type": "response.output_item.done",
                "output_index": out_idx,
                "item": {
                    "id": item_id,
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": reply.text, "annotations": [] }]
                }
            })
            .to_string(),
        });
        out_idx += 1;
    }

    for (idx, call) in reply.tool_calls.iter().enumerate() {
        let item_id = format!("fc_mockdog_{turn_seq}_{idx}");
        let args = call.input.to_string();
        frames.push(SseFrame {
            event: Some("response.output_item.added".into()),
            data: json!({
                "type": "response.output_item.added",
                "output_index": out_idx,
                "item": {
                    "id": item_id,
                    "type": "function_call",
                    "status": "in_progress",
                    "call_id": call.id,
                    "name": call.name,
                    "arguments": ""
                }
            })
            .to_string(),
        });
        for chunk in split_utf8_chunks(&args, 32) {
            frames.push(SseFrame {
                event: Some("response.function_call_arguments.delta".into()),
                data: json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": item_id,
                    "output_index": out_idx,
                    "delta": chunk
                })
                .to_string(),
            });
        }
        frames.push(SseFrame {
            event: Some("response.function_call_arguments.done".into()),
            data: json!({
                "type": "response.function_call_arguments.done",
                "item_id": item_id,
                "output_index": out_idx,
                "arguments": args
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.output_item.done".into()),
            data: json!({
                "type": "response.output_item.done",
                "output_index": out_idx,
                "item": {
                    "id": item_id,
                    "type": "function_call",
                    "status": "completed",
                    "call_id": call.id,
                    "name": call.name,
                    "arguments": args
                }
            })
            .to_string(),
        });
        out_idx += 1;
    }

    frames.push(SseFrame {
        event: Some("response.completed".into()),
        data: json!({
            "type": "response.completed",
            "response": completed_response
        })
        .to_string(),
    });

    WireResponse::Sse {
        status: 200,
        frames,
        chaos,
    }
}

fn encode_openai_chat(
    req: &NormalizedRequest,
    reply: &TurnReply,
    turn_seq: usize,
    chaos: ChaosConfig,
) -> WireResponse {
    let id = format!("chatcmpl_mockdog_{turn_seq}");
    let finish_reason = if reply.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };

    if !req.stream {
        let mut msg = json!({
            "role": "assistant",
            "content": if reply.text.is_empty() { Value::Null } else { Value::String(reply.text.clone()) }
        });
        if !reply.tool_calls.is_empty() {
            let calls: Vec<Value> = reply
                .tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.name, "arguments": c.input.to_string() }
                    })
                })
                .collect();
            msg["tool_calls"] = Value::Array(calls);
        }
        return WireResponse::Json {
            status: 200,
            headers: Vec::new(),
            body: json!({
                "id": id,
                "object": "chat.completion",
                "model": req.model,
                "choices": [{ "index": 0, "message": msg, "finish_reason": finish_reason }],
                "usage": { "prompt_tokens": 120, "completion_tokens": 32, "total_tokens": 152 }
            }),
        };
    }

    let mut frames = Vec::new();
    if !reply.text.is_empty() {
        for chunk in split_utf8_chunks(&reply.text, 24) {
            frames.push(SseFrame {
                event: None,
                data: json!({
                    "id": id,
                    "object": "chat.completion.chunk",
                    "model": req.model,
                    "choices": [{
                        "index": 0,
                        "delta": { "role": "assistant", "content": chunk },
                        "finish_reason": Value::Null
                    }]
                })
                .to_string(),
            });
        }
    }

    for (idx, call) in reply.tool_calls.iter().enumerate() {
        frames.push(SseFrame {
            event: None,
            data: json!({
                "id": id,
                "object": "chat.completion.chunk",
                "model": req.model,
                "choices": [{
                    "index": 0,
                    "delta": {
                        "role": "assistant",
                        "tool_calls": [{
                            "index": idx,
                            "id": call.id,
                            "type": "function",
                            "function": { "name": call.name, "arguments": "" }
                        }]
                    },
                    "finish_reason": Value::Null
                }]
            })
            .to_string(),
        });

        let args = call.input.to_string();
        for chunk in split_utf8_chunks(&args, 32) {
            frames.push(SseFrame {
                event: None,
                data: json!({
                    "id": id,
                    "object": "chat.completion.chunk",
                    "model": req.model,
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": idx,
                                "function": { "arguments": chunk }
                            }]
                        },
                        "finish_reason": Value::Null
                    }]
                })
                .to_string(),
            });
        }
    }

    frames.push(SseFrame {
        event: None,
        data: json!({
            "id": id,
            "object": "chat.completion.chunk",
            "model": req.model,
            "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_reason }]
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: None,
        data: "[DONE]".to_string(),
    });

    WireResponse::Sse {
        status: 200,
        frames,
        chaos,
    }
}

fn split_utf8_chunks(s: &str, max_chars: usize) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut count = 0usize;
    for ch in s.chars() {
        current.push(ch);
        count += 1;
        if count >= max_chars {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_new_input_includes_system_messages_after_last_assistant_turn() {
        // Shape sent by Claude Code: PostToolUse `additionalContext` arrives as a `system`
        // message after the tool_result.
        let body = json!({
            "messages": [
                { "role": "user", "content": "read a.txt" },
                { "role": "system", "content": [{ "type": "text", "text": "env info" }] },
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": {} }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": "x=1" }
                ]},
                { "role": "system", "content": [
                    { "type": "text", "text": "PostToolUse:Read hook additional context: CTX-1" }
                ]}
            ]
        });
        let req = normalize_request(Protocol::AnthropicMessages, &body);
        assert_eq!(
            req.new_input_text,
            "x=1\nPostToolUse:Read hook additional context: CTX-1"
        );
    }

    #[test]
    fn anthropic_new_input_without_assistant_turn_covers_all_messages() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "first" },
                { "role": "user", "content": [{ "type": "text", "text": "second" }] }
            ]
        });
        let req = normalize_request(Protocol::AnthropicMessages, &body);
        assert_eq!(req.new_input_text, "first\nsecond");
    }

    #[test]
    fn responses_new_input_starts_after_last_model_item() {
        // Shape sent by Codex CLI: PostToolUse `additionalContext` arrives as a `developer`
        // message between the function_call and its output.
        let body = json!({
            "input": [
                { "type": "message", "role": "user",
                  "content": [{ "type": "input_text", "text": "show a.txt" }] },
                { "type": "function_call", "name": "exec_command", "call_id": "call_1",
                  "arguments": "{}" },
                { "type": "message", "role": "developer",
                  "content": [{ "type": "input_text", "text": "CTX-1" }] },
                { "type": "function_call_output", "call_id": "call_1", "output": "x=1" }
            ]
        });
        let req = normalize_request(Protocol::OpenAiResponses, &body);
        assert_eq!(req.new_input_text, "CTX-1\nx=1");
    }

    #[test]
    fn responses_new_input_after_assistant_message() {
        let body = json!({
            "input": [
                { "type": "message", "role": "user",
                  "content": [{ "type": "input_text", "text": "show a.txt" }] },
                { "type": "message", "role": "assistant",
                  "content": [{ "type": "output_text", "text": "done" }] },
                { "type": "message", "role": "user",
                  "content": [{ "type": "input_text", "text": "<hook_prompt>STOP-1</hook_prompt>" }] }
            ]
        });
        let req = normalize_request(Protocol::OpenAiResponses, &body);
        assert_eq!(req.new_input_text, "<hook_prompt>STOP-1</hook_prompt>");
    }

    #[test]
    fn chat_new_input_after_last_assistant_message() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": null, "tool_calls": [] },
                { "role": "tool", "tool_call_id": "call_1", "content": "result" },
                { "role": "system", "content": "hook note" }
            ]
        });
        let req = normalize_request(Protocol::OpenAiChat, &body);
        assert_eq!(req.new_input_text, "result\nhook note");
    }

    #[test]
    fn new_input_parts_keep_kind_and_length_only() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "read a.txt" },
                { "role": "assistant", "content": "ok" },
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": "x=1" },
                    { "type": "text", "text": "hello" }
                ]},
                { "role": "system", "content": "CTX" }
            ]
        });
        let req = normalize_request(Protocol::AnthropicMessages, &body);
        assert_eq!(
            req.new_input_parts,
            vec![
                InputPart {
                    kind: InputKind::ToolResult,
                    chars: 3
                },
                InputPart {
                    kind: InputKind::User,
                    chars: 5
                },
                InputPart {
                    kind: InputKind::System,
                    chars: 3
                },
            ]
        );
        assert_eq!(
            describe_input_parts(&req.new_input_parts),
            "tool_result 3 chars, user 5 chars, system 3 chars"
        );
    }

    /// `{:?}` on a request (in a log line or a failed assert) must not print request text.
    #[test]
    fn debug_output_has_lengths_not_text() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "SECRET user" },
                { "role": "assistant", "content": "ok" },
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": "SECRET output" }
                ]}
            ]
        });
        let req = normalize_request(Protocol::AnthropicMessages, &body);
        let debug = format!("{req:?}");
        assert!(!debug.contains("SECRET"), "{debug}");
        assert!(debug.contains("new_input_text_chars: 13"), "{debug}");
    }
}
