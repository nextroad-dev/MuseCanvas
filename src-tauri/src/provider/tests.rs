//! Adapter tests against a local axum mock server serving canned SSE.
//! No real keys, no internet.

use super::{
    adapter_for, ChatMessage, ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk,
    ToolDefinition, TurnFinishReason,
};
use crate::contract::{
    AppResult, AuthMode, ErrorKind, MessageRole, Protocol, RemoteModel, ThinkingSetting, Usage,
};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::Response;
use axum::Router;
use futures_util::stream::{self, BoxStream, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------- canned streams

const OPENAI_OK: &[&str] = &[
    ": keep-alive\n\n",
    "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}],\"usage\":null}\r\n\r\n",
    "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hel",
    "lo\"}}],\"usage\":null}\n\ndata: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" wör",
    "ld\"}}]}\n",
    "\n",
    "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"id\":\"c1\",\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3,\"total_tokens\":15}}\n\n",
    "data: [DONE]\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"AFTER DONE\"}}]}\n\n",
];

const OPENAI_MIDFAIL: &[&str] = &[
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"}}]}\n\n",
    "data: {\"error\":{\"message\":\"upstream overloaded\",\"type\":\"server_error\"}}\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"never\"}}]}\n\n",
];

const OPENAI_SLOW: &[&str] =
    &["data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"first\"}}]}\n\n"];

const ANTHROPIC_OK: &[&str] = &[
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-test\",\"usage\":{\"input_tokens\":25,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: ping\ndata: {\"type\": \"ping\"}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi",
    "\"}}\n\nevent: content_block_delta\r\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" thére\"}}\r\n",
    "\r\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":15}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
];

const ANTHROPIC_MIDFAIL: &[&str] = &[
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
    "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
];

const ANTHROPIC_SLOW: &[&str] = &[
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"first\"}}\n\n",
];

const RESPONSES_OK: &[&str] = &[
    "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}\n\n",
    "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel",
    "lo\"}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\" codex\"}\n\n",
    "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":18,\"output_tokens\":7}}}\n\n",
    "data: [DONE]\n\n",
];

const RESPONSES_MIDFAIL: &[&str] = &[
    "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
    "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"context limit\",\"type\":\"invalid_request_error\"}}}\n\n",
];

const RESPONSES_SLOW: &[&str] = &[r#"event: response.output_text.delta
data: {"type":"response.output_text.delta","delta":"first"}

"#];

const GEMINI_OK: &[&str] = &[
    r#"data: {"candidates":[{"content":{"parts":[{"text":"hidden","thought":true},{"text":"你好"}]}}]}

"#,
    r#"data: {"candidates":[{"content":{"parts":[{"text":" Gemini"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":4}}

"#,
];

const OPENAI_TOOL_CALLS: &[&str] = &[
    r#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":1,"id":"call_search","type":"function","function":{"name":"mc_web_","arguments":"{\"query\":"}},{"index":0,"id":"call_create","type":"function","function":{"name":"mc_artifact_","arguments":"{\"title\":"}}]}}]}

"#,
    r#"data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"name":"create","arguments":"\"Notes\",\"content\":\"hello\"}"}},{"index":1,"function":{"name":"search","arguments":"\"local tools\"}"}}]},"finish_reason":"tool_calls"}]}

"#,
    "data: [DONE]\n\n",
];

const DEEPSEEK_TOOL_CALLS: &[&str] = &[
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Plan \"}}]}\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"carefully\",\"tool_calls\":[{\"index\":0,\"id\":\"call_create\",\"type\":\"function\",\"function\":{\"name\":\"mc_artifact_create\",\"arguments\":\"{\\\"title\\\":\\\"Notes\\\",\\\"content\\\":\\\"hello\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
    "data: [DONE]\n\n",
];

const ANTHROPIC_TOOL_CALLS: &[&str] = &[
    r#"event: message_start
data: {"type":"message_start","message":{"usage":{"input_tokens":4,"output_tokens":0}}}

"#,
    r#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}

"#,
    r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"short plan"}}

"#,
    r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed-block"}}

"#,
    r#"event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"call_create","name":"mc_artifact_create","input":{}}}

"#,
    r#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"title\":\"Notes\",\"content\":\"hello\"}"}}

"#,
    r#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}

"#,
    r#"event: message_stop
data: {"type":"message_stop"}

"#,
];

const RESPONSES_TOOL_CALLS: &[&str] = &[r#"event: response.completed
data: {"type":"response.completed","response":{"usage":{"input_tokens":4,"output_tokens":3},"output":[{"type":"reasoning","id":"reason-1","summary":[{"type":"summary_text","text":"short"}]},{"type":"function_call","id":"fc_item_1","call_id":"call_create","name":"mc_artifact_create","arguments":"{\"title\":\"Notes\",\"content\":\"hello\"}"}]}}

"#];

const GEMINI_TOOL_CALLS: &[&str] = &[
    r#"data: {"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"id":"call_create","name":"mc_artifact_create","args":{"title":"Notes","content":"hello"}},"thoughtSignature":"opaque-gemini-signature"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":4,"candidatesTokenCount":3}}

"#,
];

// ---------------------------------------------------------------- mock server

#[derive(Debug, Clone)]
struct Captured {
    path: String,
    query: Option<String>,
    headers: HeaderMap,
    body: Value,
}

#[derive(Clone, Default)]
struct Mock {
    requests: Arc<Mutex<Vec<Captured>>>,
}

impl Mock {
    fn last(&self) -> Captured {
        self.requests
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("no request captured")
    }
}

fn sse(chunks: &'static [&'static str], hang: bool) -> Response {
    let items = stream::iter(chunks.iter().copied()).then(|c| async move {
        // separate writes so chunk boundaries really reach the client mid-event
        tokio::time::sleep(Duration::from_millis(3)).await;
        Ok::<_, Infallible>(c)
    });
    let body = if hang {
        Body::from_stream(items.chain(stream::pending()))
    } else {
        Body::from_stream(items)
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(body)
        .unwrap()
}

fn json_response(status: StatusCode, v: Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(v.to_string()))
        .unwrap()
}

fn openai_error(status: StatusCode, msg: &str) -> Response {
    json_response(
        status,
        json!({"error": {"message": msg, "type": "invalid_request_error"}}),
    )
}

fn anthropic_error(status: StatusCode, kind: &str, msg: &str) -> Response {
    json_response(
        status,
        json!({"type": "error", "error": {"type": kind, "message": msg}}),
    )
}

