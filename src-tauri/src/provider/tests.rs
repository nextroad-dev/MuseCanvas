//! Adapter tests against a local axum mock server serving canned SSE.
//! No real keys, no internet.

use super::{adapter_for, ChatMessage, ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppResult, AuthMode, ErrorKind, MessageRole, Protocol, RemoteModel, Usage};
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

const OPENAI_SLOW: &[&str] = &["data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"first\"}}]}\n\n"];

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

const RESPONSES_SLOW: &[&str] = &[
    "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"first\"}\n\n",
];

// ---------------------------------------------------------------- mock server

#[derive(Debug, Clone)]
struct Captured {
    path: String,
    headers: HeaderMap,
    body: Value,
}

#[derive(Clone, Default)]
struct Mock {
    requests: Arc<Mutex<Vec<Captured>>>,
}

impl Mock {
    fn last(&self) -> Captured {
        self.requests.lock().unwrap().last().cloned().expect("no request captured")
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
    Response::builder().header(header::CONTENT_TYPE, "text/event-stream").body(body).unwrap()
}

fn json_response(status: StatusCode, v: Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(v.to_string()))
        .unwrap()
}

fn openai_error(status: StatusCode, msg: &str) -> Response {
    json_response(status, json!({"error": {"message": msg, "type": "invalid_request_error"}}))
}

fn anthropic_error(status: StatusCode, kind: &str, msg: &str) -> Response {
    json_response(status, json!({"type": "error", "error": {"type": kind, "message": msg}}))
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
        headers: headers.clone(),
        body: serde_json::from_str(&body).unwrap_or(Value::Null),
    });
    let mut parts = path.trim_start_matches('/').splitn(3, '/');
    let scenario = parts.next().unwrap_or("");
    let _v1 = parts.next();
    let endpoint = parts.next().unwrap_or("");
    let anthropic = headers.contains_key("anthropic-version");

    match (endpoint, scenario) {
        ("chat/completions", "ok") => sse(OPENAI_OK, false),
        ("chat/completions", "midfail") => sse(OPENAI_MIDFAIL, false),
        ("chat/completions", "slow") => sse(OPENAI_SLOW, true),
        ("chat/completions", "unauth") => openai_error(StatusCode::UNAUTHORIZED, "Incorrect API key provided"),
        ("chat/completions", "ratelimit") => openai_error(StatusCode::TOO_MANY_REQUESTS, "Rate limit reached"),
        ("chat/completions", "badreq") => openai_error(StatusCode::BAD_REQUEST, &"x".repeat(5000)),
        ("messages", "ok") => sse(ANTHROPIC_OK, false),
        ("messages", "midfail") => sse(ANTHROPIC_MIDFAIL, false),
        ("messages", "slow") => sse(ANTHROPIC_SLOW, true),
        ("messages", "unauth") => anthropic_error(StatusCode::UNAUTHORIZED, "authentication_error", "invalid x-api-key"),
        ("messages", "ratelimit") => {
            anthropic_error(StatusCode::TOO_MANY_REQUESTS, "rate_limit_error", "Number of requests exceeded")
        }
        ("messages", "badreq") => anthropic_error(StatusCode::BAD_REQUEST, "invalid_request_error", "model: not found"),
        ("responses", "ok") => sse(RESPONSES_OK, false),
        ("responses", "midfail") => sse(RESPONSES_MIDFAIL, false),
        ("responses", "slow") => sse(RESPONSES_SLOW, true),
        ("responses", "unauth") => openai_error(StatusCode::UNAUTHORIZED, "Invalid token"),
        ("responses", "ratelimit") => openai_error(StatusCode::TOO_MANY_REQUESTS, "Rate limit reached"),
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
        ("models", "ok") => json_response(
            StatusCode::OK,
            json!({"object": "list", "data": [{"id": "gpt-4o", "object": "model"}, {"id": "gpt-4o-mini", "object": "model"}]}),
        ),
        ("models", "unauth") if anthropic => {
            anthropic_error(StatusCode::FORBIDDEN, "permission_error", "key lacks permission")
        }
        ("models", "unauth") => openai_error(StatusCode::UNAUTHORIZED, "Incorrect API key provided"),
        ("models", "html") => Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from("<html>bad gateway</html>"))
            .unwrap(),
        _ => Response::builder().status(StatusCode::NOT_FOUND).body(Body::empty()).unwrap(),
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
            ChatMessage { role: MessageRole::User, content: "hi".into() },
            ChatMessage { role: MessageRole::Assistant, content: "hello".into() },
            ChatMessage { role: MessageRole::User, content: "again".into() },
        ],
        temperature: None,
        max_tokens: None,
    }
}

