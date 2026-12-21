//! OpenAI Responses protocol adapter (`POST {base}/responses`, `GET {base}/models`).
//! Supports both standard OpenAI Responses API (`AuthMode::ApiKey`) and
//! ChatGPT/Codex backend Responses (`AuthMode::CodexOAuth`).

use super::http::{bad_chunk, endpoint, error_message, get_json, parse_remote_models_for_auth, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{
    validate_message_images, ChatMessage, ChatRequest, ImagePart, MessageImages, ProviderAdapter,
    ProviderConfig, StreamChunk, ToolCall, TurnFinishReason,
};
use crate::contract::{
    AppError, AppResult, AuthMode, ErrorKind, MessageRole, ReasoningSummaryMode, RemoteModel,
    ThinkingSetting, Usage,
};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::{ACCEPT, USER_AGENT};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

pub const CODEX_CLIENT_VERSION: &str = "0.169.0";
pub const CODEX_USER_AGENT: &str = "codex_cli_rs/0.169.0";

/// Curated default models for ChatGPT/Codex OAuth providers.
pub const CODEX_DEFAULT_MODELS: &[&str] = &[
    "gpt-5.4",
    "gpt-5.3-codex",
    "gpt-5.2-codex",
    "gpt-5.1-codex-mini",
];

pub struct OpenAiResponsesAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
    continuation: Arc<Mutex<Option<Vec<Value>>>>,
}

impl OpenAiResponsesAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self {
            cfg,
            http,
            continuation: Arc::new(Mutex::new(None)),
        }
    }
}

fn build_input_items(
    req: &ChatRequest,
    continuation: Option<&[Value]>,
    images: &BTreeMap<usize, Vec<ImagePart>>,
) -> Vec<Value> {
    let mut input = Vec::new();
    let continuation_calls = continuation
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item.get("call_id").and_then(Value::as_str))
        .collect::<std::collections::HashSet<_>>();
    let mut used_continuation = false;

    for (idx, message) in req.messages.iter().enumerate() {
        if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
            let message_calls = message
                .tool_calls
                .iter()
                .map(|call| call.id.as_str())
                .collect::<std::collections::HashSet<_>>();
            let matches_continuation = !used_continuation
                && !continuation_calls.is_empty()
                && message_calls == continuation_calls;
            if matches_continuation {
                input.extend(continuation.unwrap_or_default().iter().cloned());
                used_continuation = true;
            } else {
                input.extend(message.tool_calls.iter().map(|call| {
                    json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": call.arguments,
                    })
                }));
            }
            continue;
        }
        if message.role == MessageRole::Tool {
            input.push(json!({
                "type": "function_call_output",
                "call_id": message.tool_call_id,
                "output": message.content,
            }));
            continue;
        }
        let content_type = if message.role == MessageRole::Assistant {
            "output_text"
        } else {
            "input_text"
        };
        let mut content = Vec::new();
        if !message.content.is_empty() || images.get(&idx).is_none_or(Vec::is_empty) {
            content.push(json!({ "type": content_type, "text": message.content }));
        }
        if message.role == MessageRole::User {
            if let Some(msg_imgs) = images.get(&idx) {
                for img in msg_imgs {
                    let mut part = json!({
                        "type": "input_image",
                        "image_url": format!("data:{};base64,{}", img.mime_type, img.base64_data),
                    });
                    if let Some(detail) = img.detail.as_deref() {
                        part["detail"] = json!(detail);
                    }
                    content.push(part);
                }
            }
        }
        input.push(json!({
            "type": "message",
            "role": message.role.as_str(),
            "content": content,
        }));
    }
    input
}