/// Paths look like `/{scenario}/v1/{endpoint}`.
async fn handle(
    State(mock): State<Mock>,
    uri: Uri,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let path = uri.path().to_owned();
    mock.requests.lock().unwrap().push(Captured {
        path: path.clone(),
        query: uri.query().map(str::to_owned),
        headers: headers.clone(),
        body: serde_json::from_str(&body).unwrap_or(Value::Null),
    });
    let mut parts = path.trim_start_matches('/').splitn(3, '/');
    let scenario = parts.next().unwrap_or("");
    let _v1 = parts.next();
    let endpoint = parts.next().unwrap_or("");
    let anthropic = headers.contains_key("anthropic-version");
    let gemini = headers.contains_key("x-goog-api-key");

    if gemini && path.contains(":streamGenerateContent") {
        return if scenario == "eof" {
            sse(&["data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"partial\"}]}}]}\n\n"], false)
        } else if scenario == "tools" {
            sse(GEMINI_TOOL_CALLS, false)
        } else if scenario == "reasoning" {
            sse(GEMINI_REASONING, false)
        } else {
            sse(GEMINI_OK, false)
        };
    }
    if gemini && endpoint == "models" && scenario == "ok" {
        return match query.get("pageToken").map(String::as_str) {
            None => json_response(
                StatusCode::OK,
                json!({"models":[
                    {"name":"models/gemini-2.5-pro","displayName":"Gemini 2.5 Pro","supportedGenerationMethods":["generateContent"]},
                    {"name":"models/embedding-001","displayName":"Embedding","supportedGenerationMethods":["embedContent"]}
                ],"nextPageToken":"next-page"}),
            ),
            Some("next-page") => json_response(
                StatusCode::OK,
                json!({"models":[{"name":"models/gemini-2.5-flash","displayName":"Gemini 2.5 Flash","supportedGenerationMethods":["generateContent"]}]}),
            ),
            Some(_) => openai_error(StatusCode::BAD_REQUEST, "invalid page token"),
        };
    }
    if gemini && endpoint == "models" && scenario == "unauth" {
        return openai_error(StatusCode::UNAUTHORIZED, "invalid Gemini key");
    }

    match (endpoint, scenario) {
        ("chat/completions", "ok") => sse(OPENAI_OK, false),
        ("chat/completions", "reasoning") => sse(OPENAI_CHAT_REASONING, false),
        ("chat/completions", "openrouter-reasoning") => sse(OPENROUTER_REASONING, false),
        ("chat/completions", "tools") => sse(OPENAI_TOOL_CALLS, false),
        ("chat/completions", "deepseek-tools") => sse(DEEPSEEK_TOOL_CALLS, false),
        ("chat/completions", "midfail") => sse(OPENAI_MIDFAIL, false),
        ("chat/completions", "slow") => sse(OPENAI_SLOW, true),
        ("chat/completions", "eof") => sse(OPENAI_SLOW, false),
        ("chat/completions", "unauth") => {
            openai_error(StatusCode::UNAUTHORIZED, "Incorrect API key provided")
        }
        ("chat/completions", "ratelimit") => {
            openai_error(StatusCode::TOO_MANY_REQUESTS, "Rate limit reached")
        }
        ("chat/completions", "badreq") => openai_error(StatusCode::BAD_REQUEST, &"x".repeat(5000)),
        ("messages", "ok") => sse(ANTHROPIC_OK, false),
        ("messages", "reasoning") => sse(ANTHROPIC_REASONING, false),
        ("messages", "tools") => sse(ANTHROPIC_TOOL_CALLS, false),
        ("messages", "midfail") => sse(ANTHROPIC_MIDFAIL, false),
        ("messages", "slow") => sse(ANTHROPIC_SLOW, true),
        ("messages", "eof") => sse(ANTHROPIC_SLOW, false),
        ("messages", "unauth") => anthropic_error(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "invalid x-api-key",
        ),
        ("messages", "ratelimit") => anthropic_error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Number of requests exceeded",
        ),
        ("messages", "badreq") => anthropic_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "model: not found",
        ),
        ("responses", "ok") => sse(RESPONSES_OK, false),
        ("responses", "reasoning") => sse(RESPONSES_REASONING, false),
        ("responses", "tools") => sse(RESPONSES_TOOL_CALLS, false),
        ("responses", "midfail") => sse(RESPONSES_MIDFAIL, false),
        ("responses", "slow") => sse(RESPONSES_SLOW, true),
        ("responses", "eof") => sse(RESPONSES_SLOW, false),
        ("responses", "unauth") => openai_error(StatusCode::UNAUTHORIZED, "Invalid token"),
        ("responses", "ratelimit") => {
            openai_error(StatusCode::TOO_MANY_REQUESTS, "Rate limit reached")
        }
        ("models", "ok") if anthropic => match query.get("after_id").map(String::as_str) {
            None => json_response(
                StatusCode::OK,
                json!({"data": [{"type": "model", "id": "claude-a", "display_name": "Claude A"}],
                       "has_more": true, "first_id": "claude-a", "last_id": "claude-a"}),
            ),
            Some("claude-a") => json_response(
                StatusCode::OK,
                json!({"data": [{"type": "model", "id": "claude-b", "display_name": ""}],
                       "has_more": false, "first_id": "claude-b", "last_id": "claude-b"}),
            ),
            Some(other) => anthropic_error(StatusCode::BAD_REQUEST, "invalid_request_error", other),
        },
        ("models", "codex") => json_response(
            StatusCode::OK,
            json!({
                "models": [
                    {"slug": "gpt-6.3-astra", "display_name": "GPT-6.3-Astra", "visibility": "list", "supported_in_api": true},
                    {"slug": "internal-hidden", "display_name": "Hidden", "visibility": "hide", "supported_in_api": true},
                    {"slug": "gpt-5.4", "display_name": "GPT-5.4", "visibility": "list", "supported_in_api": true},
                    {"slug": "no-api", "display_name": "NoAPI", "visibility": "list", "supported_in_api": false}
                ]
            }),
        ),
        ("models", "array") => json_response(
            StatusCode::OK,
            json!([
                {"id": "custom-1", "name": "Custom 1"},
                {"id": "custom-2"}
            ]),
        ),
        ("models", "ok") => json_response(
            StatusCode::OK,
            json!({"object": "list", "data": [{"id": "gpt-4o", "object": "model"}, {"id": "gpt-4o-mini", "object": "model"}]}),
        ),
        ("models", "unauth") if anthropic => anthropic_error(
            StatusCode::FORBIDDEN,
            "permission_error",
            "key lacks permission",
        ),
        ("models", "unauth") => {
            openai_error(StatusCode::UNAUTHORIZED, "Incorrect API key provided")
        }
        ("models", "html") => Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from("<html>bad gateway</html>"))
            .unwrap(),
        _ => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap(),
    }
}

fn rm(remote_id: &str, name: &str) -> RemoteModel {
    RemoteModel {
        remote_id: remote_id.into(),
        name: name.into(),
        context_tokens: None,
        max_input_tokens: None,
        max_output_tokens: None,
        reasoning_levels: Vec::new(),
        is_chat_model: None,
    }
}

async fn spawn_mock() -> (String, Mock) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = Mock::default();
    let app = Router::new().fallback(handle).with_state(mock.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), mock)
}

// ---------------------------------------------------------------- helpers

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn adapter(protocol: Protocol, base_url: String) -> Box<dyn ProviderAdapter> {
    adapter_for(
        ProviderConfig {
            protocol,
            base_url,
            api_key: "sk-test".into(),
            auth_mode: AuthMode::ApiKey,
            account_id: None,
        },
        client(),
    )
    .unwrap()
}

fn request() -> ChatRequest {
    ChatRequest {
        model: "test-model".into(),
        system: Some("Be brief.".into()),
        messages: vec![
            ChatMessage {
                role: MessageRole::User,
                content: "hi".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::Assistant,
                content: "hello".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "again".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
        ],
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        thinking: None,
        reasoning_summary: crate::contract::ReasoningSummaryMode::Off,
    }
}

fn tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "mc_artifact_create".into(),
            description: "Create a local artifact".into(),
            parameters: json!({"type":"object","properties":{"title":{"type":"string"},"content":{"type":"string"}},"required":["title","content"]}),
        },
        ToolDefinition {
            name: "mc_web_search".into(),
            description: "Search the web".into(),
            parameters: json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        },
    ]
}

async fn collect(s: BoxStream<'static, AppResult<StreamChunk>>) -> Vec<AppResult<StreamChunk>> {
    tokio::time::timeout(Duration::from_secs(10), s.collect::<Vec<_>>())
        .await
        .expect("stream did not finish")
}

