use mockdog::server::{spawn, start_server};
use mockdog_core::{ScenarioFormat, TranscriptSummary, parse_scenario};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

#[tokio::test]
async fn anthropic_sse_tool_use_and_transcript_without_request_text() {
    let raw = include_str!("../../../examples/anthropic-edit-block.toml");
    let scenario = parse_scenario(raw, ScenarioFormat::Toml).expect("valid scenario");
    let handle = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start server");

    let client = reqwest::Client::new();
    let base = handle.base_url();

    // 1. Helper endpoint count_tokens works without a scripted turn
    let count_resp: serde_json::Value = client
        .post(format!("{base}/v1/messages/count_tokens"))
        .json(&json!({ "model": "claude-sonnet-4-6", "messages": [] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(count_resp["input_tokens"], 128);

    // 2. Background side-request without tools does NOT consume Turn 1
    let side_resp: serde_json::Value = client
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "sk-ant-real-secret")
        .json(&json!({
            "model": "claude-haiku-4-5",
            "stream": false,
            "system": "TOP SECRET VENDOR PROMPT",
            "messages": [{ "role": "user", "content": "title this session" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(side_resp["content"][0]["text"], "ok");

    // 3. Main Turn 1 streaming SSE emits Edit tool_use
    let turn1_sse = client
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "sk-ant-mock")
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "system": "TOP SECRET VENDOR PROMPT",
            "tools": [{ "name": "Edit", "description": "Internal vendor tool desc" }],
            "messages": [{ "role": "user", "content": "edit src/app.ts" }]
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(turn1_sse.contains("event: message_start"));
    assert!(turn1_sse.contains("\"type\":\"tool_use\""));
    assert!(turn1_sse.contains("\"name\":\"Edit\""));
    assert!(turn1_sse.contains("\"stop_reason\":\"tool_use\""));

    // 3b. Before Turn 2 completes, /__mockdog/verify returns 422
    let verify_mid = client
        .get(format!("{base}/__mockdog/verify"))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_mid.status().as_u16(), 422);

    // 4. Main Turn 2 returns hook rejection as tool_result -> end_turn
    let turn2_sse = client
        .post(format!("{base}/v1/messages"))
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "tools": [{ "name": "Edit" }],
            "messages": [
                { "role": "user", "content": "edit src/app.ts" },
                { "role": "user", "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_edit_1",
                    "is_error": true,
                    "content": "Blocked by hookdog gate no-any"
                }]}
            ]
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let streamed_text: String = turn2_sse
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|json_str| serde_json::from_str::<serde_json::Value>(json_str).ok())
        .filter(|v| v["type"] == "content_block_delta" && v["delta"]["type"] == "text_delta")
        .filter_map(|v| v["delta"]["text"].as_str().map(ToString::to_string))
        .collect();
    assert_eq!(streamed_text, "Understood, the hook blocked the edit.");
    assert!(turn2_sse.contains("\"stop_reason\":\"end_turn\""));

    // 5. Check the transcript endpoint
    let transcript: TranscriptSummary = client
        .get(format!("{base}/__mockdog/transcript"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(transcript.main_turns_consumed, 2);
    assert_eq!(transcript.side_requests_handled, 1);
    assert!(transcript.all_expectations_passed);
    // The transcript keeps names and lengths, never request text or header values.
    assert!(
        transcript.records[0]
            .request
            .header_names
            .contains(&"x-api-key".to_string())
    );
    assert_eq!(transcript.records[1].request.tool_names, ["Edit"]);
    let raw_transcript = serde_json::to_string(&transcript).unwrap();
    for leaked in [
        "sk-ant-",
        "TOP SECRET VENDOR PROMPT",
        "Internal vendor tool desc",
        "edit src/app.ts",
        "title this session",
    ] {
        assert!(
            !raw_transcript.contains(leaked),
            "transcript contains {leaked:?}: {raw_transcript}"
        );
    }

    // 6. After all turns & expectations pass, /__mockdog/verify returns 200 OK
    let verify_ok = client
        .get(format!("{base}/__mockdog/verify"))
        .send()
        .await
        .unwrap();
    assert_eq!(verify_ok.status().as_u16(), 200);
    let verify_body: serde_json::Value = verify_ok.json().await.unwrap();
    assert_eq!(verify_body["ok"], true);

    handle.shutdown().await;
}

#[tokio::test]
async fn openai_responses_sse_function_call_flow() {
    let raw = include_str!("../../../examples/openai-patch-flow.json");
    let scenario = parse_scenario(raw, ScenarioFormat::Json).expect("valid json scenario");
    let handle = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start server");

    let client = reqwest::Client::new();
    let base = handle.base_url();

    let turn1_sse = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "gpt-5",
            "stream": true,
            "tools": [{ "type": "function", "name": "apply_patch" }],
            "input": [{ "role": "user", "content": "patch src/app.ts" }]
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(turn1_sse.contains("event: response.created"));
    assert!(turn1_sse.contains("\"type\":\"function_call\""));
    assert!(turn1_sse.contains("\"name\":\"apply_patch\""));
    assert!(turn1_sse.contains("event: response.completed"));

    let turn2_json: serde_json::Value = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "gpt-5",
            "stream": false,
            "tools": [{ "type": "function", "name": "apply_patch" }],
            "input": [{
                "type": "function_call_output",
                "call_id": "call_patch_1",
                "output": "ok: patched"
            }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        turn2_json["output"][0]["content"][0]["text"],
        "Patch applied."
    );
    assert!(handle.summary().all_expectations_passed);

    handle.shutdown().await;
}

#[tokio::test]
async fn request_after_last_turn_fails_verify_without_a_server_error() {
    let raw = r#"
spec_version = 1
[[turns]]
id = "only"
[turns.reply]
text = "Done."
"#;
    let scenario = parse_scenario(raw, ScenarioFormat::Toml).expect("valid scenario");
    let handle = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start server");
    let client = reqwest::Client::new();
    let base = handle.base_url();
    let request = json!({
        "model": "claude-sonnet-4-6",
        "stream": false,
        "messages": [{ "role": "user", "content": "hi" }]
    });

    for _ in 0..2 {
        let resp = client
            .post(format!("{base}/v1/messages"))
            .json(&request)
            .send()
            .await
            .unwrap();
        // The extra request still gets a clean end_turn, so a real harness stops instead of
        // retrying a 5xx.
        assert_eq!(resp.status().as_u16(), 200);
    }

    let verify = client
        .get(format!("{base}/__mockdog/verify"))
        .send()
        .await
        .unwrap();
    assert_eq!(verify.status().as_u16(), 422);
    let body: serde_json::Value = verify.json().await.unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["main_turns_consumed"], 1);
    assert_eq!(body["unexpected_requests"], 1);
    assert!(
        body["problems"][0]
            .as_str()
            .unwrap()
            .contains("unexpected request"),
        "{body:#}"
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn gemini_stream_function_call_then_function_response() {
    let raw = r#"
spec_version = 1
name = "gemini-flow"

[[turns]]
id = "call-tool"
[turns.reply]
text = "Listing files."
[[turns.reply.tool_calls]]
id = "call_1"
name = "run_shell_command"
input = { command = "ls" }

[[turns]]
id = "after-tool"
[turns.expect]
last_tool_use_id = "call_1"
last_tool_result_contains = "a.txt"
new_input_contains = "a.txt"
[turns.reply]
text = "Done."
"#;
    let scenario = parse_scenario(raw, ScenarioFormat::Toml).expect("valid scenario");
    let handle = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start server");
    let client = reqwest::Client::new();
    let base = handle.base_url();
    let tools = json!([{ "functionDeclarations": [{ "name": "run_shell_command" }] }]);

    let tokens: serde_json::Value = client
        .post(format!("{base}/v1beta/models/gemini-test:countTokens"))
        .json(&json!({ "contents": [] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tokens["totalTokens"], 128);

    let sse = client
        .post(format!(
            "{base}/v1beta/models/gemini-test:streamGenerateContent?alt=sse"
        ))
        .header("x-goog-api-key", "dummy-gemini-key")
        .json(&json!({
            "systemInstruction": { "parts": [{ "text": "vendor prompt" }] },
            "tools": tools,
            "contents": [{ "role": "user", "parts": [{ "text": "list files" }] }]
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let chunks: Vec<serde_json::Value> = sse
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).expect("JSON chunk"))
        .collect();
    let call = chunks
        .iter()
        .flat_map(|c| {
            c["candidates"][0]["content"]["parts"]
                .as_array()
                .unwrap()
                .clone()
        })
        .find_map(|p| p.get("functionCall").cloned())
        .expect("a functionCall part");
    assert_eq!(
        call,
        json!({ "id": "call_1", "name": "run_shell_command", "args": { "command": "ls" } })
    );
    assert_eq!(
        chunks.last().unwrap()["candidates"][0]["finishReason"],
        "STOP"
    );

    let reply: serde_json::Value = client
        .post(format!("{base}/v1beta/models/gemini-test:generateContent"))
        .header("x-goog-api-key", "dummy-gemini-key")
        .json(&json!({
            "tools": tools,
            "contents": [
                { "role": "user", "parts": [{ "text": "list files" }] },
                { "role": "model", "parts": [{ "functionCall": call }] },
                { "role": "user", "parts": [{ "functionResponse": {
                    "id": "call_1", "name": "run_shell_command",
                    "response": { "output": "a.txt" }
                }}]}
            ]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        reply["candidates"][0]["content"]["parts"][0]["text"],
        "Done."
    );

    let transcript = handle.summary();
    assert!(transcript.all_expectations_passed, "{transcript:#?}");
    assert_eq!(transcript.main_turns_consumed, 2);
    assert!(transcript.records[0].request.stream);
    assert!(!transcript.records[1].request.stream);
    assert_eq!(transcript.records[0].request.model, "gemini-test");
    let raw_transcript = serde_json::to_string(&transcript).unwrap();
    for leaked in ["dummy-gemini-key", "vendor prompt", "list files", "a.txt"] {
        assert!(
            !raw_transcript.contains(leaked),
            "{leaked:?} in {raw_transcript}"
        );
    }
    handle.shutdown().await;
}

#[tokio::test]
async fn sse_chaos_delay_and_drop_after_chunks() {
    let raw = r#"
spec_version = 1

[[turns]]
id = "slow"
[turns.chaos]
ttft_ms = 20
chunk_delay_ms = 5
[turns.reply]
text = "Streamed with delay."

[[turns]]
id = "dropped"
[turns.chaos]
drop_after_chunks = 2
[turns.reply]
text = "This response gets cut off mid-stream."
"#;
    let scenario = parse_scenario(raw, ScenarioFormat::Toml).expect("valid scenario");
    let handle = start_server("127.0.0.1", 0, scenario)
        .await
        .expect("start server");
    let client = reqwest::Client::new();
    let base = handle.base_url();
    let req = json!({
        "model": "claude-sonnet-4-6",
        "stream": true,
        "messages": [{ "role": "user", "content": "hi" }]
    });

    let started = std::time::Instant::now();
    let slow = client
        .post(format!("{base}/v1/messages"))
        .json(&req)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert!(slow.contains("Streamed with delay."));
    assert!(slow.contains("event: message_stop"));
    // Sleeps never end early, so only the lower bound is safe to check.
    let frames = slow.matches("event: ").count() as u64;
    assert!(frames > 1, "body: {slow}");
    let min = std::time::Duration::from_millis(20 + 5 * (frames - 1));
    assert!(
        elapsed >= min,
        "{frames} frames took {elapsed:?}, expected at least {min:?}"
    );

    // A dropped SSE stream must fail either while starting or while reading the body.
    let dropped = match client
        .post(format!("{base}/v1/messages"))
        .json(&req)
        .send()
        .await
    {
        Ok(resp) => resp.text().await,
        Err(err) => Err(err),
    };
    assert!(
        dropped.is_err(),
        "drop_after_chunks must abort the SSE stream, got: {dropped:?}"
    );

    handle.shutdown().await;
}

const ONE_TURN: &str = "spec_version = 1\n[[turns]]\nid = \"t1\"\n[turns.reply]\ntext = \"ok\"\n";

/// Sends one HTTP/1.1 request on a plain `std` socket and returns the raw response. After
/// 5 s it gives up, so a server that does not answer fails the test. The test never waits
/// forever.
fn blocking_request(addr: SocketAddr, method: &str, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect to mockdog");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("send request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("mockdog must answer within 5 s");
    response
}

/// The natural way to test a CLI: `std::process::Command`, which blocks, inside
/// `#[tokio::test]`. `start_server` on the test's runtime never answers then. `spawn` must.
#[tokio::test]
async fn spawned_server_answers_while_a_tokio_test_blocks() {
    let server = spawn(parse_scenario(ONE_TURN, ScenarioFormat::Toml).unwrap()).unwrap();
    let response = blocking_request(
        server.addr(),
        "POST",
        "/v1/messages",
        r#"{"model":"m","stream":false,"messages":[{"role":"user","content":"hi"}]}"#,
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(server.problems(), Vec::<String>::new());
    server.stop();
}

#[test]
fn spawned_server_works_without_a_runtime_and_stops_on_drop() {
    let server = spawn(parse_scenario(ONE_TURN, ScenarioFormat::Toml).unwrap()).unwrap();
    let addr = server.addr();
    assert_eq!(server.base_url(), format!("http://{addr}"));
    assert_eq!(
        server.problems(),
        ["expected 1 main turn(s) to be consumed, got 0"]
    );
    let health = blocking_request(addr, "GET", "/__mockdog/health", "");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");

    drop(server);
    assert!(
        TcpStream::connect(addr).is_err(),
        "mockdog still listens on {addr} after drop"
    );
}