fn responses_reasoning_summary(model: &str, mode: ReasoningSummaryMode) -> Option<&'static str> {
    if mode == ReasoningSummaryMode::Off {
        return None;
    }
    let normalized = super::capabilities::normalize_model_id(model);
    if normalized == "gpt-5.3-codex-spark"
        || normalized.starts_with("gpt-5.3-codex-spark-")
        || !super::capabilities::is_openai_reasoning_model(&normalized)
    {
        return None;
    }
    match mode {
        ReasoningSummaryMode::Off => None,
        ReasoningSummaryMode::Detailed => Some("detailed"),
        ReasoningSummaryMode::Concise => {
            let supports_concise = normalized.starts_with("computer-use-preview")
                || normalized.starts_with("gpt-5.1")
                || normalized.starts_with("gpt-5.2")
                || normalized.starts_with("gpt-5.3")
                || normalized.starts_with("gpt-5.4")
                || normalized.starts_with("gpt-5.5")
                || normalized.starts_with("gpt-5.6")
                || normalized.starts_with("gpt-6");
            if supports_concise {
                Some("concise")
            } else {
                Some("auto")
            }
        }
    }
}

fn build_reasoning_object(req: &ChatRequest) -> Option<Value> {
    let mut reasoning = serde_json::Map::new();
    if let Some(ThinkingSetting::Effort { value }) = &req.thinking {
        reasoning.insert("effort".to_owned(), json!(value));
    }
    if let Some(summary) = responses_reasoning_summary(&req.model, req.reasoning_summary) {
        reasoning.insert("summary".to_owned(), json!(summary));
    }
    if reasoning.is_empty() {
        None
    } else {
        Some(Value::Object(reasoning))
    }
}

fn request_body(
    req: &ChatRequest,
    auth_mode: AuthMode,
    continuation: Option<&[Value]>,
    images: &BTreeMap<usize, Vec<ImagePart>>,
) -> Value {
    let input = build_input_items(req, continuation, images);
    let system = req.system.as_deref().filter(|s| !s.is_empty());
    let reasoning = build_reasoning_object(req);
    match auth_mode {
        AuthMode::CodexOAuth => {
            let mut body = json!({
                "model": req.model,
                "instructions": system.unwrap_or("You are a helpful assistant."),
                "input": input,
                "stream": true,
                "store": false,
            });
            if let Some(reasoning) = reasoning {
                body["reasoning"] = reasoning;
            }
            if !req.tools.is_empty() {
                body["tools"] = json!(req
                    .tools
                    .iter()
                    .map(|tool| json!({
                        "type": "function",
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                        "strict": false,
                    }))
                    .collect::<Vec<_>>());
                body["tool_choice"] = json!("auto");
            }
            body
        }
        AuthMode::ApiKey => {
            let mut body = json!({
                "model": req.model,
                "input": input,
                "stream": true,
            });
            if let Some(instructions) = system {
                body["instructions"] = json!(instructions);
            }
            if let Some(t) = req.temperature {
                body["temperature"] = json!(t);
            }
            if let Some(n) = req.max_tokens {
                body["max_output_tokens"] = json!(n);
            }
            if let Some(reasoning) = reasoning {
                body["reasoning"] = reasoning;
            }
            if !req.tools.is_empty() {
                body["tools"] = json!(req
                    .tools
                    .iter()
                    .map(|tool| json!({
                        "type": "function",
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                        "strict": false,
                    }))
                    .collect::<Vec<_>>());
                body["tool_choice"] = json!("auto");
            }
            body
        }
    }
}

struct PendingFunctionCall {
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
}

struct ResponsesStream {
    usage: Option<Usage>,
    continuation: Arc<Mutex<Option<Vec<Value>>>>,
    track_tools: bool,
    emit_reasoning: bool,
    has_reasoning_part: bool,
    completion_emitted: bool,
    pending_calls: std::collections::BTreeMap<usize, PendingFunctionCall>,
    completed_items: Vec<Value>,
}