#[tokio::test]
async fn all_native_protocols_reject_eof_without_a_completion_signal() {
    let (base, _) = spawn_mock().await;
    for protocol in [Protocol::OpenAiChat, Protocol::OpenAiResponses, Protocol::Anthropic, Protocol::Gemini] {
        let mut req = request();
        req.tools = tool_definitions();
        let chunks = collect(adapter(protocol, format!("{base}/eof/v1"))
            .stream(req, CancellationToken::new()).await.unwrap()).await;
        assert!(chunks.iter().any(|item| matches!(item, Ok(StreamChunk::Delta(_)))), "{protocol:?}: {chunks:?}");
        assert!(matches!(chunks.last(), Some(Err(error)) if error.kind == ErrorKind::Provider && error.message.contains("completion marker")), "{protocol:?}: {chunks:?}");
        assert!(!chunks.iter().any(|item| matches!(item, Ok(StreamChunk::TurnComplete(_) | StreamChunk::ToolCall(_)))), "{protocol:?}: {chunks:?}");
    }
}

async fn assert_tool_round_trip(
    protocol: Protocol,
    scenario: &str,
    model: &str,
    expected_call_count: usize,
) -> (Mock, Value) {
    let (base, mock) = spawn_mock().await;
    let adapter = adapter(protocol, format!("{base}/{scenario}/v1"));
    let mut first = request();
    first.model = model.to_owned();
    first.tools = tool_definitions();
    let first_items = collect(
        adapter
            .stream(first.clone(), CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    let calls = first_items
        .iter()
        .filter_map(|item| match item {
            Ok(StreamChunk::ToolCall(call)) => Some(call.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), expected_call_count, "{first_items:?}");
    assert!(first_items.iter().any(|item| {
        matches!(
            item,
            Ok(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls))
        )
    }));

    let mut next = first;
    next.messages.push(ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: calls.clone(),
        tool_call_id: None,
        tool_call_name: None,
        images: Vec::new(),
    });
    for call in calls {
        next.messages.push(ChatMessage {
            role: MessageRole::Tool,
            content: r#"{"ok":true}"#.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(call.id),
            tool_call_name: Some(call.name),
            images: Vec::new(),
        });
    }
    let second = adapter
        .stream(next, CancellationToken::new())
        .await
        .unwrap();
    drop(second);
    let captured = mock.requests.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    (mock, captured[1].body.clone())
}

fn delta(s: &str) -> AppResult<StreamChunk> {
    Ok(StreamChunk::Delta(s.into()))
}

async fn stream_error(protocol: Protocol, base: String) -> crate::contract::AppError {
    match adapter(protocol, base)
        .stream(request(), CancellationToken::new())
        .await
    {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    }
}

/// The slow scenario sends one delta and then never finishes; cancelling must end
/// the stream promptly without an error item.
async fn assert_cancel_ends_stream(protocol: Protocol, base: String) {
    let cancel = CancellationToken::new();
    let mut s = adapter(protocol, base)
        .stream(request(), cancel.clone())
        .await
        .unwrap();
    assert_eq!(s.next().await, Some(delta("first")));
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        trigger.cancel();
    });
    let rest = tokio::time::timeout(Duration::from_secs(2), s.collect::<Vec<_>>())
        .await
        .expect("cancel was not honoured");
    assert!(rest.is_empty(), "unexpected items after cancel: {rest:?}");
}

// ---------------------------------------------------------------- OpenAI

#[tokio::test]
async fn openai_streams_deltas_and_usage() {
    let (base, mock) = spawn_mock().await;
    // trailing slash must be tolerated
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1/"))
        .stream(request(), CancellationToken::new())
        .await;
    let items = collect(s.unwrap()).await;
    assert_eq!(
        items,
        vec![
            delta("Hello"),
            delta(" wörld"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 12,
                output_tokens: 3,
                ..Default::default()
            }))
        ]
    );

    let req = mock.last();
    assert_eq!(req.path, "/ok/v1/chat/completions");
    assert_eq!(req.headers.get("authorization").unwrap(), "Bearer sk-test");
    assert_eq!(req.body["model"], "test-model");
    assert_eq!(req.body["stream"], true);
    assert_eq!(req.body["stream_options"]["include_usage"], true);
    assert_eq!(
        req.body["messages"],
        json!([
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "hello"},
            {"role": "user", "content": "again"},
        ])
    );
    assert!(req.body.get("max_tokens").is_none());
    assert!(req.body.get("temperature").is_none());
}

#[tokio::test]
async fn openai_passes_optional_params() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.system = None;
    req.temperature = Some(0.5);
    req.max_tokens = Some(100);
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await;
    collect(s.unwrap()).await;
    let body = mock.last().body;
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["max_tokens"], 100);
    assert_eq!(body["messages"][0]["role"], "user");
}

#[tokio::test]
async fn openai_chat_maps_reasoning_model_controls() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.model = "o3-mini".into();
    req.max_tokens = Some(96);
    req.thinking = Some(ThinkingSetting::Effort {
        value: "high".into(),
    });
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(body["messages"][0]["role"], "developer");
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["max_completion_tokens"], 96);
    assert!(body.get("max_tokens").is_none());
}

#[tokio::test]
async fn openai_http_errors_are_classified() {
    let (base, _mock) = spawn_mock().await;
    let e = stream_error(Protocol::OpenAiChat, format!("{base}/unauth/v1")).await;
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(
        e.message.contains("Incorrect API key provided"),
        "{}",
        e.message
    );
    assert!(!e.message.contains("sk-test"));

    let e = stream_error(Protocol::OpenAiChat, format!("{base}/ratelimit/v1")).await;
    assert_eq!(e.kind, ErrorKind::RateLimit);
    assert!(e.message.contains("Rate limit reached"), "{}", e.message);

    let e = stream_error(Protocol::OpenAiChat, format!("{base}/badreq/v1")).await;
    assert_eq!(e.kind, ErrorKind::Provider);
    assert!(e.message.starts_with("HTTP 400: "), "{}", e.message);
    assert!(e.message.chars().count() < 400, "message not truncated");
}

#[tokio::test]
async fn openai_mid_stream_error_ends_stream() {
    let (base, _mock) = spawn_mock().await;
    let s = adapter(Protocol::OpenAiChat, format!("{base}/midfail/v1"))
        .stream(request(), CancellationToken::new())
        .await;
    let items = collect(s.unwrap()).await;
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0], delta("partial"));
    let e = items[1].clone().unwrap_err();
    assert_eq!(e.kind, ErrorKind::Provider);
    assert!(e.message.contains("upstream overloaded"), "{}", e.message);
}

#[tokio::test]
async fn openai_cancel_stops_stream() {
    let (base, _mock) = spawn_mock().await;
    assert_cancel_ends_stream(Protocol::OpenAiChat, format!("{base}/slow/v1")).await;
}

#[tokio::test]
async fn openai_lists_models() {
    let (base, mock) = spawn_mock().await;
    let models = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(
        models,
        vec![
            rm("gpt-4o", "gpt-4o"),
            rm("gpt-4o-mini", "gpt-4o-mini"),
        ]
    );
    let req = mock.last();
    assert_eq!(req.path, "/ok/v1/models");
    assert_eq!(req.headers.get("authorization").unwrap(), "Bearer sk-test");

    let e = adapter(Protocol::OpenAiChat, format!("{base}/unauth/v1"))
        .list_models()
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    let e = adapter(Protocol::OpenAiChat, format!("{base}/html/v1"))
        .list_models()
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Provider);
    assert_eq!(e.message, "HTTP 502: <html>bad gateway</html>");

    let arr_models = adapter(Protocol::OpenAiChat, format!("{base}/array/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(
        arr_models,
        vec![
            rm("custom-1", "Custom 1"),
            rm("custom-2", "custom-2"),
        ]
    );
}

