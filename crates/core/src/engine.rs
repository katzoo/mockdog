use crate::protocol::{
    NormalizedRequest, Protocol, WireResponse, encode_error, encode_reply, normalize_request,
};
use crate::redaction::{RedactionConfig, redact_headers, redact_request_body};
use crate::scenario::{ChaosConfig, Scenario, TurnExpect, TurnReply};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// Text sent back for a main-loop request that arrives after every scripted turn was used.
pub const UNEXPECTED_REQUEST_REPLY: &str = "mockdog: no scripted turn left for this request.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordedTurn {
    pub seq: usize,
    pub turn_id: Option<String>,
    pub is_side_request: bool,
    pub protocol: Protocol,
    pub normalized: NormalizedRequest,
    pub headers: BTreeMap<String, String>,
    pub redacted_body: Value,
    pub expectation_failures: Vec<String>,
    pub injected_error_status: Option<u16>,
    /// The request arrived after every scripted turn was used.
    #[serde(default)]
    pub is_unexpected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TranscriptSummary {
    pub scenario_name: Option<String>,
    pub total_turns_defined: usize,
    pub main_turns_consumed: usize,
    pub side_requests_handled: usize,
    pub unexpected_requests: usize,
    pub all_expectations_passed: bool,
    pub records: Vec<RecordedTurn>,
}

#[derive(Debug)]
pub struct EngineOutcome {
    pub wire: WireResponse,
    pub turn_id: Option<String>,
    pub is_side_request: bool,
    pub is_unexpected: bool,
    pub expectation_failures: Vec<String>,
}

pub struct ScenarioEngine {
    scenario: Scenario,
    redaction: RedactionConfig,
    next_turn_idx: usize,
    seq: usize,
    side_requests_handled: usize,
    unexpected_requests: usize,
    fired_fail_once: HashSet<usize>,
    records: Vec<RecordedTurn>,
}

impl ScenarioEngine {
    pub fn new(scenario: Scenario, redaction: RedactionConfig) -> Self {
        Self {
            scenario,
            redaction,
            next_turn_idx: 0,
            seq: 0,
            side_requests_handled: 0,
            unexpected_requests: 0,
            fired_fail_once: HashSet::new(),
            records: Vec::new(),
        }
    }

    pub fn handle_request(
        &mut self,
        protocol: Protocol,
        raw_headers: &BTreeMap<String, String>,
        raw_body: &Value,
    ) -> EngineOutcome {
        self.seq += 1;
        let normalized = normalize_request(protocol, raw_body);
        let headers = redact_headers(raw_headers, &self.redaction);
        let redacted_body = redact_request_body(raw_body, &self.redaction);

        // Side-Request Router: background calls without tools (e.g. session title / classifier)
        // never consume a scripted main-loop turn when the scenario defines tools or side reply.
        if !normalized.has_tools
            && let Some(side_text) = &self.scenario.side_requests.reply_when_no_tools
            && self.scenario_expects_tools()
        {
            self.side_requests_handled += 1;
            let reply = TurnReply {
                text: side_text.clone(),
                tool_calls: Vec::new(),
            };
            let wire = encode_reply(&normalized, &reply, self.seq, ChaosConfig::default());
            self.records.push(RecordedTurn {
                seq: self.seq,
                turn_id: None,
                is_side_request: true,
                protocol,
                normalized,
                headers,
                redacted_body,
                expectation_failures: Vec::new(),
                injected_error_status: None,
                is_unexpected: false,
            });
            return EngineOutcome {
                wire,
                turn_id: None,
                is_side_request: true,
                is_unexpected: false,
                expectation_failures: Vec::new(),
            };
        }

        // A request after the last scripted turn is a failure (for example a Stop hook that
        // blocked when it should not). Record it and end the turn with plain text, so the
        // harness stops instead of retrying a 5xx.
        if self.next_turn_idx >= self.scenario.turns.len() {
            self.unexpected_requests += 1;
            let failure = format!(
                "unexpected request: all {} scripted turn(s) were already used",
                self.scenario.turns.len()
            );
            let reply = TurnReply {
                text: UNEXPECTED_REQUEST_REPLY.to_string(),
                tool_calls: Vec::new(),
            };
            let wire = encode_reply(&normalized, &reply, self.seq, ChaosConfig::default());
            self.records.push(RecordedTurn {
                seq: self.seq,
                turn_id: None,
                is_side_request: false,
                protocol,
                normalized,
                headers,
                redacted_body,
                expectation_failures: vec![failure.clone()],
                injected_error_status: None,
                is_unexpected: true,
            });
            return EngineOutcome {
                wire,
                turn_id: None,
                is_side_request: false,
                is_unexpected: true,
                expectation_failures: vec![failure],
            };
        }

        let turn_idx = self.next_turn_idx;
        let turn = self.scenario.turns[turn_idx].clone();

        // Optional fail_once chaos injection: fails first attempt without consuming the turn.
        if let Some(chaos) = &turn.chaos
            && let Some(status) = chaos.fail_once_status
            && self.fired_fail_once.insert(turn_idx)
        {
            let wire = encode_error(protocol, status, chaos.retry_after_secs);
            self.records.push(RecordedTurn {
                seq: self.seq,
                turn_id: Some(turn.id.clone()),
                is_side_request: false,
                protocol,
                normalized,
                headers,
                redacted_body,
                expectation_failures: Vec::new(),
                injected_error_status: Some(status),
                is_unexpected: false,
            });
            return EngineOutcome {
                wire,
                turn_id: Some(turn.id),
                is_side_request: false,
                is_unexpected: false,
                expectation_failures: Vec::new(),
            };
        }

        let expectation_failures = turn
            .expect
            .as_ref()
            .map(|exp| check_expectations(exp, &normalized))
            .unwrap_or_default();

        self.next_turn_idx += 1;
        let chaos = turn.chaos.unwrap_or_default();
        let wire = encode_reply(&normalized, &turn.reply, self.seq, chaos);

        self.records.push(RecordedTurn {
            seq: self.seq,
            turn_id: Some(turn.id.clone()),
            is_side_request: false,
            protocol,
            normalized,
            headers,
            redacted_body,
            expectation_failures: expectation_failures.clone(),
            injected_error_status: None,
            is_unexpected: false,
        });

        EngineOutcome {
            wire,
            turn_id: Some(turn.id),
            is_side_request: false,
            is_unexpected: false,
            expectation_failures,
        }
    }