async fn collect(s: BoxStream<'static, AppResult<StreamChunk>>) -> Vec<AppResult<StreamChunk>> {
    tokio::time::timeout(Duration::from_secs(10), s.collect::<Vec<_>>()).await.expect("stream did not finish")
}

fn delta(s: &str) -> AppResult<StreamChunk> {
    Ok(StreamChunk::Delta(s.into()))
}

async fn stream_error(protocol: Protocol, base: String) -> crate::contract::AppError {
    match adapter(protocol, base).stream(request(), CancellationToken::new()).await {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    }
}

/// The slow scenario sends one delta and then never finishes; cancelling must end
/// the stream promptly without an error item.
async fn assert_cancel_ends_stream(protocol: Protocol, base: String) {
    let cancel = CancellationToken::new();
    let mut s = adapter(protocol, base).stream(request(), cancel.clone()).await.unwrap();
    assert_eq!(s.next().await, Some(delta("first")));
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        trigger.cancel();
    });
    let rest = tokio::time::timeout(Duration::from_secs(2), s.collect::<Vec<_>>()).await.expect("cancel was not honoured");
    assert!(rest.is_empty(), "unexpected items after cancel: {rest:?}");
}

// ---------------------------------------------------------------- OpenAI

#[tokio::test]
async fn openai_streams_deltas_and_usage() {
    let (base, mock) = spawn_mock().await;
    // trailing slash must be tolerated
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1/")).stream(request(), CancellationToken::new()).await;
    let items = collect(s.unwrap()).await;
    assert_eq!(
        items,
        vec![delta("Hello"), delta(" wörld"), Ok(StreamChunk::Usage(Usage { input_tokens: 12, output_tokens: 3 }))]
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
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1")).stream(req, CancellationToken::new()).await;
    collect(s.unwrap()).await;
    let body = mock.last().body;
    assert_eq!(body["temperature"], 0.5);
    assert_eq!(body["max_tokens"], 100);
    assert_eq!(body["messages"][0]["role"], "user");
}

#[tokio::test]
async fn openai_http_errors_are_classified() {
    let (base, _mock) = spawn_mock().await;
    let e = stream_error(Protocol::OpenAiChat, format!("{base}/unauth/v1")).await;
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("Incorrect API key provided"), "{}", e.message);
    assert!(!e.message.contains("sk-test"));

    let e = stream_error(Protocol::OpenAiChat, format!("{base}/ratelimit/v1")).await;
    assert_eq!(e.kind, ErrorKind::RateLimit);
    assert!(e.message.contains("Rate limit reached"), "{}", e.message);

    let e = stream_error(Protocol::OpenAiChat, format!("{base}/badreq/v1")).await;
    assert_eq!(e.kind, ErrorKind::Provider);
    assert!(e.message.starts_with("HTTP 400: xxx"), "{}", e.message);
    assert!(e.message.chars().count() < 400, "message not truncated");
}

#[tokio::test]
async fn openai_mid_stream_error_ends_stream() {
    let (base, _mock) = spawn_mock().await;
    let s = adapter(Protocol::OpenAiChat, format!("{base}/midfail/v1")).stream(request(), CancellationToken::new()).await;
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
    let models = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1")).list_models().await.unwrap();
    assert_eq!(
        models,
        vec![
            RemoteModel { remote_id: "gpt-4o".into(), name: "gpt-4o".into() },
            RemoteModel { remote_id: "gpt-4o-mini".into(), name: "gpt-4o-mini".into() },
        ]
    );
    let req = mock.last();
    assert_eq!(req.path, "/ok/v1/models");
    assert_eq!(req.headers.get("authorization").unwrap(), "Bearer sk-test");

    let e = adapter(Protocol::OpenAiChat, format!("{base}/unauth/v1")).list_models().await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    let e = adapter(Protocol::OpenAiChat, format!("{base}/html/v1")).list_models().await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Provider);
    assert_eq!(e.message, "HTTP 502: <html>bad gateway</html>");
}