// ---------------------------------------------------------------- Anthropic

#[tokio::test]
async fn anthropic_streams_deltas_and_usage() {
    let (base, mock) = spawn_mock().await;
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1/"))
        .stream(request(), CancellationToken::new())
        .await;
    let items = collect(s.unwrap()).await;
    assert_eq!(
        items,
        vec![
            delta("Hi"),
            delta(" thére"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 25,
                output_tokens: 15,
                ..Default::default()
            }))
        ]
    );

    let req = mock.last();
    assert_eq!(req.path, "/ok/v1/messages");
    assert_eq!(req.headers.get("x-api-key").unwrap(), "sk-test");
    assert_eq!(req.headers.get("anthropic-version").unwrap(), "2023-06-01");
    assert!(req.headers.get("authorization").is_none());
    assert_eq!(req.body["model"], "test-model");
    assert_eq!(req.body["stream"], true);
    assert_eq!(req.body["max_tokens"], 4096);
    assert_eq!(req.body["system"], "Be brief.");
    assert_eq!(
        req.body["messages"],
        json!([
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "hello"},
            {"role": "user", "content": "again"},
        ])
    );
}

#[tokio::test]
async fn anthropic_passes_optional_params() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.system = None;
    req.temperature = Some(0.25);
    req.max_tokens = Some(64);
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await;
    collect(s.unwrap()).await;
    let body = mock.last().body;
    assert_eq!(body["temperature"], 0.25);
    assert_eq!(body["max_tokens"], 64);
    assert!(body.get("system").is_none());
}

#[tokio::test]
async fn anthropic_maps_effort_to_adaptive_thinking() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.model = "claude-opus-4-5".into();
    req.thinking = Some(ThinkingSetting::Effort {
        value: "medium".into(),
    });
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["output_config"]["effort"], "medium");
}

#[tokio::test]
async fn anthropic_budget_auto_raises_default_max_tokens_and_rejects_explicit_smaller_cap() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.model = "claude-sonnet-4".into();
    req.max_tokens = None;
    req.thinking = Some(ThinkingSetting::Budget { tokens: 8192 });
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["thinking"]["budget_tokens"], 8192);
    assert_eq!(body["max_tokens"], 8192 + 4096);

    let mut bad = request();
    bad.model = "claude-sonnet-4".into();
    bad.max_tokens = Some(4096);
    bad.thinking = Some(ThinkingSetting::Budget { tokens: 8192 });
    let err = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream(bad, CancellationToken::new())
        .await
        .err()
        .expect("explicit max_tokens <= budget must fail");
    assert_eq!(err.kind, ErrorKind::Invalid);
}

#[tokio::test]
async fn anthropic_http_errors_are_classified() {
    let (base, _mock) = spawn_mock().await;
    let e = stream_error(Protocol::Anthropic, format!("{base}/unauth/v1")).await;
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("invalid x-api-key"), "{}", e.message);

    let e = stream_error(Protocol::Anthropic, format!("{base}/ratelimit/v1")).await;
    assert_eq!(e.kind, ErrorKind::RateLimit);

    let e = stream_error(Protocol::Anthropic, format!("{base}/badreq/v1")).await;
    assert_eq!(e.kind, ErrorKind::Provider);
    assert_eq!(
        e.message,
        "HTTP 400: model: not found (invalid_request_error)"
    );
}

#[tokio::test]
async fn anthropic_mid_stream_error_ends_stream() {
    let (base, _mock) = spawn_mock().await;
    let s = adapter(Protocol::Anthropic, format!("{base}/midfail/v1"))
        .stream(request(), CancellationToken::new())
        .await;
    let items = collect(s.unwrap()).await;
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0], delta("partial"));
    let e = items[1].clone().unwrap_err();
    assert_eq!(e.kind, ErrorKind::Provider);
    assert!(e.message.contains("Overloaded"), "{}", e.message);
}

#[tokio::test]
async fn anthropic_cancel_stops_stream() {
    let (base, _mock) = spawn_mock().await;
    assert_cancel_ends_stream(Protocol::Anthropic, format!("{base}/slow/v1")).await;
}

#[tokio::test]
async fn anthropic_lists_models_across_pages() {
    let (base, mock) = spawn_mock().await;
    let models = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(
        models,
        vec![
            rm("claude-a", "Claude A"),
            rm("claude-b", "claude-b"),
        ]
    );
    let req = mock.last();
    assert_eq!(req.headers.get("x-api-key").unwrap(), "sk-test");
    assert_eq!(req.headers.get("anthropic-version").unwrap(), "2023-06-01");

    let e = adapter(Protocol::Anthropic, format!("{base}/unauth/v1"))
        .list_models()
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("key lacks permission"), "{}", e.message);
}

// ---------------------------------------------------------------- shared

#[tokio::test]
async fn connection_failure_is_network_error() {
    // bind then drop to get a port with nothing listening
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    for protocol in [Protocol::OpenAiChat, Protocol::Anthropic] {
        let e = stream_error(protocol, format!("http://{addr}/v1")).await;
        assert_eq!(e.kind, ErrorKind::Network, "{e:?}");
        let e = adapter(protocol, format!("http://{addr}/v1"))
            .list_models()
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Network, "{e:?}");
    }
}

#[tokio::test]
async fn cancel_before_response_yields_empty_stream() {
    let (base, _mock) = spawn_mock().await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .stream(request(), cancel)
        .await
        .unwrap();
    assert!(collect(s).await.is_empty());
}

#[test]
fn gemini_protocol_is_registered() {
    let r = adapter_for(
        ProviderConfig {
            protocol: Protocol::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: "k".into(),
            auth_mode: AuthMode::ApiKey,
            account_id: None,
        },
        client(),
    );
    assert!(r.is_ok());
}

#[tokio::test]
async fn gemini_streams_text_usage_and_uses_header_auth() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.model = "models/test-model".into();
    req.thinking = Some(ThinkingSetting::Level {
        value: "HIGH".into(),
    });
    let items = collect(
        adapter(Protocol::Gemini, format!("{base}/ok/v1"))
            .stream(req, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        items,
        vec![
            delta("你好"),
            delta(" Gemini"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 11,
                output_tokens: 4,
                ..Default::default()
            })),
        ]
    );
    let captured = mock.last();
    assert_eq!(
        captured.path,
        "/ok/v1/models/test-model:streamGenerateContent"
    );
    assert_eq!(captured.headers.get("x-goog-api-key").unwrap(), "sk-test");
    assert!(captured.headers.get("authorization").is_none());
    assert!(captured
        .query
        .as_deref()
        .is_some_and(|q| q.contains("alt=sse")));
    assert_eq!(
        captured.body["systemInstruction"]["parts"][0]["text"],
        "Be brief."
    );
    assert_eq!(captured.body["contents"][0]["role"], "user");
    assert_eq!(captured.body["contents"][1]["role"], "model");
    assert_eq!(
        captured.body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "HIGH"
    );
}