    pub fn summary(&self) -> TranscriptSummary {
        let all_expectations_passed = self
            .records
            .iter()
            .all(|r| r.expectation_failures.is_empty());
        TranscriptSummary {
            scenario_name: self.scenario.name.clone(),
            total_turns_defined: self.scenario.turns.len(),
            main_turns_consumed: self.next_turn_idx,
            side_requests_handled: self.side_requests_handled,
            unexpected_requests: self.unexpected_requests,
            all_expectations_passed,
            records: self.records.clone(),
        }
    }

    fn scenario_expects_tools(&self) -> bool {
        self.scenario
            .turns
            .iter()
            .any(|t| !t.reply.tool_calls.is_empty())
    }
}

fn check_expectations(expect: &TurnExpect, req: &NormalizedRequest) -> Vec<String> {
    let mut failures = Vec::new();

    if let Some(needle) = &expect.user_prompt_contains {
        let found = req
            .last_user_text
            .as_deref()
            .is_some_and(|t| t.contains(needle));
        if !found {
            failures.push(format!(
                "expected user prompt to contain '{needle}', got {:?}",
                req.last_user_text
            ));
        }
    }

    if let Some(needle) = &expect.last_tool_result_contains {
        let found = req
            .last_tool_result
            .as_ref()
            .is_some_and(|tr| tr.content.contains(needle));
        if !found {
            failures.push(format!(
                "expected last tool_result to contain '{needle}', got {:?}",
                req.last_tool_result.as_ref().map(|tr| &tr.content)
            ));
        }
    }

    if let Some(expected_err) = expect.last_tool_result_is_error {
        let actual = req.last_tool_result.as_ref().map(|tr| tr.is_error);
        if actual != Some(expected_err) {
            failures.push(format!(
                "expected last tool_result is_error={expected_err}, got {actual:?}"
            ));
        }
    }

    if let Some(expected_id) = &expect.last_tool_use_id {
        let actual = req
            .last_tool_result
            .as_ref()
            .and_then(|tr| tr.tool_use_id.as_deref());
        if actual != Some(expected_id.as_str()) {
            failures.push(format!(
                "expected last tool_use_id='{expected_id}', got {actual:?}"
            ));
        }
    }

    if let Some(needle) = &expect.new_input_contains
        && !req.new_input_text.contains(needle.as_str())
    {
        // The new input can hold vendor prompts, so the failure names only the needle.
        failures.push(format!(
            "expected new input since the last model output to contain '{needle}'"
        ));
    }

    if let Some(needle) = &expect.new_input_not_contains
        && req.new_input_text.contains(needle.as_str())
    {
        failures.push(format!(
            "expected new input since the last model output not to contain '{needle}'"
        ));
    }

    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::{ScenarioFormat, parse_scenario};
    use serde_json::json;

    #[test]
    fn side_request_without_tools_does_not_consume_main_turn() {
        let raw = r#"
spec_version = 1
name = "hook-block"

[[turns]]
id = "t1"
[[turns.reply.tool_calls]]
id = "toolu_1"
name = "Edit"
[turns.reply.tool_calls.input]
file_path = "src/app.ts"

[[turns]]
id = "t2"
[turns.expect]
last_tool_result_contains = "no-any"
last_tool_result_is_error = true
[turns.reply]
text = "Blocked as expected."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario, RedactionConfig::default());
        let headers = BTreeMap::new();

        // Background request without tools (e.g. session title)
        let bg = json!({
            "model": "claude-haiku-4-5",
            "stream": false,
            "messages": [{ "role": "user", "content": "Generate a short title" }]
        });
        let bg_out = engine.handle_request(Protocol::AnthropicMessages, &headers, &bg);
        assert!(bg_out.is_side_request);
        assert_eq!(engine.summary().main_turns_consumed, 0);

        // Main Turn 1 with tools
        let turn1 = json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "tools": [{ "name": "Edit", "input_schema": {} }],
            "messages": [{ "role": "user", "content": "edit src/app.ts" }]
        });
        let out1 = engine.handle_request(Protocol::AnthropicMessages, &headers, &turn1);
        assert!(!out1.is_side_request);
        assert_eq!(out1.turn_id.as_deref(), Some("t1"));

        // Main Turn 2 carrying tool_result error from hook
        let turn2 = json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "tools": [{ "name": "Edit", "input_schema": {} }],
            "messages": [
                { "role": "user", "content": "edit src/app.ts" },
                { "role": "user", "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_1",
                    "is_error": true,
                    "content": "Blocked by gate no-any"
                }]}
            ]
        });
        let out2 = engine.handle_request(Protocol::AnthropicMessages, &headers, &turn2);
        assert!(out2.expectation_failures.is_empty());

        let summary = engine.summary();
        assert_eq!(summary.main_turns_consumed, 2);
        assert_eq!(summary.side_requests_handled, 1);
        assert!(summary.all_expectations_passed);
    }

    #[test]
    fn fail_once_status_injects_error_without_consuming_turn() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "flaky"
