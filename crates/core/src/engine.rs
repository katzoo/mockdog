use crate::protocol::{
    InputPart, NormalizedRequest, Protocol, WireResponse, describe_input_parts, encode_error,
    encode_reply, normalize_request,
};
use crate::scenario::{ChaosConfig, Scenario, TurnExpect, TurnMatch, TurnReply};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// Text sent back for a main-loop request that arrives after every scripted turn was used.
pub const UNEXPECTED_REQUEST_REPLY: &str = "mockdog: no scripted turn left for this request.";

/// Metadata recorded for one handled request in a [`TranscriptSummary`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[non_exhaustive]
pub struct RecordedTurn {
    /// One-based request sequence number.
    pub seq: usize,
    /// Matched scripted turn id, or `None` for side and unexpected requests.
    pub turn_id: Option<String>,
    /// True when the side-request router answered this request without consuming a turn.
    pub is_side_request: bool,
    /// Wire protocol used by the request.
    pub protocol: Protocol,
    /// Safe allowlisted facts about the request (no request text).
    pub request: RequestFacts,
    /// Expectation failure messages recorded for this request.
    pub expectation_failures: Vec<String>,
    /// HTTP status injected by `fail_once_status`, if any.
    pub injected_error_status: Option<u16>,
    /// The request arrived after every scripted turn was used.
    #[serde(default)]
    pub is_unexpected: bool,
}

/// What the transcript keeps about a request: names, counts and lengths.
///
/// No text from the request is copied here. The harness can put its own prompt in any field
/// and in any order, so the transcript lists only what mockdog picks, instead of copying the
/// body and cutting out the parts it knows about.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestFacts {
    /// Model name sent by the harness.
    pub model: String,
    /// Whether the harness asked for a streaming response.
    pub stream: bool,
    /// Tool names declared in the request.
    pub tool_names: Vec<String>,
    /// Header names only, lowercase and sorted. Values are never kept.
    pub header_names: Vec<String>,
    /// Kind and length of each part the harness added after the model's last output.
    pub new_input: Vec<InputPart>,
    /// Safe metadata for the last tool result in the request, if present.
    pub last_tool_result: Option<ToolResultFacts>,
}

/// Safe metadata for the last tool result in a request (no content text).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolResultFacts {
    /// Tool call id echoed back by the harness.
    pub tool_use_id: Option<String>,
    /// Whether the harness marked the tool result as an error.
    pub is_error: bool,
    /// Character count of the tool result text.
    pub chars: usize,
}

impl RequestFacts {
    fn new(req: &NormalizedRequest, headers: &BTreeMap<String, String>) -> Self {
        let mut header_names: Vec<String> =
            headers.keys().map(|k| k.to_ascii_lowercase()).collect();
        header_names.sort();
        header_names.dedup();
        Self {
            model: req.model.clone(),
            stream: req.stream,
            tool_names: req.tool_names.clone(),
            header_names,
            new_input: req.new_input_parts.clone(),
            last_tool_result: req.last_tool_result.as_ref().map(|tr| ToolResultFacts {
                tool_use_id: tr.tool_use_id.clone(),
                is_error: tr.is_error,
                chars: tr.content.chars().count(),
            }),
        }
    }
}

/// Aggregate transcript returned by [`ScenarioEngine::summary`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[non_exhaustive]
pub struct TranscriptSummary {
    /// Optional name from the scenario file.
    pub scenario_name: Option<String>,
    /// Total number of turns defined in the scenario.
    pub total_turns_defined: usize,
    /// Number of scripted turns consumed so far.
    pub main_turns_consumed: usize,
    /// Number of background side requests answered without consuming a turn.
    pub side_requests_handled: usize,
    /// Number of requests that arrived with no unused matching turn left.
    pub unexpected_requests: usize,
    /// True when every recorded turn passed all expectations and no unexpected request arrived.
    pub all_expectations_passed: bool,
    /// Ordered list of recorded requests.
    pub records: Vec<RecordedTurn>,
}