#[tokio::test]
async fn gemini_lists_only_generation_models_across_pages() {
    let (base, mock) = spawn_mock().await;
    let models = adapter(Protocol::Gemini, format!("{base}/ok/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(
        models,
        vec![
            rm("gemini-2.5-pro", "Gemini 2.5 Pro"),
            rm("gemini-2.5-flash", "Gemini 2.5 Flash"),
        ]
    );
    let captured = mock.last();
    assert_eq!(captured.headers.get("x-goog-api-key").unwrap(), "sk-test");
    assert!(captured
        .query
        .as_deref()
        .is_some_and(|q| q.contains("pageToken=next-page")));

    let error = adapter(Protocol::Gemini, format!("{base}/unauth/v1"))
        .list_models()
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Auth);
    assert!(!error.message.contains("sk-test"));
}

#[tokio::test]
async fn all_native_protocols_round_trip_tool_calls_and_preserve_required_continuations() {
    let (_, openai_chat) =
        assert_tool_round_trip(Protocol::OpenAiChat, "tools", "test-model", 2).await;
    let openai_messages = openai_chat["messages"].as_array().unwrap();
    let assistant_calls = openai_messages
        .iter()
        .find(|message| message["tool_calls"].is_array())
        .unwrap();
    assert_eq!(assistant_calls["tool_calls"].as_array().unwrap().len(), 2);
    assert_eq!(
        openai_messages
            .iter()
            .filter(|message| message["role"] == "tool")
            .count(),
        2
    );

    let (_, responses) =
        assert_tool_round_trip(Protocol::OpenAiResponses, "tools", "gpt-6-astra", 1).await;
    let response_input = responses["input"].as_array().unwrap();
    assert!(response_input
        .iter()
        .any(|item| { item["type"] == "function_call" && item["call_id"] == "call_create" }));
    assert!(response_input.iter().any(|item| {
        item["type"] == "function_call_output" && item["call_id"] == "call_create"
    }));
    assert!(response_input
        .iter()
        .any(|item| item["type"] == "reasoning" && item["id"] == "reason-1"));

    let (_, anthropic) =
        assert_tool_round_trip(Protocol::Anthropic, "tools", "claude-opus-4-6", 1).await;
    let anthropic_messages = anthropic["messages"].as_array().unwrap();
    let assistant_content = anthropic_messages
        .iter()
        .find(|message| message["role"] == "assistant" && message["content"].is_array())
        .unwrap()["content"]
        .as_array()
        .unwrap();
    assert!(assistant_content
        .iter()
        .any(|block| { block["type"] == "thinking" && block["signature"] == "signed-block" }));
    assert!(anthropic_messages.iter().any(|message| {
        message["role"] == "user"
            && message["content"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"))
    }));

    let (_, gemini) = assert_tool_round_trip(Protocol::Gemini, "tools", "gemini-2.5-pro", 1).await;
    let gemini_contents = gemini["contents"].as_array().unwrap();
    let model_turn = gemini_contents
        .iter()
        .find(|content| {
            content["role"] == "model"
                && content["parts"].as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| part["thoughtSignature"] == "opaque-gemini-signature")
                })
        })
        .unwrap();
    assert_eq!(
        model_turn["parts"][0]["thoughtSignature"],
        "opaque-gemini-signature"
    );
    assert!(gemini_contents.iter().any(|content| {
        content["role"] == "user"
            && content["parts"].as_array().is_some_and(|parts| {
                parts
                    .iter()
                    .any(|part| part["functionResponse"]["name"] == "mc_artifact_create")
            })
    }));
}

#[tokio::test]
async fn deepseek_reasoning_content_is_private_to_matching_v32_tool_round() {
    let (_, supported) =
        assert_tool_round_trip(Protocol::OpenAiChat, "deepseek-tools", "deepseek-v3.2", 1).await;
    let supported_messages = supported["messages"].as_array().unwrap();
    let assistant = supported_messages
        .iter()
        .find(|message| message["tool_calls"].is_array())
        .unwrap();
    assert_eq!(assistant["reasoning_content"], "Plan carefully");

    let (_, speciale) = assert_tool_round_trip(
        Protocol::OpenAiChat,
        "deepseek-tools",
        "deepseek-v3.2-speciale",
        1,
    )
    .await;
    let speciale_messages = speciale["messages"].as_array().unwrap();
    let assistant = speciale_messages
        .iter()
        .find(|message| message["tool_calls"].is_array())
        .unwrap();
    assert!(assistant.get("reasoning_content").is_none());
}

// ---------------------------------------------------------------- OpenAI Responses & Codex

fn codex_adapter(base_url: String) -> Box<dyn ProviderAdapter> {
    adapter_for(
        ProviderConfig {
            protocol: Protocol::OpenAiResponses,
            base_url,
            api_key: "codex-access-token".into(),
            auth_mode: AuthMode::CodexOAuth,
            account_id: Some("acct_test_123".into()),
        },
        client(),
    )
    .unwrap()
}

#[tokio::test]
async fn openai_responses_api_key_streams_and_lists_models() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.temperature = Some(0.5);
    req.max_tokens = Some(256);
    let s = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    let items = collect(s).await;
    assert_eq!(
        items,
        vec![
            delta("Hello"),
            delta(" codex"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 18,
                output_tokens: 7,
                ..Default::default()
            })),
        ]
    );

    let cap = mock.last();
    assert_eq!(cap.path, "/ok/v1/responses");
    assert_eq!(cap.headers.get("authorization").unwrap(), "Bearer sk-test");
    assert!(cap.headers.get("originator").is_none());
    assert_eq!(cap.body["model"], "test-model");
    assert_eq!(cap.body["instructions"], "Be brief.");
    assert_eq!(cap.body["stream"], true);
    assert_eq!(cap.body["temperature"], 0.5);
    assert_eq!(cap.body["max_output_tokens"], 256);
    assert_eq!(
        cap.body["input"],
        json!([
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hello"}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "again"}]},
        ])
    );

    let models = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(mock.last().path, "/ok/v1/models");
}

#[tokio::test]
async fn responses_maps_reasoning_effort_only_when_requested() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.thinking = Some(ThinkingSetting::Effort {
        value: "high".into(),
    });
    let s = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    assert_eq!(mock.last().body["reasoning"]["effort"], "high");

    let s = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .stream(request(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    assert!(mock.last().body.get("reasoning").is_none());
}

#[tokio::test]
async fn codex_oauth_responses_headers_body_and_dynamic_models() {
    let (base, mock) = spawn_mock().await;
    let mut req = request();
    req.system = None;
    req.temperature = Some(0.5);
    req.max_tokens = Some(100);
    let s = codex_adapter(format!("{base}/ok/v1"))
        .stream(req, CancellationToken::new())
        .await
        .unwrap();
    let items = collect(s).await;
    assert_eq!(
        items,
        vec![
            delta("Hello"),
            delta(" codex"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 18,
                output_tokens: 7,
                ..Default::default()
            })),
        ]
    );

    let cap = mock.last();
    assert_eq!(cap.path, "/ok/v1/responses");
    assert_eq!(
        cap.headers.get("authorization").unwrap(),
        "Bearer codex-access-token"
    );
    assert_eq!(cap.headers.get("originator").unwrap(), "codex_cli_rs");
    assert_eq!(
        cap.headers.get("chatgpt-account-id").unwrap(),
        "acct_test_123"
    );
    assert!(cap
        .headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .starts_with("codex_cli_rs/"));
    assert_eq!(cap.body["instructions"], "You are a helpful assistant.");
    assert_eq!(cap.body["store"], false);
    assert!(cap.body.get("temperature").is_none());
    assert!(cap.body.get("max_output_tokens").is_none());

    let models = codex_adapter(format!("{base}/codex/v1"))
        .list_models()
        .await
        .unwrap();
    assert_eq!(
        models,
        vec![
            rm("gpt-6.3-astra", "GPT-6.3-Astra"),
            rm("gpt-5.4", "GPT-5.4"),
            rm("no-api", "NoAPI"),
        ]
    );
    let models_req = mock.last();
    assert_eq!(models_req.path, "/codex/v1/models");
    assert_eq!(
        models_req.headers.get("authorization").unwrap(),
        "Bearer codex-access-token"
    );
    assert_eq!(
        models_req.headers.get("originator").unwrap(),
        "codex_cli_rs"
    );
    assert_eq!(
        models_req.headers.get("chatgpt-account-id").unwrap(),
        "acct_test_123"
    );
}

