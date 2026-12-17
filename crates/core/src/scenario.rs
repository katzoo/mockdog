use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use thiserror::Error;

pub const SUPPORTED_SPEC_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioFormat {
    Toml,
    Json,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub spec_version: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub side_requests: SideRequestPolicy,
    pub turns: Vec<Turn>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SideRequestPolicy {
    /// Reply returned to background requests without tools (e.g. session title / classifier calls)
    /// without advancing the main scripted turn counter.
    #[serde(default = "default_side_reply")]
    pub reply_when_no_tools: Option<String>,
}

impl Default for SideRequestPolicy {
    fn default() -> Self {
        Self {
            reply_when_no_tools: default_side_reply(),
        }
    }
}

fn default_side_reply() -> Option<String> {
    Some("ok".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub id: String,
    /// Which requests this turn takes. Without it, the turn takes the next request that no
    /// `when` turn takes, in scenario order.
    #[serde(default)]
    pub when: Option<TurnMatch>,
    #[serde(default)]
    pub expect: Option<TurnExpect>,
    pub reply: TurnReply,
    #[serde(default)]
    pub chaos: Option<ChaosConfig>,
}

/// Request features a `when` turn waits for.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct TurnMatch {
    /// The first user message of the conversation contains this text. A subagent's
    /// conversation starts with the prompt the main agent wrote for it.
    #[serde(default)]
    pub first_user_contains: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TurnExpect {
    #[serde(default)]
    pub user_prompt_contains: Option<String>,
    #[serde(default)]
    pub last_tool_result_contains: Option<String>,
    #[serde(default)]
    pub last_tool_result_is_error: Option<bool>,
    #[serde(default)]
    pub last_tool_use_id: Option<String>,
    /// Everything the harness appended since the model's last output (tool results, user
    /// text, `system` / `developer` messages) must contain this text. Use it to check that
    /// hook output (`additionalContext`, Stop hook feedback) reached the model.
    #[serde(default)]
    pub new_input_contains: Option<String>,
    /// Opposite of `new_input_contains`: use it to check that a hook stayed silent.
    #[serde(default)]
    pub new_input_not_contains: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TurnReply {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    #[serde(default = "default_tool_input")]
    pub input: Value,
}

fn default_tool_input() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChaosConfig {
    #[serde(default)]
    pub ttft_ms: u64,
    #[serde(default)]
    pub chunk_delay_ms: u64,
    #[serde(default)]
    pub fail_once_status: Option<u16>,
    #[serde(default)]
    pub retry_after_secs: Option<u64>,
    #[serde(default)]
    pub drop_after_chunks: Option<usize>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseScenarioError {
    #[error("failed to parse TOML scenario: {0}")]
    Toml(String),
    #[error("failed to parse JSON scenario: {0}")]
    Json(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("unsupported spec_version {0} (expected {SUPPORTED_SPEC_VERSION})")]
    UnsupportedSpecVersion(u32),
    #[error("scenario must define at least one turn")]
    EmptyTurns,
    #[error("turn at index {0} has an empty id")]
    EmptyTurnId(usize),
    #[error("duplicate turn id '{0}'")]
    DuplicateTurnId(String),
    #[error("turn '{0}' reply must contain non-empty text or at least one tool call")]
    EmptyReply(String),
    #[error("turn '{0}' has a `when` table without a non-empty condition")]
    EmptyWhen(String),
    #[error("turn '{0}' has a tool call with empty id or name")]
    InvalidToolCall(String),
    #[error("turn '{0}' has duplicate tool call id '{1}'")]
    DuplicateToolCallId(String, String),
    #[error("turn '{0}' has invalid fail_once_status {1} (expected 400..=599)")]
    InvalidChaosStatus(String, u16),
}

pub fn parse_scenario(input: &str, format: ScenarioFormat) -> Result<Scenario, ParseScenarioError> {
    match format {
        ScenarioFormat::Toml => {
            toml::from_str(input).map_err(|e| ParseScenarioError::Toml(e.to_string()))
        }
        ScenarioFormat::Json => {
            serde_json::from_str(input).map_err(|e| ParseScenarioError::Json(e.to_string()))
        }
    }
}

pub fn validate_scenario(scenario: &Scenario) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();

    if scenario.spec_version != SUPPORTED_SPEC_VERSION {
        errors.push(ValidationError::UnsupportedSpecVersion(
            scenario.spec_version,
        ));
    }

    if scenario.turns.is_empty() {
        errors.push(ValidationError::EmptyTurns);
    }

    let mut seen_turn_ids = HashSet::new();
    for (idx, turn) in scenario.turns.iter().enumerate() {
        if turn.id.trim().is_empty() {
            errors.push(ValidationError::EmptyTurnId(idx));
        } else if !seen_turn_ids.insert(turn.id.as_str()) {
            errors.push(ValidationError::DuplicateTurnId(turn.id.clone()));
        }

        if turn.reply.text.is_empty() && turn.reply.tool_calls.is_empty() {
            errors.push(ValidationError::EmptyReply(turn.id.clone()));
        }
        if let Some(when) = &turn.when
            && when
                .first_user_contains
                .as_deref()
                .is_none_or(str::is_empty)
        {
            errors.push(ValidationError::EmptyWhen(turn.id.clone()));
        }

        let mut seen_tool_ids = HashSet::new();
        for call in &turn.reply.tool_calls {
            if call.id.trim().is_empty() || call.name.trim().is_empty() {
                errors.push(ValidationError::InvalidToolCall(turn.id.clone()));
            } else if !seen_tool_ids.insert(call.id.as_str()) {
                errors.push(ValidationError::DuplicateToolCallId(
                    turn.id.clone(),
                    call.id.clone(),
                ));
            }
        }

        if let Some(chaos) = &turn.chaos
            && let Some(status) = chaos.fail_once_status
            && !(400..=599).contains(&status)
        {
            errors.push(ValidationError::InvalidChaosStatus(turn.id.clone(), status));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_toml_scenario() {
        let raw = r#"
spec_version = 1
name = "smoke"

[[turns]]
id = "t1"

[[turns.reply.tool_calls]]
id = "toolu_1"
name = "Edit"

[turns.reply.tool_calls.input]
file_path = "src/app.ts"

[[turns]]
id = "t2"

[turns.reply]
text = "Done."
"#;
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).expect("valid toml");
        assert!(validate_scenario(&scenario).is_ok());
        assert_eq!(scenario.turns.len(), 2);
        assert_eq!(
            scenario.side_requests.reply_when_no_tools.as_deref(),
            Some("ok")
        );
    }

    #[test]
    fn rejects_invalid_scenario() {
        let scenario = Scenario {
            spec_version: 2,
            name: None,
            side_requests: SideRequestPolicy::default(),
            turns: vec![Turn {
                when: None,
                id: "dup".into(),
                expect: None,
                reply: TurnReply::default(),
                chaos: Some(ChaosConfig {
                    fail_once_status: Some(200),
                    ..Default::default()
                }),
            }],
        };

        let errs = validate_scenario(&scenario).expect_err("must fail");
        assert!(errs.contains(&ValidationError::UnsupportedSpecVersion(2)));
        assert!(errs.contains(&ValidationError::EmptyReply("dup".into())));
        assert!(errs.contains(&ValidationError::InvalidChaosStatus("dup".into(), 200)));
    }

    /// A typo in a field name must fail. Ignoring it would drop the check and pass the test.
    #[test]
    fn unknown_fields_are_rejected_at_every_level() {
        let cases = [
            ("spec_version = 1\nnmae = \"x\"\n", "nmae"),
            (
                "spec_version = 1\n[side_requests]\nreply_when_no_tool = \"ok\"\n",
                "reply_when_no_tool",
            ),
            (
                "spec_version = 1\n[[turns]]\nid = \"t1\"\nreplay = 1\n[turns.reply]\ntext = \"ok\"\n",
                "replay",
            ),
            (
                "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.expect]\nnew_input_contian = \"x\"\n[turns.reply]\ntext = \"ok\"\n",
                "new_input_contian",
            ),
            (
                "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntxt = \"ok\"\n",
                "txt",
            ),
            (
                "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n[[turns.reply.tool_calls]]\nid = \"c\"\nname = \"Bash\"\nimput = {}\n",
                "imput",
            ),
            (
                "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n[turns.chaos]\nfail_once = 500\n",
                "fail_once",
            ),
        ];
        for (raw, field) in cases {
            let err = parse_scenario(raw, ScenarioFormat::Toml)
                .expect_err(&format!("typo `{field}` must be rejected"))
                .to_string();
            assert!(err.contains(field), "error for `{field}`: {err}");
        }
    }

    #[test]
    fn when_without_a_condition_is_invalid() {
        let raw = "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.when]\n[turns.reply]\ntext = \"ok\"\n";
        let scenario = parse_scenario(raw, ScenarioFormat::Toml).unwrap();
        let errs = validate_scenario(&scenario).unwrap_err();
        assert!(errs.contains(&ValidationError::EmptyWhen("t1".into())));
    }
}