impl TranscriptSummary {
    /// Every reason why the scenario fails so far.
    ///
    /// An empty list means that the CLI used every turn, sent no extra request and passed
    /// every check. `GET /__mockdog/verify` and `mockdog run` report this list.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.main_turns_consumed != self.total_turns_defined {
            problems.push(format!(
                "expected {} main turn(s) to be consumed, got {}",
                self.total_turns_defined, self.main_turns_consumed
            ));
        }
        for rec in &self.records {
            for failure in &rec.expectation_failures {
                problems.push(match &rec.turn_id {
                    Some(id) => format!("turn {id:?} (seq {}): {failure}", rec.seq),
                    None => format!("seq {}: {failure}", rec.seq),
                });
            }
        }
        problems
    }
}

/// Result returned by [`ScenarioEngine::handle_request`].
#[derive(Debug)]
#[non_exhaustive]
pub struct EngineOutcome {
    /// Wire response to send back to the harness.
    pub wire: WireResponse,
    /// Matched scripted turn id, or `None` for side and unexpected requests.
    pub turn_id: Option<String>,
    /// True when the side-request router answered this request.
    pub is_side_request: bool,
    /// True when no unused scripted turn matched this request.
    pub is_unexpected: bool,
    /// Expectation failure messages produced for this request.
    pub expectation_failures: Vec<String>,
}

/// Stateful, I/O-free playback engine for a single [`Scenario`].
pub struct ScenarioEngine {
    scenario: Scenario,
    /// Which scripted turns a request has used.
    consumed: Vec<bool>,
    seq: usize,
    side_requests_handled: usize,
    unexpected_requests: usize,
    fired_fail_once: HashSet<usize>,
    records: Vec<RecordedTurn>,
}

impl ScenarioEngine {
    /// Creates a new engine positioned before the first turn of `scenario`.
    pub fn new(scenario: Scenario) -> Self {
        let consumed = vec![false; scenario.turns.len()];
        Self {
            consumed,
            scenario,
            seq: 0,
            side_requests_handled: 0,
            unexpected_requests: 0,
            fired_fail_once: HashSet::new(),
            records: Vec::new(),
        }
    }