impl SseHandler for ResponsesStream {
    fn on_event(&mut self, ev: SseEvent) -> AppResult<Flow> {
        let data = ev.data.trim();
        if data == "[DONE]" {
            return Ok(Flow::done());
        }
        if data.is_empty() {
            return Ok(Flow::default());
        }
        let v: Value = serde_json::from_str(data).map_err(|e| bad_chunk(&e, data))?;
        let kind = v
            .get("type")
            .and_then(Value::as_str)
            .or(ev.event.as_deref())
            .unwrap_or("");

        match kind {
            "response.output_text.delta" => {
                let mut flow = Flow::default();
                if let Some(text) = v.get("delta").and_then(Value::as_str) {
                    if !text.is_empty() {
                        flow.chunks.push(StreamChunk::Delta(text.to_owned()));
                    }
                }
                Ok(flow)
            }
            "response.reasoning_summary_part.added" => {
                let mut flow = Flow::default();
                if self.emit_reasoning && self.has_reasoning_part {
                    flow.chunks
                        .push(StreamChunk::ReasoningDelta("\n\n".to_owned()));
                }
                Ok(flow)
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let mut flow = Flow::default();
                if self.emit_reasoning {
                    if let Some(text) = v.get("delta").and_then(Value::as_str) {
                        if !text.is_empty() {
                            self.has_reasoning_part = true;
                            flow.chunks
                                .push(StreamChunk::ReasoningDelta(text.to_owned()));
                        }
                    }
                }
                Ok(flow)
            }
            "response.output_item.added" if self.track_tools => {
                let mut flow = Flow::default();
                if let Some(item) = v.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let idx = v.get("output_index").and_then(Value::as_u64).unwrap_or(self.pending_calls.len() as u64) as usize;
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .or_else(|| item.get("id").and_then(Value::as_str))
                            .unwrap_or_default()
                            .to_owned();
                        let name = item.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
                        if !call_id.is_empty() && !name.is_empty() {
                            flow.chunks.push(StreamChunk::ToolCallStart {
                                id: call_id.clone(),
                                name: name.clone(),
                            });
                        }
                        self.pending_calls.insert(
                            idx,
                            PendingFunctionCall {
                                item_id: item.get("id").and_then(Value::as_str).unwrap_or_default().to_owned(),
                                call_id,
                                name,
                                arguments: item.get("arguments").and_then(Value::as_str).unwrap_or_default().to_owned(),
                            },
                        );
                    }
                }
                Ok(flow)
            }
            "response.function_call_arguments.delta" if self.track_tools => {
                if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                    let target_idx = v
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .or_else(|| {
                            let item_id = v.get("item_id").and_then(Value::as_str)?;
                            self.pending_calls
                                .iter()
                                .find(|(_, call)| call.item_id == item_id || call.call_id == item_id)
                                .map(|(idx, _)| *idx)
                        });
                    if let Some(idx) = target_idx {
                        if let Some(entry) = self.pending_calls.get_mut(&idx) {
                            entry.arguments.push_str(delta);
                        }
                    }
                }
                Ok(Flow::default())
            }
            "response.function_call_arguments.done" if self.track_tools => {
                if let Some(args) = v.get("arguments").and_then(Value::as_str) {
                    let target_idx = v
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .or_else(|| {
                            let item_id = v.get("item_id").and_then(Value::as_str)?;
                            self.pending_calls
                                .iter()
                                .find(|(_, call)| call.item_id == item_id || call.call_id == item_id)
                                .map(|(idx, _)| *idx)
                        });
                    if let Some(idx) = target_idx {
                        if let Some(entry) = self.pending_calls.get_mut(&idx) {
                            entry.arguments = args.to_owned();
                        }
                    }
                }
                Ok(Flow::default())
            }
            "response.output_item.done" if self.track_tools => {
                if let Some(item) = v.get("item") {
                    self.completed_items.push(item.clone());
                }
                Ok(Flow::default())
            }
            "response.completed" => {
                if let Some(status) = v.pointer("/response/status").and_then(Value::as_str) {
                    if status == "failed" {
                        let err = v
                            .pointer("/response/error")
                            .or_else(|| v.get("error"))
                            .unwrap_or(&v);
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            format!("stream error: {}", error_message(err)),
                        ));
                    }
                    if status == "incomplete" {
                        if self.track_tools && !self.completion_emitted {
                            self.completion_emitted = true;
                            return Ok(Flow {
                                chunks: vec![StreamChunk::TurnComplete(TurnFinishReason::Length)],
                                done: true,
                            });
                        }
                        return Ok(Flow::done());
                    }
                }
                if let Some(u) = v.pointer("/response/usage").filter(|u| u.is_object()) {
                    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                    let reasoning_tokens = u
                        .pointer("/output_tokens_details/reasoning_tokens")
                        .and_then(Value::as_u64)
                        .filter(|&v| v > 0);
                    self.usage = Some(Usage {
                        input_tokens: n("input_tokens"),
                        output_tokens: n("output_tokens"),
                        reasoning_tokens,
                        duration_ms: None,
                        tps: None,
                    });
                }
                let mut flow = Flow::default();
                if self.track_tools {
                    let response_output = v
                        .pointer("/response/output")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let output = if !response_output.is_empty() {
                        response_output
                    } else if !self.completed_items.is_empty() {
                        std::mem::take(&mut self.completed_items)
                    } else {
                        self.pending_calls
                            .values()
                            .map(|call| {
                                json!({
                                    "type": "function_call",
                                    "call_id": call.call_id,
                                    "name": call.name,
                                    "arguments": call.arguments,
                                })
                            })
                            .collect()
                    };
                    let calls = output.iter().filter(|item| {
                        item.get("type").and_then(Value::as_str) == Some("function_call")
                    });
                    let mut found = false;
                    for item in calls {
                        found = true;
                        flow.chunks.push(StreamChunk::ToolCall(ToolCall {
                            id: item
                                .get("call_id")
                                .and_then(Value::as_str)
                                .or_else(|| item.get("id").and_then(Value::as_str))
                                .unwrap_or_default()
                                .to_owned(),
                            name: item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            arguments: item
                                .get("arguments")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    item.get("arguments")
                                        .map(Value::to_string)
                                        .unwrap_or_default()
                                }),
                        }));
                    }
                    if found {
                        if let Ok(mut continuation) = self.continuation.lock() {
                            *continuation = Some(output);
                        }
                    } else if let Ok(mut continuation) = self.continuation.lock() {
                        *continuation = None;
                    }
                    flow.chunks.push(StreamChunk::TurnComplete(if found {
                        TurnFinishReason::ToolCalls
                    } else {
                        TurnFinishReason::Stop
                    }));
                    self.completion_emitted = true;
                }
                flow.done = true;
                Ok(flow)
            }
            "response.incomplete" => {
                if self.track_tools && !self.completion_emitted {
                    return Ok(Flow {
                        chunks: vec![StreamChunk::TurnComplete(TurnFinishReason::Length)],
                        done: true,
                    });
                }
                Ok(Flow::done())
            }
            "response.failed" => {
                let err = v
                    .pointer("/response/error")
                    .or_else(|| v.get("error"))
                    .unwrap_or(&v);
                Err(AppError::new(
                    ErrorKind::Provider,
                    format!("stream error: {}", error_message(err)),
                ))
            }
            "error" => {
                let err = v.get("error").unwrap_or(&v);
                Err(AppError::new(
                    ErrorKind::Provider,
                    format!("stream error: {}", error_message(err)),
                ))
            }
            _ => {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        format!("stream error: {}", error_message(err)),
                    ));
                }
                Ok(Flow::default())
            }
        }
    }

    fn on_end(&mut self) -> Vec<StreamChunk> {
        self.usage
            .take()
            .map(StreamChunk::Usage)
            .into_iter()
            .collect()
    }
}

