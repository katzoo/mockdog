//! I/O-free scenario engine and wire protocol codecs for `mockdog`.
//!
//! `mockdog-core` parses and validates scripted LLM scenarios, matches incoming
//! requests across Anthropic Messages, OpenAI Responses, OpenAI Chat Completions
//! and the Gemini API, checks expectations in memory and encodes JSON or SSE replies.
//! Transcripts keep only [`RequestFacts`] (names, counts and lengths), never request text.
//!
//! # Example
//!
//! ```
//! use mockdog_core::{
//!     Protocol, ScenarioEngine, ScenarioFormat, WireResponse, parse_scenario,
//! };
//! use serde_json::json;
//! use std::collections::BTreeMap;
//!
//! let toml = r#"
//! spec_version = 1
//! name = "smoke"
//!
//! [[turns]]
//! id = "reply"
//! [turns.expect]
//! user_prompt_contains = "hello"
//! [turns.reply]
//! text = "Hi from mockdog."
//! "#;
//!
//! // `parse_scenario` also validates the scenario.
//! let scenario = parse_scenario(toml, ScenarioFormat::Toml)?;
//!
//! let mut engine = ScenarioEngine::new(scenario);
//! let request = json!({
//!     "model": "mock-model",
//!     "stream": false,
//!     "messages": [{ "role": "user", "content": "hello there" }]
//! });
//! let outcome = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &request);
//!
//! assert!(outcome.expectation_failures.is_empty());
//! assert!(matches!(outcome.wire, WireResponse::Json { status: 200, .. }));
//! assert_eq!(engine.summary().main_turns_consumed, 1);
//! assert!(engine.summary().problems().is_empty());
//! # Ok::<(), mockdog_core::ParseScenarioError>(())
//! ```

#![warn(missing_docs)]
#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

mod engine;
mod protocol;
mod scenario;

pub use engine::{
    EngineOutcome, RecordedTurn, RequestFacts, ScenarioEngine, ToolResultFacts, TranscriptSummary,
    UNEXPECTED_REQUEST_REPLY,
};
pub use protocol::{InputKind, InputPart, Protocol, SseFrame, WireResponse};
pub use scenario::{
    ChaosConfig, ParseScenarioError, SUPPORTED_SPEC_VERSION, Scenario, ScenarioFormat,
    SideRequestPolicy, ToolCall, Turn, TurnExpect, TurnMatch, TurnReply, ValidationError,
    parse_scenario, validate_scenario,
};