    /// Processes one incoming model request and returns the encoded wire response.
    pub fn handle_request(
        &mut self,
        protocol: Protocol,
        raw_headers: &BTreeMap<String, String>,
        raw_body: &Value,
    ) -> EngineOutcome {
        self.seq += 1;
        let normalized = normalize_request(protocol, raw_body);
        let request = RequestFacts::new(&normalized, raw_headers);

        // Side requests: a background call without tools (for example a session title or a
        // classifier) gets the side reply and takes no main turn. This needs a side reply and
        // at least one turn with tool calls in the scenario.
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
                request,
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
        let Some(turn_idx) = self.select_turn(&normalized) else {
            self.unexpected_requests += 1;
            let used = self.consumed.iter().filter(|c| **c).count();
            let failure = format!(
                "unexpected request: no unused turn takes it ({used} of {} scripted turn(s) used)",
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
                request,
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
        };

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
                request,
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

        self.consumed[turn_idx] = true;
        let chaos = turn.chaos.unwrap_or_default();
        let wire = encode_reply(&normalized, &turn.reply, self.seq, chaos);

        self.records.push(RecordedTurn {
            seq: self.seq,
            turn_id: Some(turn.id.clone()),
            is_side_request: false,
            protocol,
            request,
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

    /// Returns the current transcript summary without request text.
    pub fn summary(&self) -> TranscriptSummary {
        let all_expectations_passed = self
            .records
            .iter()
            .all(|r| r.expectation_failures.is_empty());
        TranscriptSummary {
            scenario_name: self.scenario.name.clone(),
            total_turns_defined: self.scenario.turns.len(),
            main_turns_consumed: self.consumed.iter().filter(|c| **c).count(),
            side_requests_handled: self.side_requests_handled,
            unexpected_requests: self.unexpected_requests,
            all_expectations_passed,
            records: self.records.clone(),
        }
    }

    /// The first unused `when` turn that matches the request, else the first unused turn
    /// without `when`.
    fn select_turn(&self, req: &NormalizedRequest) -> Option<usize> {
        let unused = |idx: &usize| !self.consumed[*idx];
        let turns = &self.scenario.turns;
        (0..turns.len())
            .filter(unused)
            .find(|idx| {
                turns[*idx]
                    .when
                    .as_ref()
                    .is_some_and(|w| when_matches(w, req))
            })
            .or_else(|| {
                (0..turns.len())
                    .filter(unused)
                    .find(|idx| turns[*idx].when.is_none())
            })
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
                "expected user prompt to contain '{needle}', got {}",
                describe_text(req.last_user_text.as_deref(), "no user text")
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
                "expected last tool_result to contain '{needle}', got {}",
                describe_text(
                    req.last_tool_result.as_ref().map(|tr| tr.content.as_str()),
                    "no tool_result"
                )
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
        failures.push(format!(
            "expected new input since the last model output to contain '{needle}', got {}",
            describe_input_parts(&req.new_input_parts)
        ));
    }

    if let Some(needle) = &expect.new_input_not_contains
        && req.new_input_text.contains(needle.as_str())
    {
        failures.push(format!(
            "expected new input since the last model output not to contain '{needle}', got {}",
            describe_input_parts(&req.new_input_parts)
        ));
    }

    failures
}

fn when_matches(when: &TurnMatch, req: &NormalizedRequest) -> bool {
    when.first_user_contains.as_deref().is_none_or(|needle| {
        req.first_user_text
            .as_deref()
            .is_some_and(|text| text.contains(needle))
    })
}

/// Failure messages never quote request text, only its length.
fn describe_text(text: Option<&str>, missing: &str) -> String {
    match text {
        Some(t) => format!("{} chars", t.chars().count()),
        None => missing.to_string(),
    }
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
        let mut engine = ScenarioEngine::new(scenario);
        let headers = BTreeMap::new();

        // Background request without tools (for example a session title)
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
        let mut engine = ScenarioEngine::new(scenario);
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

    /// `GET /__mockdog/transcript` is an API for other languages (the npm package generates
    /// TypeScript types from this schema). Regenerate it with
    /// `MOCKDOG_WRITE_SCHEMA=1 cargo test -p mockdog-core transcript_schema_is_current`.
    #[test]
    fn transcript_schema_is_current() {
        let schema = schemars::schema_for!(TranscriptSummary);
        let rendered = format!(
            "{}\n",
            serde_json::to_string_pretty(&schema).expect("serialize JSON schema")
        );
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/transcript.schema.json");
        if std::env::var_os("MOCKDOG_WRITE_SCHEMA").is_some() {
            std::fs::write(&path, &rendered).expect("write transcript JSON schema");
            return;
        }
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            current, rendered,
            "transcript JSON schema is out of date; run `MOCKDOG_WRITE_SCHEMA=1 cargo test -p mockdog-core transcript_schema_is_current`"
        );
    }

    /// `problems()` is what `verify` reports: unused turns, failed checks and extra requests.
    #[test]
    fn problems_list_unused_turns_failed_checks_and_extra_requests() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "greet"
[turns.expect]
user_prompt_contains = "hello"
[turns.reply]
text = "Hi."

[[turns]]
id = "bye"
[turns.reply]
text = "Bye."
"#;
        let mut engine = ScenarioEngine::new(parse_scenario(raw, ScenarioFormat::Toml).unwrap());
        assert_eq!(
            engine.summary().problems(),
            ["expected 2 main turn(s) to be consumed, got 0"]
        );

        let headers = BTreeMap::new();
        let req = json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "wrong" }]
        });
        for _ in 0..3 {
            engine.handle_request(Protocol::AnthropicMessages, &headers, &req);
        }
        assert_eq!(
            engine.summary().problems(),
            [
                "turn \"greet\" (seq 1): expected user prompt to contain 'hello', got 5 chars",
                "seq 3: unexpected request: no unused turn takes it (2 of 2 scripted turn(s) used)",
            ]
        );
    }

    #[test]
    fn problems_are_empty_when_the_scenario_passes() {
        let raw = "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n";
        let mut engine = ScenarioEngine::new(parse_scenario(raw, ScenarioFormat::Toml).unwrap());
        let req = json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] });
        engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert!(engine.summary().problems().is_empty());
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
        let mut engine = ScenarioEngine::new(scenario);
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
        let mut engine = ScenarioEngine::new(scenario);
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
                "expected new input since the last model output to contain 'never sent', \
                 got user 26 chars"
                    .to_string(),
                "expected new input since the last model output not to contain 'STOP-1', \
                 got user 26 chars"
                    .to_string(),
            ]
        );
    }

    #[test]
    fn expectations_see_text_that_the_transcript_never_keeps() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "only"
