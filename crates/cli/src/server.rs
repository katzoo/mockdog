//! The HTTP server that plays a scenario to a CLI.

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Body, Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use mockdog_core::{Protocol, Scenario, ScenarioEngine, TranscriptSummary, WireResponse};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

type RespBody = BoxBody<Bytes, io::Error>;

/// Handle to the server that [`start_server`] started.
///
/// [`shutdown`](Self::shutdown) stops it. When you drop the handle, the server stops new connections too.
pub struct MockServerHandle {
    addr: SocketAddr,
    engine: Arc<Mutex<ScenarioEngine>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<()>,
}

impl MockServerHandle {
    /// Address the server listens on. With port 0 it has the port the OS picked.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://` URL of the server, for the base URL setting of the CLI.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Transcript of every request so far. It keeps names, counts and lengths, never request text.
    pub fn summary(&self) -> TranscriptSummary {
        self.engine.lock().expect("engine mutex poisoned").summary()
    }

    /// Stops new connections and waits until the server task ends.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.join.await;
    }
}

/// Returns every scenario verification problem found in `summary`.
///
/// An empty list means the CLI used every turn, sent no extra request and passed every check.
/// `GET /__mockdog/verify` and `mockdog run` report the same list.
pub fn verify_summary(summary: &TranscriptSummary) -> Vec<String> {
    let mut problems = Vec::new();
    if summary.main_turns_consumed != summary.total_turns_defined {
        problems.push(format!(
            "expected {} main turn(s) to be consumed, got {}",
            summary.total_turns_defined, summary.main_turns_consumed
        ));
    }
    for rec in &summary.records {
        for failure in &rec.expectation_failures {
            problems.push(match &rec.turn_id {
                Some(id) => format!("turn {id:?} (seq {}): {failure}", rec.seq),
                None => format!("seq {}: {failure}", rec.seq),
            });
        }
    }
    problems
}

/// Binds `host:port` and serves `scenario` on the current tokio runtime.
///
/// Use port 0 to get a free port and read it from [`MockServerHandle::addr`]. The runtime
/// needs I/O and time enabled.
///
/// # Errors
///
/// Returns an error when the address cannot be bound.
pub async fn start_server(
    host: &str,
    port: u16,
    scenario: Scenario,
) -> io::Result<MockServerHandle> {
    let listener = TcpListener::bind((host, port)).await?;
    let addr = listener.local_addr()?;
    let engine = Arc::new(Mutex::new(ScenarioEngine::new(scenario)));
    let engine_clone = Arc::clone(&engine);
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    let join = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _peer)) = accepted else { continue };
                    let _ = stream.set_nodelay(true);
                    let io = TokioIo::new(stream);
                    let engine_for_conn = Arc::clone(&engine_clone);
                    tokio::spawn(async move {
                        let service = service_fn(move |req| {
                            let engine = Arc::clone(&engine_for_conn);
                            async move { Ok::<_, Infallible>(route_request(req, engine).await) }
                        });
                        let _ = http1::Builder::new().serve_connection(io, service).await;
                    });
                }
            }
        }
    });

    Ok(MockServerHandle {
        addr,
        engine,
        shutdown_tx: Some(shutdown_tx),
        join,
    })
}

async fn route_request(
    req: Request<Incoming>,
    engine: Arc<Mutex<ScenarioEngine>>,
) -> Response<RespBody> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    let mut headers = BTreeMap::new();
    for (k, v) in req.headers() {
        if let Ok(val) = v.to_str() {
            headers.insert(k.as_str().to_string(), val.to_string());
        }
    }

    match (&method, path.as_str()) {
        (&Method::GET, "/__mockdog/health") => {
            json_response(StatusCode::OK, &[], &json!({ "status": "ok" }))
        }
        (&Method::GET, "/__mockdog/transcript") => {
            let summary = engine.lock().expect("engine mutex").summary();
            json_response(
                StatusCode::OK,
                &[],
                &serde_json::to_value(summary).unwrap_or(Value::Null),
            )
        }
        (&Method::GET, "/__mockdog/verify") => {
            let summary = engine.lock().expect("engine mutex").summary();
            let problems = verify_summary(&summary);
            let ok = problems.is_empty();
            let status = if ok {
                StatusCode::OK
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            json_response(
                status,
                &[],
                &json!({
                    "ok": ok,
                    "main_turns_consumed": summary.main_turns_consumed,
                    "total_turns_defined": summary.total_turns_defined,
                    "side_requests_handled": summary.side_requests_handled,
                    "unexpected_requests": summary.unexpected_requests,
                    "problems": problems
                }),
            )
        }
        (&Method::GET, "/v1/models") => json_response(
            StatusCode::OK,
            &[],
            &json!({
                "object": "list",
                "data": [
                    { "id": "claude-sonnet-4-6", "object": "model" },
                    { "id": "gpt-5", "object": "model" }
                ]
            }),
        ),
        (&Method::POST, "/v1/messages/count_tokens") => {
            json_response(StatusCode::OK, &[], &json!({ "input_tokens": 128 }))
        }
        (&Method::POST, "/v1/messages") => {
            handle_protocol_request(Protocol::AnthropicMessages, req, headers, engine).await
        }
        (&Method::POST, "/v1/responses") => {
            handle_protocol_request(Protocol::OpenAiResponses, req, headers, engine).await
        }
        (&Method::POST, "/v1/chat/completions") => {
            handle_protocol_request(Protocol::OpenAiChat, req, headers, engine).await
        }
        (&Method::POST, p) if gemini_route(p).is_some() => {
            let (model, method) = gemini_route(p).expect("checked above");
            match method {
                "generateContent" | "streamGenerateContent" => {
                    let url_fields = json!({
                        "model": model,
                        "stream": method == "streamGenerateContent"
                    });
                    handle_request_with(
                        Protocol::GeminiGenerateContent,
                        req,
                        headers,
                        engine,
                        Some(url_fields),
                    )
                    .await
                }
                "countTokens" => json_response(StatusCode::OK, &[], &json!({ "totalTokens": 128 })),
                _ => json_response(
                    StatusCode::NOT_FOUND,
                    &[],
                    &json!({ "error": format!("mockdog: unhandled Gemini method {method}") }),
                ),
            }
        }
        (&Method::POST, p) if p.starts_with("/api/event_logging") => {
            json_response(StatusCode::OK, &[], &json!({}))
        }
        _ => json_response(
            StatusCode::NOT_FOUND,
            &[],
            &json!({ "error": format!("mockdog: unhandled route {method} {path}") }),
        ),
    }
}

