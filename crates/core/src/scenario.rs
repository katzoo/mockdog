use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use thiserror::Error;

/// Latest scenario schema version supported by this crate.
pub const SUPPORTED_SPEC_VERSION: u32 = 1;

/// Input file format accepted by [`parse_scenario`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScenarioFormat {
    /// TOML scenario file.
    Toml,
    /// JSON scenario file.
    Json,
}

/// Scripted multi-turn conversation played back by `ScenarioEngine`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Scenario {
    /// Schema version. Must be `1`.
    pub spec_version: u32,
    /// Optional scenario label shown in validation output and transcripts.
    #[serde(default)]
    pub name: Option<String>,
    /// Policy for background requests sent without tool definitions.
    #[serde(default)]
    pub side_requests: SideRequestPolicy,
    /// Ordered list of scripted model turns.
    pub turns: Vec<Turn>,
}

/// How the engine handles background requests that carry no tool definitions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SideRequestPolicy {
    /// Reply returned to background requests without tools (for example session title
    /// or classifier calls) without consuming a main scripted turn.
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

/// One scripted turn in a scenario.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Turn {
    /// Unique identifier for this turn within the scenario.
    pub id: String,
    /// Request filter for out-of-order turns (such as subagent calls). Without it,
    /// the turn takes the next unmatched request in scenario order.
    #[serde(default)]
    pub when: Option<TurnMatch>,
    /// Assertions checked against the incoming request before sending the reply.
    #[serde(default)]
    pub expect: Option<TurnExpect>,
    /// Model reply returned when this turn runs.
    pub reply: TurnReply,
    /// Optional latency, error or stream drop settings for this turn.
    #[serde(default)]
    pub chaos: Option<ChaosConfig>,
}

/// Request features a `when` turn waits for.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct TurnMatch {
    /// The first user message of the conversation contains this text. A subagent's
    /// conversation starts with the prompt the main agent wrote for it.
    #[serde(default)]
    pub first_user_contains: Option<String>,
}

/// Assertions checked against the incoming request for a turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct TurnExpect {
    /// The last user message text must contain this substring.
    #[serde(default)]
    pub user_prompt_contains: Option<String>,
    /// The last tool result text must contain this substring.
    #[serde(default)]
    pub last_tool_result_contains: Option<String>,
    /// The last tool result error flag must match this boolean.
    #[serde(default)]
    pub last_tool_result_is_error: Option<bool>,
    /// The last tool result must answer this tool call id.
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

/// Assistant text and tool calls returned for a turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct TurnReply {
    /// Plain assistant text returned to the harness.
    #[serde(default)]
    pub text: String,
    /// Tool calls emitted by the scripted model.
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
}

/// One tool call emitted in a turn reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ToolCall {
    /// Tool call identifier sent to the harness and echoed back in the tool result.
    pub id: String,
    /// Tool name expected by the harness (for example `Bash` or `exec_command`).
    pub name: String,
    /// JSON object passed as tool arguments.
    #[serde(default = "default_tool_input")]
    pub input: Value,
}

fn default_tool_input() -> Value {
    Value::Object(serde_json::Map::new())
}

/// Fault injection and timing settings for a single turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ChaosConfig {
    /// Delay in milliseconds before sending the first SSE chunk.
    #[serde(default)]
    pub ttft_ms: u64,
    /// Delay in milliseconds between subsequent SSE chunks.
    #[serde(default)]
    pub chunk_delay_ms: u64,
    /// HTTP status (`400..=599`) returned on the first attempt without consuming the turn.
    #[serde(default)]
    pub fail_once_status: Option<u16>,
    /// Value for the `retry-after` header on a `fail_once_status` response.
    #[serde(default)]
    pub retry_after_secs: Option<u64>,
    /// Abort the SSE stream after sending this many frames.
    #[serde(default)]
    pub drop_after_chunks: Option<usize>,
}

/// Error returned by [`parse_scenario`].
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseScenarioError {
    /// Invalid TOML syntax or unknown field.
    #[error("failed to parse TOML scenario: {0}")]
    Toml(String),
    /// Invalid JSON syntax or unknown field.
    #[error("failed to parse JSON scenario: {0}")]
    Json(String),
    /// The scenario parsed, but [`validate_scenario`] found these errors.
    #[error("invalid scenario: {}", list_errors(.0))]
    Invalid(Vec<ValidationError>),
}