[turns.expect]
user_prompt_contains = "STOP-1"
[turns.reply]
text = "ok"
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let req = json!({
            "model": "m",
            "messages": [{ "role": "user", "content": [
                { "type": "text", "text": "<system-reminder>Stop hook feedback: STOP-1</system-reminder>" },
                { "type": "text", "text": "go on" }
            ]}]
        });

        let out = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert!(
            out.expectation_failures.is_empty(),
            "{:?}",
            out.expectation_failures
        );
        let transcript = serde_json::to_string(&engine.summary()).unwrap();
        assert!(!transcript.contains("STOP-1"), "{transcript}");
        assert!(!transcript.contains("go on"), "{transcript}");
    }

    /// Every string in these requests contains `SECRET`, in known fields and in fields no
    /// protocol has today. The transcript, including failure messages, must not contain it on
    /// any path: side request, injected error, scripted turn with failing checks, unexpected.
    #[test]
    fn transcript_never_contains_request_text_on_any_path() {
        let raw = r#"
spec_version = 1
[side_requests]
reply_when_no_tools = "side"
[[turns]]
id = "t1"
[turns.chaos]
fail_once_status = 529
[turns.expect]
user_prompt_contains = "absent-1"
last_tool_result_contains = "absent-2"
new_input_contains = "absent-3"
new_input_not_contains = "output"
[[turns.reply.tool_calls]]
id = "toolu_1"
name = "Bash"
"#;
        let schema = json!({ "type": "object", "properties": {
            "cmd": { "type": "string", "description": "SECRET schema" }
        }});
        let bodies = [
            (
                Protocol::AnthropicMessages,
                json!({
                    "model": "m",
                    "system": [{ "type": "text", "text": "SECRET system" }],
                    "tools": [{ "name": "Bash", "description": "SECRET tool", "input_schema": schema }],
                    "metadata": { "user_id": "SECRET metadata" },
                    "future_field": { "deep": [{ "text": "SECRET future" }] },
                    "messages": [
                        { "role": "user", "content": [
                            { "type": "text", "text": "<system-reminder>SECRET reminder</system-reminder>" }
                        ]},
                        { "role": "assistant", "content": [
                            { "type": "text", "text": "SECRET assistant" },
                            { "type": "tool_use", "id": "toolu_1", "name": "Bash",
                              "input": { "cmd": "SECRET input" } }
                        ]},
                        { "role": "user", "content": [
                            { "type": "tool_result", "tool_use_id": "toolu_1",
                              "content": "SECRET output" },
                            { "type": "text", "text": "SECRET user" },
                            { "type": "future_block", "payload": "SECRET block" }
                        ]},
                        { "role": "system", "content": "SECRET hook context" }
                    ]
                }),
            ),
            (
                Protocol::OpenAiResponses,
                json!({
                    "model": "m",
                    "instructions": "SECRET instructions",
                    "tools": [{ "type": "function", "name": "Bash", "description": "SECRET tool",
                                "parameters": schema }],
                    "prompt_cache_key": "SECRET cache",
                    "future_field": ["SECRET future"],
                    "input": [
                        { "type": "message", "role": "developer",
                          "content": [{ "type": "input_text", "text": "SECRET developer" }] },
                        { "type": "message", "role": "user",
                          "content": [{ "type": "input_text", "text": "SECRET user" }] },
                        { "type": "reasoning", "encrypted_content": "SECRET reasoning" },
                        { "type": "function_call", "name": "Bash", "call_id": "call_1",
                          "arguments": "{\"cmd\":\"SECRET args\"}" },
                        { "type": "message", "role": "developer",
                          "content": [{ "type": "input_text", "text": "SECRET hook context" }] },
                        { "type": "function_call_output", "call_id": "call_1",
                          "output": "SECRET output" }
                    ]
                }),
            ),
            (
                Protocol::OpenAiChat,
                json!({
                    "model": "m",
                    "tools": [{ "type": "function", "function": {
                        "name": "Bash", "description": "SECRET tool", "parameters": schema
                    }}],
                    "future_field": "SECRET future",
                    "messages": [
                        { "role": "system", "content": "SECRET system" },
                        { "role": "user", "content": "SECRET user" },
                        { "role": "assistant", "content": "SECRET assistant", "tool_calls": [{
                            "id": "call_1", "type": "function",
                            "function": { "name": "Bash", "arguments": "SECRET args" }
                        }]},
                        { "role": "tool", "tool_call_id": "call_1", "content": "SECRET output" },
                        { "role": "developer", "content": "SECRET hook context" }
                    ]
                }),
            ),
        ];
        let bodies = bodies.into_iter().chain([(
            Protocol::GeminiGenerateContent,
            json!({
                "model": "m",
                "systemInstruction": { "parts": [{ "text": "SECRET system" }] },
                "tools": [{ "functionDeclarations": [
                    { "name": "Bash", "description": "SECRET tool", "parameters": schema }
                ]}],
                "generationConfig": { "responseSchema": { "description": "SECRET config" } },
                "future_field": "SECRET future",
                "contents": [
                    { "role": "user", "parts": [{ "text": "SECRET user" }] },
                    { "role": "model", "parts": [
                        { "text": "SECRET model" },
                        { "functionCall": { "id": "call_1", "name": "Bash",
                                            "args": { "cmd": "SECRET args" } },
                          "thoughtSignature": "SECRET signature" }
                    ]},
                    { "role": "user", "parts": [
                        { "functionResponse": { "id": "call_1", "name": "Bash",
                                                "response": { "output": "SECRET output" } } },
                        { "text": "SECRET hook context" },
                        { "futurePart": "SECRET part" }
                    ]}
                ]
            }),
        )]);
        let headers = BTreeMap::from([
            ("x-api-key".to_string(), "SECRET key".to_string()),
            ("user-agent".to_string(), "SECRET agent".to_string()),
        ]);

        for (protocol, body) in bodies {
            let mut side = body.clone();
            side.as_object_mut().unwrap().remove("tools");

            let mut engine =
                ScenarioEngine::new(parse_scenario(raw, ScenarioFormat::Toml).unwrap());
            engine.handle_request(protocol, &headers, &side);
            engine.handle_request(protocol, &headers, &body);
            let scripted = engine.handle_request(protocol, &headers, &body);
            engine.handle_request(protocol, &headers, &body);

            assert_eq!(scripted.expectation_failures.len(), 4, "{protocol:?}");
            let summary = engine.summary();
            let paths: Vec<_> = summary
                .records
                .iter()
                .map(|r| (r.is_side_request, r.injected_error_status, r.is_unexpected))
                .collect();
            assert_eq!(
                paths,
                [
                    (true, None, false),
                    (false, Some(529), false),
                    (false, None, false),
                    (false, None, true),
                ],
                "{protocol:?}"
            );
            assert_eq!(summary.records[2].request.tool_names, ["Bash"]);
            assert_eq!(
                summary.records[2].request.header_names,
                ["user-agent", "x-api-key"]
            );

            let transcript = serde_json::to_string(&summary).unwrap();
            assert!(
                !transcript.contains("SECRET"),
                "{protocol:?} transcript leaks request text: {transcript}"
            );
        }
    }

    /// A subagent's requests start with the prompt the main agent gave it. Turns with
    /// `when.first_user_contains` take those requests, wherever they arrive. The other turns
    /// keep their order for the main conversation.
    #[test]
    fn turns_with_when_take_matching_requests_out_of_order() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "main-delegates"