/// Splits `/v1beta/models/{model}:{method}` (or `/v1/...`) into model and method.
fn gemini_route(path: &str) -> Option<(&str, &str)> {
    let rest = path
        .strip_prefix("/v1beta/models/")
        .or_else(|| path.strip_prefix("/v1/models/"))?;
    rest.rsplit_once(':')
}

async fn handle_protocol_request(
    protocol: Protocol,
    req: Request<Incoming>,
    headers: BTreeMap<String, String>,
    engine: Arc<Mutex<ScenarioEngine>>,
) -> Response<RespBody> {
    handle_request_with(protocol, req, headers, engine, None).await
}

/// The server copies `url_fields` into the body before the engine reads it. Gemini puts the model
/// and the stream flag in the URL, the other protocols in the body.
async fn handle_request_with(
    protocol: Protocol,
    req: Request<Incoming>,
    headers: BTreeMap<String, String>,
    engine: Arc<Mutex<ScenarioEngine>>,
    url_fields: Option<Value>,
) -> Response<RespBody> {
    let raw_bytes = match req.into_body().collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &[],
                &json!({ "error": format!("failed to read body: {err}") }),
            );
        }
    };

    let mut body: Value = match serde_json::from_slice(&raw_bytes) {
        Ok(val) => val,
        Err(err) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &[],
                &json!({ "error": format!("invalid JSON body: {err}") }),
            );
        }
    };

    if let (Some(Value::Object(fields)), Some(obj)) = (url_fields, body.as_object_mut()) {
        obj.extend(fields);
    }

    let outcome = {
        let mut guard = engine.lock().expect("engine mutex");
        guard.handle_request(protocol, &headers, &body)
    };

    match outcome.wire {
        WireResponse::Json {
            status,
            headers: extra_headers,
            body,
        } => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            json_response(code, &extra_headers, &body)
        }
        WireResponse::Sse {
            status,
            frames,
            chaos,
        } => sse_response(status, frames, chaos),
        other => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &[],
            &json!({ "error": format!("mockdog: unsupported wire response variant: {other:?}") }),
        ),
    }
}

fn json_response(
    status: StatusCode,
    extra_headers: &[(String, String)],
    body: &Value,
) -> Response<RespBody> {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json");
    for (k, v) in extra_headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    let full = Full::new(Bytes::from(payload))
        .map_err(|never| match never {})
        .boxed();
    builder.body(full).expect("valid json response")
}

struct SseBody {
    frames: std::vec::IntoIter<mockdog_core::SseFrame>,
    index: usize,
    drop_after: Option<usize>,
    ttft_ms: u64,
    chunk_delay_ms: u64,
    pending: Option<(Pin<Box<tokio::time::Sleep>>, mockdog_core::SseFrame)>,
}

impl Body for SseBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.as_mut().get_mut();

        if let Some((sleep, _)) = this.pending.as_mut() {
            if sleep.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            let (_, frame) = this.pending.take().expect("checked above");
            return Poll::Ready(Some(Ok(Frame::data(Bytes::from(frame.encode())))));
        }

        let Some(frame) = this.frames.next() else {
            return Poll::Ready(None);
        };
        let idx = this.index;
        this.index += 1;

        if let Some(limit) = this.drop_after
            && idx >= limit
        {
            return Poll::Ready(Some(Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "mockdog chaos drop_after_chunks triggered",
            ))));
        }

        let delay_ms = if idx == 0 {
            this.ttft_ms
        } else {
            this.chunk_delay_ms
        };
        if delay_ms > 0 {
            let mut sleep = Box::pin(tokio::time::sleep(Duration::from_millis(delay_ms)));
            if sleep.as_mut().poll(cx).is_pending() {
                this.pending = Some((sleep, frame));
                return Poll::Pending;
            }
        }

        Poll::Ready(Some(Ok(Frame::data(Bytes::from(frame.encode())))))
    }
}

fn sse_response(
    status: u16,
    frames: Vec<mockdog_core::SseFrame>,
    chaos: mockdog_core::ChaosConfig,
) -> Response<RespBody> {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let body = SseBody {
        frames: frames.into_iter(),
        index: 0,
        drop_after: chaos.drop_after_chunks,
        ttft_ms: chaos.ttft_ms,
        chunk_delay_ms: chaos.chunk_delay_ms,
        pending: None,
    }
    .boxed();
    Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(body)
        .expect("valid sse response")
}
