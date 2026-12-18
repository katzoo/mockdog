# mockdog-core

I/O-free scenario engine and wire protocol codecs for [`mockdog`](https://github.com/katzoo/mockdog).

`mockdog-core` has no network, filesystem or async runtime dependencies and compiles for `wasm32-unknown-unknown`. It parses and validates TOML or JSON scenarios, matches incoming requests across Anthropic Messages, OpenAI Responses, OpenAI Chat Completions and the Gemini API, evaluates turn expectations in memory and encodes JSON or SSE responses.

Transcripts keep only `RequestFacts` (model, stream flag, tool names, header names, input part kinds and lengths). Request text never enters `TranscriptSummary` or error messages.

## Quick example

```rust
use mockdog_core::{
    Protocol, ScenarioEngine, ScenarioFormat, WireResponse, parse_scenario,
};
use serde_json::json;
use std::collections::BTreeMap;

let toml = r#"
spec_version = 1
name = "smoke"

[[turns]]
id = "reply"
[turns.expect]
user_prompt_contains = "hello"
[turns.reply]
text = "Hi from mockdog."
"#;

// `parse_scenario` also validates the scenario.
let scenario = parse_scenario(toml, ScenarioFormat::Toml)?;

let mut engine = ScenarioEngine::new(scenario);
let request = json!({
    "model": "mock-model",
    "stream": false,
    "messages": [{ "role": "user", "content": "hello there" }]
});
let outcome = engine.handle_request(Protocol::AnthropicMessages, &BTreeMap::new(), &request);

assert!(outcome.expectation_failures.is_empty());
assert!(matches!(outcome.wire, WireResponse::Json { status: 200, .. }));
assert_eq!(engine.summary().main_turns_consumed, 1);
assert!(engine.summary().problems().is_empty());
```

## JSON Schemas

The generated JSON Schemas live in `schema/`: `scenario.v1.schema.json` for scenarios with `spec_version = 1` and `transcript.schema.json` for the transcript that `/__mockdog/transcript` returns.

## License

MIT