[[turns.reply.tool_calls]]
id = "toolu_task"
name = "Task"
input = { prompt = "SUBTASK-1: count files" }

[[turns]]
id = "sub-answers"
[turns.when]
first_user_contains = "SUBTASK-1"
[turns.reply]
text = "There are 3 files."

[[turns]]
id = "main-finishes"
[turns.expect]
last_tool_result_contains = "3 files"
[turns.reply]
text = "Done."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let headers = BTreeMap::new();
        let tools = json!([{ "name": "Task", "input_schema": {} }]);
        let main_first = json!({ "model": "m", "tools": tools,
            "messages": [{ "role": "user", "content": "do the task" }] });
        let sub = json!({ "model": "m", "tools": tools,
            "messages": [{ "role": "user", "content": "SUBTASK-1: count files" }] });
        let main_second = json!({ "model": "m", "tools": tools, "messages": [
            { "role": "user", "content": "do the task" },
            { "role": "assistant", "content": [
                { "type": "tool_use", "id": "toolu_task", "name": "Task", "input": {} }
            ]},
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "toolu_task", "content": "There are 3 files." }
            ]}
        ]});

        let out1 = engine.handle_request(Protocol::AnthropicMessages, &headers, &main_first);
        assert_eq!(out1.turn_id.as_deref(), Some("main-delegates"));
        let out2 = engine.handle_request(Protocol::AnthropicMessages, &headers, &sub);
        assert_eq!(out2.turn_id.as_deref(), Some("sub-answers"));
        let out3 = engine.handle_request(Protocol::AnthropicMessages, &headers, &main_second);
        assert_eq!(out3.turn_id.as_deref(), Some("main-finishes"));
        assert!(
            out3.expectation_failures.is_empty(),
            "{:?}",
            out3.expectation_failures
        );

        let summary = engine.summary();
        assert_eq!(summary.main_turns_consumed, 3);
        assert_eq!(summary.unexpected_requests, 0);
    }

    /// A main request never takes a `when` turn, even when that turn comes first in the file.
    #[test]
    fn requests_that_match_no_when_turn_skip_it() {
        let raw = r#"
spec_version = 1
[[turns]]
id = "sub"
[turns.when]
first_user_contains = "SUBTASK-1"
[turns.reply]
text = "sub"

[[turns]]
id = "main"
[turns.reply]
text = "main"
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let req = json!({ "model": "m", "messages": [{ "role": "user", "content": "hello" }] });
        let out = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert_eq!(out.turn_id.as_deref(), Some("main"));
        let again = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert!(
            again.is_unexpected,
            "the `when` turn must not take a main request"
        );
    }

    #[test]
    fn side_request_router_handles_toolless_calls_in_every_protocol() {
        let raw = r#"
spec_version = 1

[side_requests]
reply_when_no_tools = "side-ok"

[[turns]]
id = "t1"
[[turns.reply.tool_calls]]
id = "call_1"
name = "Bash"
input = { command = "echo hi" }
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let headers = BTreeMap::new();

        let cases = [
            (
                Protocol::AnthropicMessages,
                json!({ "model": "m", "messages": [{ "role": "user", "content": "title?" }] }),
            ),
            (
                Protocol::OpenAiResponses,
                json!({ "model": "m", "tools": [], "input": [{ "role": "user", "content": "title?" }] }),
            ),
            (
                Protocol::OpenAiChat,
                json!({ "model": "m", "messages": [{ "role": "user", "content": "title?" }] }),
            ),
            (
                Protocol::GeminiGenerateContent,
                json!({ "model": "m", "contents": [{ "role": "user", "parts": [{ "text": "classify" }] }] }),
            ),
        ];

        for (protocol, body) in cases {
            let out = engine.handle_request(protocol, &headers, &body);
            assert!(
                out.is_side_request,
                "expected side request for {protocol:?}"
            );
            assert_eq!(out.turn_id, None);
            assert!(!out.is_unexpected);
        }

        let summary = engine.summary();
        assert_eq!(summary.side_requests_handled, 4);
        assert_eq!(summary.main_turns_consumed, 0);
        assert_eq!(summary.unexpected_requests, 0);
    }

    #[test]
    fn side_request_router_keeps_toolless_requests_in_text_only_scenarios() {
        let raw = r#"
spec_version = 1

[[turns]]
id = "only-text"
[turns.reply]
text = "Hello."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let req = json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] });
        let out = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert!(!out.is_side_request);
        assert_eq!(out.turn_id.as_deref(), Some("only-text"));
        assert_eq!(engine.summary().main_turns_consumed, 1);
    }

    #[test]
    fn side_request_router_can_be_disabled_via_null_reply() {
        let raw = r#"{
            "spec_version": 1,
            "side_requests": { "reply_when_no_tools": null },
            "turns": [{
                "id": "t1",
                "reply": { "tool_calls": [{ "id": "c1", "name": "Bash", "input": {} }] }
            }]
        }"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Json).unwrap();
        let mut engine = ScenarioEngine::new(scenario);
        let req = json!({ "model": "m", "messages": [{ "role": "user", "content": "hi" }] });
        let out = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &req);
        assert!(!out.is_side_request);
        assert_eq!(out.turn_id.as_deref(), Some("t1"));
        assert_eq!(engine.summary().side_requests_handled, 0);
        assert_eq!(engine.summary().main_turns_consumed, 1);
    }
}