#[tokio::test]
async fn responses_errors_and_cancel() {
    let (base, _mock) = spawn_mock().await;
    let e = stream_error(Protocol::OpenAiResponses, format!("{base}/unauth/v1")).await;
    assert_eq!(e.kind, ErrorKind::Auth);
    let e = stream_error(Protocol::OpenAiResponses, format!("{base}/ratelimit/v1")).await;
    assert_eq!(e.kind, ErrorKind::RateLimit);

    let s = adapter(Protocol::OpenAiResponses, format!("{base}/midfail/v1"))
        .stream(request(), CancellationToken::new())
        .await
        .unwrap();
    let items = collect(s).await;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0], delta("partial"));
    let err = items[1].clone().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Provider);
    assert!(err.message.contains("context limit"), "{}", err.message);

    assert_cancel_ends_stream(Protocol::OpenAiResponses, format!("{base}/slow/v1")).await;
}

#[tokio::test]
async fn codex_oauth_serializes_tools_reasoning_and_parses_incremental_tool_stream() {
    use axum::http::header::CONTENT_TYPE;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Json;

    let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
    let cap_clone = captured.clone();
    let app = Router::new().route(
        "/codex/v1/responses",
        post(move |Json(body): Json<Value>| {
            let cap_clone = cap_clone.clone();
            async move {
                cap_clone.lock().unwrap().push(body.clone());
                let is_round2 = body["input"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|i| i["type"] == "function_call_output"));
                let sse = if !is_round2 {
                    concat!(
                        "event: response.output_item.added\n",
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_codex_1\",\"name\":\"mc_echo\",\"arguments\":\"\"}}\n\n",
                        "event: response.function_call_arguments.delta\n",
                        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"item_id\":\"fc_1\",\"delta\":\"{\\\"msg\\\":\"}\n\n",
                        "event: response.function_call_arguments.delta\n",
                        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"item_id\":\"fc_1\",\"delta\":\"\\\"hi\\\"}\"}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
                    )
                } else {
                    concat!(
                        "event: response.output_text.delta\n",
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"done-round2\"}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":4}}}\n\n",
                    )
                };
                ([(CONTENT_TYPE, "text/event-stream")], sse).into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let codex = codex_adapter(format!("http://{addr}/codex/v1"));
    let mut req1 = request();
    req1.model = "gpt-5.4".into();
    req1.system = Some("Keep replies concise.".into());
    req1.thinking = Some(ThinkingSetting::Effort { value: "high".into() });
    req1.tools = vec![super::ToolDefinition {
        name: "mc_echo".into(),
        description: "echo".into(),
        parameters: json!({"type":"object","properties":{"msg":{"type":"string"}}}),
    }];

    let s1 = codex.stream(req1.clone(), CancellationToken::new()).await.unwrap();
    let items1 = collect(s1).await;
    assert!(items1.iter().any(|item| matches!(
        item,
        Ok(StreamChunk::ToolCall(call)) if call.id == "call_codex_1" && call.name == "mc_echo" && call.arguments == r#"{"msg":"hi"}"#
    )));
    assert!(items1.iter().any(|item| matches!(
        item,
        Ok(StreamChunk::TurnComplete(super::TurnFinishReason::ToolCalls))
    )));

    // Verify wire request kept store:false, instructions, tools, and reasoning.effort.
    let body1 = captured.lock().unwrap()[0].clone();
    assert_eq!(body1["store"], false);
    assert_eq!(body1["instructions"], "Keep replies concise.");
    assert_eq!(body1["reasoning"]["effort"], "high");
    assert_eq!(body1["tool_choice"], "auto");
    assert_eq!(body1["tools"][0]["name"], "mc_echo");

    // Round 2 continuation sends function_call + function_call_output.
    let mut req2 = req1;
    req2.messages.push(super::ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: vec![super::ToolCall {
            id: "call_codex_1".into(),
            name: "mc_echo".into(),
            arguments: r#"{"msg":"hi"}"#.into(),
        }],
        tool_call_id: None,
        tool_call_name: None,
        images: Vec::new(),
    });
    req2.messages.push(super::ChatMessage {
        role: MessageRole::Tool,
        content: r#"{"ok":true}"#.into(),
        tool_calls: Vec::new(),
        tool_call_id: Some("call_codex_1".into()),
        tool_call_name: Some("mc_echo".into()),
        images: Vec::new(),
    });
    let s2 = codex.stream(req2, CancellationToken::new()).await.unwrap();
    let items2 = collect(s2).await;
    assert!(items2.iter().any(|item| matches!(item, Ok(StreamChunk::Delta(t)) if t == "done-round2")));

    let body2 = captured.lock().unwrap()[1].clone();
    let input2 = body2["input"].as_array().unwrap();
    assert!(input2.iter().any(|i| i["type"] == "function_call" && i["call_id"] == "call_codex_1"));
    assert!(input2.iter().any(|i| i["type"] == "function_call_output" && i["call_id"] == "call_codex_1"));
    server.abort();
}

// ---------------------------------------------------------------- multimodal wire-format fixtures

fn sample_image_part(mime: &str, detail: Option<&str>) -> super::ImagePart {
    use base64::Engine;
    super::ImagePart {
        mime_type: mime.into(),
        base64_data: base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nfake"),
        detail: detail.map(str::to_owned),
        asset_id: Some("asset-img-1".into()),
    }
}