fn merge_message_images(
    messages: &[ChatMessage],
    extra: &[MessageImages],
) -> AppResult<BTreeMap<usize, Vec<ImagePart>>> {
    let mut combined: Vec<MessageImages> = messages
        .iter()
        .enumerate()
        .filter(|(_, msg)| !msg.images.is_empty())
        .map(|(idx, msg)| MessageImages {
            message_index: idx,
            images: msg.images.clone(),
        })
        .collect();
    combined.extend_from_slice(extra);
    validate_message_images(messages, &combined)
}

#[async_trait]
impl ProviderAdapter for OpenAiResponsesAdapter {
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        self.stream_multimodal(req, Vec::new(), cancel).await
    }

    async fn stream_multimodal(
        &self,
        req: ChatRequest,
        message_images: Vec<MessageImages>,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        let images = merge_message_images(&req.messages, &message_images)?;
        if !images.is_empty() && self.cfg.auth_mode == AuthMode::CodexOAuth {
            // Do NOT assume Codex OAuth subscription channel supports input_image
            // merely because the public OpenAI Responses API does.
            return Err(AppError::invalid(
                "ChatGPT / Codex 订阅通道的图像输入协议尚未验证，已阻止发送图片；请切换到已验证视觉能力的官方 API 模型（未假装已读图）",
            ));
        }
        let mut builder = self
            .http
            .post(endpoint(&self.cfg.base_url, "responses"))
            .bearer_auth(&self.cfg.api_key)
            .header(ACCEPT, "text/event-stream");

        if self.cfg.auth_mode == AuthMode::CodexOAuth {
            builder = builder
                .header("originator", "codex_cli_rs")
                .header(USER_AGENT, CODEX_USER_AGENT);
            if let Some(account_id) = self.cfg.account_id.as_deref().filter(|s| !s.is_empty()) {
                builder = builder.header("chatgpt-account-id", account_id);
            }
        }

        let continuation = self
            .continuation
            .lock()
            .map_err(|_| AppError::internal("Responses continuation lock poisoned"))?
            .clone();
        builder = builder.json(&request_body(
            &req,
            self.cfg.auth_mode,
            continuation.as_deref(),
            &images,
        ));
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(
                resp,
                cancel,
                ResponsesStream {
                    usage: None,
                    continuation: self.continuation.clone(),
                    track_tools: !req.tools.is_empty(),
                    emit_reasoning: req.reasoning_summary != ReasoningSummaryMode::Off,
                    has_reasoning_part: false,
                    completion_emitted: false,
                    pending_calls: std::collections::BTreeMap::new(),
                    completed_items: Vec::new(),
                },
            )),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        if self.cfg.auth_mode == AuthMode::CodexOAuth {
            let url = format!(
                "{}?client_version={CODEX_CLIENT_VERSION}",
                endpoint(&self.cfg.base_url, "models")
            );
            let mut builder = self
                .http
                .get(url)
                .bearer_auth(&self.cfg.api_key)
                .header(ACCEPT, "application/json")
                .header("originator", "codex_cli_rs")
                .header(USER_AGENT, CODEX_USER_AGENT);
            if let Some(account_id) = self.cfg.account_id.as_deref().filter(|s| !s.is_empty()) {
                builder = builder.header("chatgpt-account-id", account_id);
            }
            let v = get_json(builder).await?;
            return parse_remote_models_for_auth(&v, AuthMode::CodexOAuth);
        }
        let v = get_json(
            self.http
                .get(endpoint(&self.cfg.base_url, "models"))
                .bearer_auth(&self.cfg.api_key),
        )
        .await?;
        parse_remote_models_for_auth(&v, self.cfg.auth_mode)
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    fn sse(payload: Value) -> SseEvent {
        SseEvent {
            event: None,
            data: payload.to_string(),
        }
    }

    #[test]
    fn responses_stream_emits_tool_call_start_on_output_item_added() {
        let mut handler = ResponsesStream {
            usage: None,
            continuation: Arc::new(Mutex::new(None)),
            track_tools: true,
            emit_reasoning: false,
            has_reasoning_part: false,
            completion_emitted: false,
            pending_calls: std::collections::BTreeMap::new(),
            completed_items: Vec::new(),
        };
        let added = handler
            .on_event(sse(json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "id": "fc_1",
                    "type": "function_call",
                    "call_id": "call_resp_1",
                    "name": "mc_artifact_create",
                    "arguments": ""
                }
            })))
            .unwrap();
        assert_eq!(
            added.chunks,
            vec![StreamChunk::ToolCallStart {
                id: "call_resp_1".into(),
                name: "mc_artifact_create".into(),
            }]
        );
        let delta = handler
            .on_event(sse(json!({
                "type": "response.function_call_arguments.delta",
                "output_index": 0,
                "delta": "{\"type\":\"markdown\"}"
            })))
            .unwrap();
        assert!(delta.chunks.is_empty());
    }
}