// ---------------------------------------------------------------- Anthropic

#[tokio::test]
async fn anthropic_streams_deltas_and_usage() {
    let (base, mock) = spawn_mock().await;
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1/")).stream(request(), CancellationToken::new()).await;
    let items = collect(s.unwrap()).await;
    assert_eq!(
        items,
        vec![delta("Hi"), delta(" thére"), Ok(StreamChunk::Usage(Usage { input_tokens: 25, output_tokens: 15 }))]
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
    let s = adapter(Protocol::Anthropic, format!("{base}/ok/v1")).stream(req, CancellationToken::new()).await;
    collect(s.unwrap()).await;
    let body = mock.last().body;
    assert_eq!(body["temperature"], 0.25);
    assert_eq!(body["max_tokens"], 64);
    assert!(body.get("system").is_none());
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
    assert_eq!(e.message, "HTTP 400: model: not found (invalid_request_error)");
}

#[tokio::test]
async fn anthropic_mid_stream_error_ends_stream() {
    let (base, _mock) = spawn_mock().await;
    let s = adapter(Protocol::Anthropic, format!("{base}/midfail/v1")).stream(request(), CancellationToken::new()).await;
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
    let models = adapter(Protocol::Anthropic, format!("{base}/ok/v1")).list_models().await.unwrap();
    assert_eq!(
        models,
        vec![
            RemoteModel { remote_id: "claude-a".into(), name: "Claude A".into() },
            RemoteModel { remote_id: "claude-b".into(), name: "claude-b".into() },
        ]
    );
    let req = mock.last();
    assert_eq!(req.headers.get("x-api-key").unwrap(), "sk-test");
    assert_eq!(req.headers.get("anthropic-version").unwrap(), "2023-06-01");

    let e = adapter(Protocol::Anthropic, format!("{base}/unauth/v1")).list_models().await.unwrap_err();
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
        let e = adapter(protocol, format!("http://{addr}/v1")).list_models().await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Network, "{e:?}");
    }
}

#[tokio::test]
async fn cancel_before_response_yields_empty_stream() {
    let (base, _mock) = spawn_mock().await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let s = adapter(Protocol::OpenAiChat, format!("{base}/ok/v1")).stream(request(), cancel).await.unwrap();
    assert!(collect(s).await.is_empty());
}

#[test]
fn unsupported_protocols_are_rejected() {
    let r = adapter_for(
        ProviderConfig {
            protocol: Protocol::Gemini,
            base_url: "http://x".into(),
            api_key: "k".into(),
            auth_mode: AuthMode::ApiKey,
            account_id: None,
        },
        client(),
    );
    assert_eq!(r.err().map(|e| e.kind), Some(ErrorKind::Invalid));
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
            Ok(StreamChunk::Usage(Usage { input_tokens: 18, output_tokens: 7 })),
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
async fn codex_oauth_responses_headers_body_and_curated_models() {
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
            Ok(StreamChunk::Usage(Usage { input_tokens: 18, output_tokens: 7 })),
        ]
    );

    let cap = mock.last();
    assert_eq!(cap.path, "/ok/v1/responses");
    assert_eq!(cap.headers.get("authorization").unwrap(), "Bearer codex-access-token");
    assert_eq!(cap.headers.get("originator").unwrap(), "codex_cli_rs");
    assert_eq!(cap.headers.get("chatgpt-account-id").unwrap(), "acct_test_123");
    assert_eq!(cap.body["instructions"], "You are a helpful assistant.");
    assert_eq!(cap.body["store"], false);
    assert!(cap.body.get("temperature").is_none());
    assert!(cap.body.get("max_output_tokens").is_none());

    let req_count_before = mock.requests.lock().unwrap().len();
    let models = codex_adapter(format!("{base}/ok/v1")).list_models().await.unwrap();
    let req_count_after = mock.requests.lock().unwrap().len();
    assert_eq!(req_count_before, req_count_after, "CodexOAuth should not call /models");
    assert_eq!(
        models.iter().map(|m| m.remote_id.as_str()).collect::<Vec<_>>(),
        vec!["gpt-5.4", "gpt-5.3-codex", "gpt-5.2-codex", "gpt-5.1-codex-mini"]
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