#[tokio::test]
async fn all_four_api_adapters_serialize_official_multimodal_wire_formats() {
    let img = sample_image_part("image/png", Some("high"));
    let expected_data_url = format!("data:image/png;base64,{}", img.base64_data);
    let msg_images = vec![super::MessageImages {
        message_index: 2,
        images: vec![img.clone()],
    }];

    // 1. OpenAI Chat Completions
    let (base, mock) = spawn_mock().await;
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .stream_multimodal(request(), msg_images.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(
        body["messages"][3]["content"],
        json!([
            { "type": "text", "text": "again" },
            { "type": "image_url", "image_url": { "url": expected_data_url, "detail": "high" } }
        ])
    );

    // 2. OpenAI Responses (API key mode)
    let s = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .stream_multimodal(request(), msg_images.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(
        body["input"][2]["content"],
        json!([
            { "type": "input_text", "text": "again" },
            { "type": "input_image", "image_url": expected_data_url, "detail": "high" }
        ])
    );

    // 3. Anthropic Messages
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream_multimodal(request(), msg_images.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(
        body["messages"][2]["content"],
        json!([
            {
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/png",
                    "data": img.base64_data
                }
            },
            { "type": "text", "text": "again" }
        ])
    );

    // 4. Google Gemini
    let mut gem_req = request();
    gem_req.model = "gemini-2.5-flash".into();
    let s = adapter(Protocol::Gemini, format!("{base}/ok/v1"))
        .stream_multimodal(gem_req, msg_images, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    assert_eq!(
        body["contents"][2]["parts"],
        json!([
            { "text": "again" },
            {
                "inlineData": {
                    "mimeType": "image/png",
                    "data": img.base64_data
                }
            }
        ])
    );
}

#[tokio::test]
async fn multimodal_rejects_codex_oauth_invalid_mime_and_non_user_role() {
    let (base, mock) = spawn_mock().await;
    let img = sample_image_part("image/png", None);

    // Codex OAuth MUST refuse image parts unless separately verified (zero HTTP call made!).
    let err = match codex_adapter(format!("{base}/ok/v1"))
        .stream_multimodal(
            request(),
            vec![super::MessageImages {
                message_index: 0,
                images: vec![img.clone()],
            }],
            CancellationToken::new(),
        )
        .await
    {
        Ok(_) => panic!("expected Codex OAuth image rejection"),
        Err(e) => e,
    };
    assert_eq!(err.kind, ErrorKind::Invalid);
    assert!(err.message.contains("Codex"), "unexpected message: {}", err.message);
    assert!(mock.requests.lock().unwrap().is_empty(), "must not send HTTP request");

    // SVG / arbitrary MIME must be rejected.
    let svg_err = super::validate_message_images(
        &request().messages,
        &[super::MessageImages {
            message_index: 0,
            images: vec![sample_image_part("image/svg+xml", None)],
        }],
    )
    .unwrap_err();
    assert_eq!(svg_err.kind, ErrorKind::Invalid);

    // Attaching image to assistant message must be rejected.
    let role_err = super::validate_message_images(
        &request().messages,
        &[super::MessageImages {
            message_index: 1,
            images: vec![img],
        }],
    )
    .unwrap_err();
    assert_eq!(role_err.kind, ErrorKind::Invalid);

    // Out-of-bounds message index must be rejected.
    let oob_err = super::validate_message_images(
        &request().messages,
        &[super::MessageImages {
            message_index: 99,
            images: vec![sample_image_part("image/webp", Some("low"))],
        }],
    )
    .unwrap_err();
    assert_eq!(oob_err.kind, ErrorKind::Invalid);

    // Invalid base64 must be rejected.
    let b64_err = super::validate_message_images(
        &request().messages,
        &[super::MessageImages {
            message_index: 0,
            images: vec![super::ImagePart {
                mime_type: "image/png".into(),
                base64_data: "not-valid-base64!!!".into(),
                detail: None,
                asset_id: None,
            }],
        }],
    )
    .unwrap_err();
    assert_eq!(b64_err.kind, ErrorKind::Invalid);

    // Invalid detail hint must be rejected.
    let detail_err = super::validate_message_images(
        &request().messages,
        &[super::MessageImages {
            message_index: 0,
            images: vec![sample_image_part("image/jpeg", Some("ultra"))],
        }],
    )
    .unwrap_err();
    assert_eq!(detail_err.kind, ErrorKind::Invalid);
}

// Minimal valid 1x1 PNG, JPEG, and WebP byte headers/payloads for wire-format tests.
const MINIMAL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const MINIMAL_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x00, 0xFF, 0xD9,
];

const MINIMAL_WEBP: &[u8] = &[
    b'R', b'I', b'F', b'F', 0x1A, 0x00, 0x00, 0x00, b'W', b'E', b'B', b'P', b'V', b'P', b'8', b'L',
    0x0E, 0x00, 0x00, 0x00, 0x2F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00,
];

fn real_image_part(mime: &str, bytes: &[u8], detail: Option<&str>, id: &str) -> super::ImagePart {
    use base64::Engine;
    super::ImagePart {
        mime_type: mime.into(),
        base64_data: base64::engine::general_purpose::STANDARD.encode(bytes),
        detail: detail.map(str::to_owned),
        asset_id: Some(id.into()),
    }
}

#[tokio::test]
async fn chat_message_images_preserve_order_and_survive_tool_call_turn_2() {
    let (base, mock) = spawn_mock().await;
    let png = real_image_part("image/png", MINIMAL_PNG, Some("high"), "img-1");
    let jpg = real_image_part("image/jpeg", MINIMAL_JPEG, Some("low"), "img-2");
    let webp = real_image_part("image/webp", MINIMAL_WEBP, None, "img-3");

    let mut base_req = request();
    base_req.messages[0].images = vec![png.clone(), jpg.clone(), webp.clone()];
    base_req.messages.push(ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: vec![super::ToolCall {
            id: "call_img_1".into(),
            name: "mc_echo".into(),
            arguments: r#"{"ok":true}"#.into(),
        }],
        tool_call_id: None,
        tool_call_name: None,
        images: Vec::new(),
    });
    base_req.messages.push(ChatMessage {
        role: MessageRole::Tool,
        content: r#"{"echo":true}"#.into(),
        tool_calls: Vec::new(),
        tool_call_id: Some("call_img_1".into()),
        tool_call_name: Some("mc_echo".into()),
        images: Vec::new(),
    });

    // 1. OpenAI Chat turn 2 via `stream()` (no extra message_images vector!)
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1"))
        .stream(base_req.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    let parts = body["messages"][1]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0]["type"], "text");
    assert_eq!(parts[1]["image_url"]["url"], format!("data:image/png;base64,{}", png.base64_data));
    assert_eq!(parts[1]["image_url"]["detail"], "high");
    assert_eq!(parts[2]["image_url"]["url"], format!("data:image/jpeg;base64,{}", jpg.base64_data));
    assert_eq!(parts[2]["image_url"]["detail"], "low");
    assert_eq!(parts[3]["image_url"]["url"], format!("data:image/webp;base64,{}", webp.base64_data));

    // 2. OpenAI Responses turn 2 via `stream()`
    let s = adapter(Protocol::OpenAiResponses, format!("{base}/ok/v1"))
        .stream(base_req.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    let parts = body["input"][0]["content"].as_array().unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0]["type"], "input_text");
    assert_eq!(parts[1]["type"], "input_image");
    assert_eq!(parts[1]["image_url"], format!("data:image/png;base64,{}", png.base64_data));
    assert_eq!(parts[2]["image_url"], format!("data:image/jpeg;base64,{}", jpg.base64_data));
    assert_eq!(parts[3]["image_url"], format!("data:image/webp;base64,{}", webp.base64_data));

    // 3. Anthropic turn 2 via `stream()`
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1"))
        .stream(base_req.clone(), CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    let blocks = body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 4);
    assert_eq!(blocks[0]["source"]["media_type"], "image/png");
    assert_eq!(blocks[1]["source"]["media_type"], "image/jpeg");
    assert_eq!(blocks[2]["source"]["media_type"], "image/webp");
    assert_eq!(blocks[3]["type"], "text");

    // 4. Gemini turn 2 via `stream()`
    let mut gem_req = base_req.clone();
    gem_req.model = "gemini-2.5-pro".into();
    let s = adapter(Protocol::Gemini, format!("{base}/ok/v1"))
        .stream(gem_req, CancellationToken::new())
        .await
        .unwrap();
    collect(s).await;
    let body = mock.last().body;
    let parts = body["contents"][0]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0]["text"], "hi");
    assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
    assert_eq!(parts[2]["inlineData"]["mimeType"], "image/jpeg");
    assert_eq!(parts[3]["inlineData"]["mimeType"], "image/webp");

    // 5. Codex OAuth MUST reject images stored on ChatMessage.images even via `stream()`!
    let req_count_before = mock.requests.lock().unwrap().len();
    let codex_err = match codex_adapter(format!("{base}/ok/v1"))
        .stream(base_req, CancellationToken::new())
        .await
    {
        Ok(_) => panic!("expected Codex OAuth rejection for ChatMessage.images"),
        Err(e) => e,
    };
    assert_eq!(codex_err.kind, ErrorKind::Invalid);
    assert_eq!(
        mock.requests.lock().unwrap().len(),
        req_count_before,
        "must not send HTTP request on Codex OAuth rejection"
    );
}