[turns.chaos]
fail_once_status = 429
retry_after_secs = 1
[turns.reply]
text = "Recovered."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario, RedactionConfig::default());
        let headers = BTreeMap::new();
        let req = json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }]
        });

        let first = engine.handle_request(Protocol::AnthropicMessages, &headers, &req);
        match first.wire {
            WireResponse::Json { status, .. } => assert_eq!(status, 429),
            _ => panic!("expected 429 JSON error"),
        }
        assert_eq!(engine.summary().main_turns_consumed, 0);

        let second = engine.handle_request(Protocol::AnthropicMessages, &headers, &req);
        match second.wire {
            WireResponse::Json { status, .. } => assert_eq!(status, 200),
            _ => panic!("expected 200 JSON reply"),
        }
        assert_eq!(engine.summary().main_turns_consumed, 1);
    }

    #[test]
    fn request_after_last_turn_is_recorded_as_unexpected_and_ends_the_turn() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "only"
[turns.reply]
text = "Done."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario, RedactionConfig::default());
        let headers = BTreeMap::new();
        let req = json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }]
        });

        engine.handle_request(Protocol::AnthropicMessages, &headers, &req);
        let extra = engine.handle_request(Protocol::AnthropicMessages, &headers, &req);

        assert!(extra.is_unexpected);
        assert_eq!(extra.turn_id, None);
        match extra.wire {
            WireResponse::Json { status, body, .. } => {
                assert_eq!(status, 200);
                assert_eq!(body["stop_reason"], "end_turn");
                assert_eq!(body["content"][0]["text"], UNEXPECTED_REQUEST_REPLY);
            }
            other => panic!("expected JSON reply, got {other:?}"),
        }

        let summary = engine.summary();
        assert_eq!(summary.main_turns_consumed, 1);
        assert_eq!(summary.unexpected_requests, 1);
        assert!(!summary.all_expectations_passed);
        assert!(summary.records[1].is_unexpected);
    }

    #[test]
    fn new_input_expectations_check_text_since_last_model_output() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "t1"
[[turns.reply.tool_calls]]
id = "toolu_1"
name = "Read"

[[turns]]
id = "t2"
[turns.expect]
new_input_contains = "CTX-1"
new_input_not_contains = "show me"
[turns.reply]
text = "ok"

[[turns]]
id = "t3"
[turns.expect]
new_input_contains = "never sent"
new_input_not_contains = "STOP-1"
[turns.reply]
text = "ok"
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario, RedactionConfig::default());
        let headers = BTreeMap::new();
        let tools = json!([{ "name": "Read", "input_schema": {} }]);

        let first = json!({
            "model": "m", "tools": tools,
            "messages": [{ "role": "user", "content": "show me a.txt" }]
        });
        engine.handle_request(Protocol::AnthropicMessages, &headers, &first);

        let second = json!({
            "model": "m", "tools": tools,
            "messages": [
                { "role": "user", "content": "show me a.txt" },
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": {} }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": "x=1" }
                ]},
                { "role": "system", "content": "hook additional context: CTX-1" }
            ]
        });
        let out2 = engine.handle_request(Protocol::AnthropicMessages, &headers, &second);
        assert!(
            out2.expectation_failures.is_empty(),
            "{:?}",
            out2.expectation_failures
        );

        let third = json!({
            "model": "m", "tools": tools,
            "messages": [
                { "role": "user", "content": "show me a.txt" },
                { "role": "assistant", "content": "ok" },
                { "role": "user", "content": "Stop hook feedback: STOP-1" }
            ]
        });
        let out3 = engine.handle_request(Protocol::AnthropicMessages, &headers, &third);
        assert_eq!(
            out3.expectation_failures,
            vec![
                "expected new input since the last model output to contain 'never sent'"
                    .to_string(),
                "expected new input since the last model output not to contain 'STOP-1'"
                    .to_string(),
            ]
        );
    }
}