fn list_errors(errors: &[ValidationError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Static validation error found by [`validate_scenario`].
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationError {
    /// `spec_version` does not match [`SUPPORTED_SPEC_VERSION`].
    #[error("unsupported spec_version {0} (expected {SUPPORTED_SPEC_VERSION})")]
    UnsupportedSpecVersion(u32),
    /// Scenario defines zero turns.
    #[error("scenario must define at least one turn")]
    EmptyTurns,
    /// Turn at the given index has a blank `id`.
    #[error("turn at index {0} has an empty id")]
    EmptyTurnId(usize),
    /// Two turns share the same `id`.
    #[error("duplicate turn id '{0}'")]
    DuplicateTurnId(String),
    /// Turn reply has neither text nor tool calls.
    #[error("turn '{0}' reply must contain non-empty text or at least one tool call")]
    EmptyReply(String),
    /// Turn has a `when` block with no non-empty condition.
    #[error("turn '{0}' has a `when` table without a non-empty condition")]
    EmptyWhen(String),
    /// Tool call in the given turn has a blank `id` or `name`.
    #[error("turn '{0}' has a tool call with empty id or name")]
    InvalidToolCall(String),
    /// Two tool calls in the same turn share an `id`.
    #[error("turn '{0}' has duplicate tool call id '{1}'")]
    DuplicateToolCallId(String, String),
    /// `fail_once_status` is outside `400..=599`.
    #[error("turn '{0}' has invalid fail_once_status {1} (expected 400..=599)")]
    InvalidChaosStatus(String, u16),
}

/// Parses a scenario in TOML or JSON and checks it with [`validate_scenario`].
///
/// # Errors
///
/// Returns [`ParseScenarioError::Toml`] or [`ParseScenarioError::Json`] for bad syntax or an
/// unknown field. Returns [`ParseScenarioError::Invalid`] with every validation error.
pub fn parse_scenario(input: &str, format: ScenarioFormat) -> Result<Scenario, ParseScenarioError> {
    let scenario: Scenario = match format {
        ScenarioFormat::Toml => {
            toml::from_str(input).map_err(|e| ParseScenarioError::Toml(e.to_string()))?
        }
        ScenarioFormat::Json => {
            serde_json::from_str(input).map_err(|e| ParseScenarioError::Json(e.to_string()))?
        }
    };
    validate_scenario(&scenario).map_err(ParseScenarioError::Invalid)?;
    Ok(scenario)
}

/// Checks a [`Scenario`] for structural and semantic errors.
///
/// [`parse_scenario`] already calls it. Call it yourself for a scenario that you build
/// another way, for example with serde.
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
        assert_eq!(
            parse_scenario(raw, ScenarioFormat::Toml),
            Err(ParseScenarioError::Invalid(vec![
                ValidationError::EmptyWhen("t1".into())
            ]))
        );
    }

    /// A library user who calls only `parse_scenario` must not get an invalid scenario.
    #[test]
    fn parse_scenario_returns_every_validation_error() {
        let raw = "spec_version = 2\n[[turns]]\nid = \"dup\"\n[turns.reply]\ntext = \"a\"\n[[turns]]\nid = \"dup\"\n[turns.reply]\ntext = \"b\"\n";
        for (format, input) in [
            (ScenarioFormat::Toml, raw.to_string()),
            (
                ScenarioFormat::Json,
                r#"{"spec_version":2,"turns":[{"id":"dup","reply":{"text":"a"}},{"id":"dup","reply":{"text":"b"}}]}"#.to_string(),
            ),
        ] {
            let err = parse_scenario(&input, format).expect_err("invalid scenario must fail");
            assert_eq!(
                err,
                ParseScenarioError::Invalid(vec![
                    ValidationError::UnsupportedSpecVersion(2),
                    ValidationError::DuplicateTurnId("dup".into()),
                ]),
                "{format:?}"
            );
            assert_eq!(
                err.to_string(),
                "invalid scenario: unsupported spec_version 2 (expected 1); duplicate turn id 'dup'"
            );
        }
    }

    #[test]
    fn scenario_schema_is_current() {
        let schema = schemars::schema_for!(Scenario);
        let rendered = format!(
            "{}\n",
            serde_json::to_string_pretty(&schema).expect("serialize JSON schema")
        );
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/scenario.v1.schema.json");
        if std::env::var_os("MOCKDOG_WRITE_SCHEMA").is_some() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create schema dir");
            }
            std::fs::write(&path, &rendered).expect("write scenario JSON schema");
            return;
        }
        let current = std::fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!(
                "missing {} ({err}); run `MOCKDOG_WRITE_SCHEMA=1 cargo test -p mockdog-core scenario_schema_is_current`",
                path.display()
            )
        });
        assert_eq!(
            current, rendered,
            "scenario JSON schema is out of date; run `MOCKDOG_WRITE_SCHEMA=1 cargo test -p mockdog-core scenario_schema_is_current`"
        );
    }
}