const RESPONSES_REASONING: &[&str] = &[
    "event: response.reasoning_summary_part.added\ndata: {\"type\":\"response.reasoning_summary_part.added\",\"summary_index\":0,\"part\":{\"type\":\"summary_text\",\"text\":\"\"}}\n\n",
    "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Step 1\"}\n\n",
    "event: response.reasoning_summary_part.added\ndata: {\"type\":\"response.reasoning_summary_part.added\",\"summary_index\":1,\"part\":{\"type\":\"summary_text\",\"text\":\"\"}}\n\n",
    "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Step 2\"}\n\n",
    "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Answer\"}\n\n",
    "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":25,\"output_tokens_details\":{\"reasoning_tokens\":15}}}}\n\n",
];

const ANTHROPIC_REASONING: &[&str] = &[
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Let me think...\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_xyz\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Done.\"}}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":18}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
];

const GEMINI_REASONING: &[&str] = &[
    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gemini thought\",\"thought\":true},{\"text\":\"Result\"}]}}]}\n\n",
    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":20,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":12}}\n\n",
];

const OPENAI_CHAT_REASONING: &[&str] = &[
    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"DeepSeek step 1\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"Final\"}}]}\n\n",
    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":30,\"completion_tokens_details\":{\"reasoning_tokens\":20}}}\n\n",
    "data: [DONE]\n\n",
];

const OPENROUTER_REASONING: &[&str] = &[
    // Emits BOTH reasoning and reasoning_details in the same chunk; adapter must deduplicate!
    "data: {\"choices\":[{\"delta\":{\"reasoning\":\"Summary text\",\"reasoning_details\":[{\"type\":\"reasoning.summary\",\"summary\":\"Summary text\"},{\"type\":\"reasoning.encrypted\",\"data\":\"opaque\"}]}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
    "data: [DONE]\n\n",
];

#[tokio::test]
async fn reasoning_streams_across_all_four_protocols() {
    use crate::contract::ReasoningSummaryMode;
    let (base, mock) = spawn_mock().await;

    // 1. OpenAI Responses: concise -> "concise" on gpt-5.4, "auto" on o3, omitted on Off
    let mut req = request();
    req.model = "gpt-5.4".into();
    req.thinking = Some(ThinkingSetting::Effort { value: "medium".into() });
    req.reasoning_summary = ReasoningSummaryMode::Concise;
    let items = collect(
        adapter(Protocol::OpenAiResponses, format!("{base}/reasoning/v1"))
            .stream(req, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(mock.last().body["reasoning"], json!({"effort": "medium", "summary": "concise"}));
    assert_eq!(
        items,
        vec![
            Ok(StreamChunk::ReasoningDelta("Step 1".into())),
            Ok(StreamChunk::ReasoningDelta("\n\n".into())),
            Ok(StreamChunk::ReasoningDelta("Step 2".into())),
            delta("Answer"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 10,
                output_tokens: 25,
                reasoning_tokens: Some(15),
                duration_ms: None,
                tps: None,
            })),
        ]
    );

    let mut req_o3 = request();
    req_o3.model = "o3".into();
    req_o3.reasoning_summary = ReasoningSummaryMode::Concise;
    collect(
        adapter(Protocol::OpenAiResponses, format!("{base}/reasoning/v1"))
            .stream(req_o3, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(mock.last().body["reasoning"], json!({"summary": "auto"}));

    // 2. Anthropic: thinking_delta emitted without tools; display = summarized / omitted
    let mut req_ant = request();
    req_ant.thinking = Some(ThinkingSetting::Effort { value: "high".into() });
    req_ant.reasoning_summary = ReasoningSummaryMode::Detailed;
    let items = collect(
        adapter(Protocol::Anthropic, format!("{base}/reasoning/v1"))
            .stream(req_ant, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(mock.last().body["thinking"]["display"], "summarized");
    assert_eq!(
        items,
        vec![
            Ok(StreamChunk::ReasoningDelta("Let me think...".into())),
            delta("Done."),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 12,
                output_tokens: 18,
                ..Default::default()
            })),
        ]
    );

    let mut req_ant_off = request();
    req_ant_off.thinking = Some(ThinkingSetting::Effort { value: "low".into() });
    req_ant_off.reasoning_summary = ReasoningSummaryMode::Off;
    let items_off = collect(
        adapter(Protocol::Anthropic, format!("{base}/reasoning/v1"))
            .stream(req_ant_off, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(mock.last().body["thinking"]["display"], "omitted");
    assert!(!items_off
        .iter()
        .any(|c| matches!(c, Ok(StreamChunk::ReasoningDelta(_)))));

    // 3. Gemini: includeThoughts + thought parts + thoughtsTokenCount summed into output_tokens
    let mut req_gem = request();
    req_gem.model = "gemini-2.5-pro".into();
    req_gem.thinking = Some(ThinkingSetting::Budget { tokens: 2048 });
    req_gem.reasoning_summary = ReasoningSummaryMode::Concise;
    let items = collect(
        adapter(Protocol::Gemini, format!("{base}/reasoning/v1"))
            .stream(req_gem, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        mock.last().body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
    assert_eq!(
        items,
        vec![
            Ok(StreamChunk::ReasoningDelta("Gemini thought".into())),
            delta("Result"),
            delta("!"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 20,
                output_tokens: 17,
                reasoning_tokens: Some(12),
                duration_ms: None,
                tps: None,
            })),
        ]
    );

    // 4. OpenAI Chat: DeepSeek reasoning_content & OpenRouter deduplication
    let mut req_ds = request();
    req_ds.reasoning_summary = ReasoningSummaryMode::Detailed;
    let items = collect(
        adapter(Protocol::OpenAiChat, format!("{base}/reasoning/v1"))
            .stream(req_ds, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        items,
        vec![
            Ok(StreamChunk::ReasoningDelta("DeepSeek step 1".into())),
            delta("Final"),
            Ok(StreamChunk::Usage(Usage {
                input_tokens: 8,
                output_tokens: 30,
                reasoning_tokens: Some(20),
                duration_ms: None,
                tps: None,
            })),
        ]
    );

    let mut req_or = request();
    req_or.reasoning_summary = ReasoningSummaryMode::Concise;
    let items = collect(
        adapter(Protocol::OpenAiChat, format!("{base}/openrouter-reasoning/v1"))
            .stream(req_or, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        items,
        vec![
            Ok(StreamChunk::ReasoningDelta("Summary text".into())),
            delta("OK"),
        ]
    );
}

#[test]
fn gemini_schema_sanitizer_strips_unsupported_keywords_and_converts_const() {
    let raw = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "mode": { "type": "string", "const": "fast", "minLength": 1, "maxLength": 16 },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": { "name": { "type": "string", "maxLength": 80 } },
                    "required": ["name"]
                }
            }
        },
        "required": ["mode"]
    });
    let sanitized = super::gemini::sanitize_gemini_schema(&raw);
    assert!(sanitized.get("$schema").is_none());
    assert!(sanitized.get("additionalProperties").is_none());
    assert_eq!(sanitized["properties"]["mode"]["enum"], json!(["fast"]));
    assert!(sanitized["properties"]["mode"].get("const").is_none());
    assert!(sanitized["properties"]["mode"].get("minLength").is_none());
    assert!(sanitized["properties"]["items"]["items"]
        .get("additionalProperties")
        .is_none());
    assert_eq!(sanitized["required"], json!(["mode"]));
}
