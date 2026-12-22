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
    use crate::contract::Protocol;
    use super::super::ToolDefinition;
    use tokio_util::sync::CancellationToken;

    fn sse(payload: Value) -> SseEvent {
        SseEvent {
            event: None,
            data: payload.to_string(),
        }
    }

    fn responses_req(model: &str) -> ChatRequest {
        ChatRequest {
            model: model.into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: ReasoningSummaryMode::Off,
        }
    }

    fn msg(role: MessageRole, content: &str) -> ChatMessage {
        ChatMessage {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }
    }

    fn image(detail: Option<&str>) -> ImagePart {
        ImagePart {
            mime_type: "image/png".into(),
            base64_data: "aGVsbG8=".into(),
            detail: detail.map(str::to_owned),
            asset_id: None,
        }
    }

    fn handler(track_tools: bool, emit_reasoning: bool) -> ResponsesStream {
        ResponsesStream {
            usage: None,
            continuation: Arc::new(Mutex::new(None)),
            track_tools,
            emit_reasoning,
            has_reasoning_part: false,
            completion_emitted: false,
            pending_calls: std::collections::BTreeMap::new(),
            completed_items: Vec::new(),
        }
    }

    fn poison_continuation(cont: &Arc<Mutex<Option<Vec<Value>>>>) {
        let cloned = cont.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = cloned.lock().unwrap();
            panic!("poison continuation lock");
        }));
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

    #[test]
    fn reasoning_summary_modes_and_request_body_edges() {
        assert_eq!(
            responses_reasoning_summary("gpt-5.4", ReasoningSummaryMode::Off),
            None
        );
        assert_eq!(
            responses_reasoning_summary("gpt-5.3-codex-spark", ReasoningSummaryMode::Concise),
            None
        );
        assert_eq!(
            responses_reasoning_summary("gpt-5.3-codex-spark-2026", ReasoningSummaryMode::Detailed),
            None
        );
        assert_eq!(
            responses_reasoning_summary("gpt-4o", ReasoningSummaryMode::Detailed),
            None
        );
        assert_eq!(
            responses_reasoning_summary("models/gpt-5.4", ReasoningSummaryMode::Detailed),
            Some("detailed")
        );
        for model in ["gpt-5.1", "gpt-5.2", "gpt-5.3", "gpt-5.4"] {
            assert_eq!(
                responses_reasoning_summary(model, ReasoningSummaryMode::Concise),
                Some("concise"),
                "{model}"
            );
        }
        // Models outside the recognized OpenAI reasoning series get no summary.
        assert_eq!(
            responses_reasoning_summary("gpt-5.5", ReasoningSummaryMode::Concise),
            None
        );
        assert_eq!(
            responses_reasoning_summary("gpt-5.6", ReasoningSummaryMode::Concise),
            None
        );
        assert_eq!(
            responses_reasoning_summary("o3-mini", ReasoningSummaryMode::Concise),
            Some("auto")
        );
        assert_eq!(
            responses_reasoning_summary("gpt-5", ReasoningSummaryMode::Concise),
            Some("auto")
        );

        let mut req = responses_req("gpt-5.4");
        req.system = Some("sys".into());
        req.messages = vec![
            msg(MessageRole::System, "system role"),
            msg(MessageRole::User, "hi"),
            ChatMessage {
                role: MessageRole::Assistant,
                content: "plan".into(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "mc_web_search".into(),
                    arguments: "{}".into(),
                }],
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::Tool,
                content: "output".into(),
                tool_calls: Vec::new(),
                tool_call_id: Some("call_1".into()),
                tool_call_name: None,
                images: Vec::new(),
            },
            msg(MessageRole::Assistant, "final"),
        ];
        let mut images = BTreeMap::new();
        images.insert(1usize, vec![image(None)]);
        let mut without_system = responses_req("gpt-5.4");
        without_system.temperature = Some(0.25);
        without_system.max_tokens = Some(256);
        without_system.thinking = Some(ThinkingSetting::Effort { value: "high".into() });
        without_system.reasoning_summary = ReasoningSummaryMode::Detailed;
        let body = request_body(&without_system, AuthMode::ApiKey, None, &BTreeMap::new());
        assert!(body.get("instructions").is_none());
        assert_eq!(body["temperature"], json!(0.25));
        assert_eq!(body["max_output_tokens"], json!(256));
        assert_eq!(
            body["reasoning"],
            json!({"effort": "high", "summary": "detailed"})
        );

        let body = request_body(&req, AuthMode::ApiKey, None, &images);
        assert_eq!(body["instructions"], json!("sys"));
        assert_eq!(
            body["input"][0],
            json!({"type": "message", "role": "system", "content": [{"type": "input_text", "text": "system role"}]})
        );
        assert_eq!(
            body["input"][1],
            json!({"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "hi"},
                {"type": "input_image", "image_url": "data:image/png;base64,aGVsbG8="}
            ]})
        );
        assert_eq!(
            body["input"][2],
            json!({
                "type": "function_call",
                "call_id": "call_1",
                "name": "mc_web_search",
                "arguments": "{}"
            })
        );
        assert_eq!(
            body["input"][3],
            json!({"type": "function_call_output", "call_id": "call_1", "output": "output"})
        );
        assert_eq!(
            body["input"][4],
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "final"}]})
        );

        // Empty user content with an image omits the empty text part.
        let mut empty_user = responses_req("gpt-4o");
        empty_user.messages = vec![msg(MessageRole::User, "")];
        let mut empty_images = BTreeMap::new();
        empty_images.insert(0usize, vec![image(Some("high"))]);
        let body = request_body(&empty_user, AuthMode::ApiKey, None, &empty_images);
        assert_eq!(
            body["input"][0]["content"],
            json!([{"type": "input_image", "image_url": "data:image/png;base64,aGVsbG8=", "detail": "high"}])
        );

        // Continuation is used only once for matching assistant tool calls.
        let continuation = vec![json!({
            "type": "function_call",
            "call_id": "call_1",
            "name": "f",
            "arguments": "{}"
        })];
        let two_turns = ChatRequest {
            messages: vec![
                ChatMessage {
                    role: MessageRole::Assistant,
                    content: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "call_1".into(),
                        name: "f".into(),
                        arguments: "{}".into(),
                    }],
                    tool_call_id: None,
                    tool_call_name: None,
                    images: Vec::new(),
                },
                msg(MessageRole::User, "next"),
                ChatMessage {
                    role: MessageRole::Assistant,
                    content: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "call_1".into(),
                        name: "f".into(),
                        arguments: "{}".into(),
                    }],
                    tool_call_id: None,
                    tool_call_name: None,
                    images: Vec::new(),
                },
            ],
            ..responses_req("gpt-5.4")
        };
        let body = request_body(&two_turns, AuthMode::ApiKey, Some(&continuation), &BTreeMap::new());
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0], continuation[0]);
        assert_eq!(input[2]["type"], json!("function_call"));
        assert_eq!(input[2]["call_id"], json!("call_1"));

        // Codex OAuth default instructions, tools, and system override.
        let mut codex = responses_req("gpt-5.4");
        codex.tools = vec![ToolDefinition {
            name: "mc_tool".into(),
            description: "desc".into(),
            parameters: json!({"type": "object"}),
        }];
        codex.thinking = Some(ThinkingSetting::Effort { value: "low".into() });
        codex.reasoning_summary = ReasoningSummaryMode::Concise;
        let body = request_body(&codex, AuthMode::CodexOAuth, None, &BTreeMap::new());
        assert_eq!(body["instructions"], json!("You are a helpful assistant."));
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["tools"][0]["name"], json!("mc_tool"));
        assert_eq!(body["tool_choice"], json!("auto"));
        assert_eq!(body["reasoning"]["summary"], json!("concise"));

        let mut codex_system = responses_req("gpt-5.4");
        codex_system.system = Some("custom".into());
        let body = request_body(&codex_system, AuthMode::CodexOAuth, None, &BTreeMap::new());
        assert_eq!(body["instructions"], json!("custom"));

        let mut api_key_tools = responses_req("gpt-5.4");
        api_key_tools.system = Some("sys".into());
        api_key_tools.tools = codex.tools.clone();
        let body = request_body(&api_key_tools, AuthMode::ApiKey, None, &BTreeMap::new());
        assert_eq!(body["instructions"], json!("sys"));
        assert_eq!(body["tools"][0]["name"], json!("mc_tool"));
        assert_eq!(body["tool_choice"], json!("auto"));
    }

    #[test]
    fn stream_covers_done_empty_reasoning_and_error_events() {
        let mut h = handler(false, true);
        assert!(h
            .on_event(SseEvent {
                event: None,
                data: "[DONE]".into(),
            })
            .unwrap()
            .done);
        assert!(h
            .on_event(SseEvent {
                event: None,
                data: "  ".into(),
            })
            .unwrap()
            .chunks
            .is_empty());

        assert_eq!(
            h.on_event(sse(json!({"type": "response.output_text.delta", "delta": "hi"})))
                .unwrap()
                .chunks,
            vec![StreamChunk::Delta("hi".into())]
        );
        assert!(h
            .on_event(sse(json!({"type": "response.output_text.delta", "delta": ""})))
            .unwrap()
            .chunks
            .is_empty());
        assert!(h
            .on_event(sse(json!({"type": "response.output_text.delta"})))
            .unwrap()
            .chunks
            .is_empty());

        assert!(h
            .on_event(sse(json!({"type": "response.reasoning_summary_part.added"})))
            .unwrap()
            .chunks
            .is_empty());
        assert_eq!(
            h.on_event(sse(json!({"type": "response.reasoning_summary_text.delta", "delta": "plan"})))
                .unwrap()
                .chunks,
            vec![StreamChunk::ReasoningDelta("plan".into())]
        );
        assert_eq!(
            h.on_event(sse(json!({"type": "response.reasoning_summary_part.added"})))
                .unwrap()
                .chunks,
            vec![StreamChunk::ReasoningDelta("\n\n".into())]
        );
        assert_eq!(
            h.on_event(sse(json!({"type": "response.reasoning_text.delta", "delta": "raw"})))
                .unwrap()
                .chunks,
            vec![StreamChunk::ReasoningDelta("raw".into())]
        );
        assert!(h
            .on_event(sse(json!({"type": "response.reasoning_text.delta", "delta": ""})))
            .unwrap()
            .chunks
            .is_empty());
        assert!(h
            .on_event(sse(json!({"type": "response.reasoning_text.delta"})))
            .unwrap()
            .chunks
            .is_empty());

        let mut no_reasoning = handler(false, false);
        assert!(no_reasoning
            .on_event(sse(json!({"type": "response.reasoning_summary_text.delta", "delta": "hidden"})))
            .unwrap()
            .chunks
            .is_empty());
        assert!(no_reasoning
            .on_event(sse(json!({"type": "response.reasoning_summary_part.added"})))
            .unwrap()
            .chunks
            .is_empty());

        // Explicit error events.
        let err = h
            .on_event(sse(json!({"type": "error", "error": {"message": "oops", "type": "server"}})))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("oops (server)"));
        let err = h.on_event(sse(json!({"type": "error"}))).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);

        let err = h
            .on_event(sse(json!({"type": "response.failed", "response": {"error": {"message": "failed"}}})))
            .unwrap_err();
        assert!(err.message.contains("failed"));
        let err = h
            .on_event(sse(json!({"type": "response.failed", "error": {"message": "top failed"}})))
            .unwrap_err();
        assert!(err.message.contains("top failed"));
        let err = h
            .on_event(sse(json!({"type": "response.failed"})))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);

        let mut unknown = handler(false, false);
        assert!(unknown
            .on_event(sse(json!({"type": "response.created", "error": null})))
            .unwrap()
            .chunks
            .is_empty());
        let err = unknown
            .on_event(sse(json!({"type": "response.created", "error": {"message": "boom"}})))
            .unwrap_err();
        assert!(err.message.contains("boom"));
    }

    #[test]
    fn stream_completed_statuses_and_usage_edge_cases() {
        // response.completed with status failed variants.
        let mut h = handler(false, false);
        let err = h
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "failed", "error": {"message": "bad status"}}
            })))
            .unwrap_err();
        assert!(err.message.contains("bad status"));
        let err = h
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "failed"},
                "error": {"message": "top error"}
            })))
            .unwrap_err();
        assert!(err.message.contains("top error"));
        let err = h
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "failed"}
            })))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);

        // response.completed with status incomplete yields Length once for tools.
        let mut tools = handler(true, false);
        let flow = tools
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "incomplete"}
            })))
            .unwrap();
        assert_eq!(flow.chunks, vec![StreamChunk::TurnComplete(TurnFinishReason::Length)]);
        assert!(flow.done);
        assert!(tools.completion_emitted);
        let flow = tools
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "incomplete"}
            })))
            .unwrap();
        assert!(flow.chunks.is_empty());
        assert!(flow.done);

        let mut no_tools = handler(false, false);
        let flow = no_tools
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "incomplete"}
            })))
            .unwrap();
        assert!(flow.chunks.is_empty());
        assert!(flow.done);

        // response.incomplete event variants.
        let mut incomplete_tools = handler(true, false);
        let flow = incomplete_tools
            .on_event(sse(json!({"type": "response.incomplete"})))
            .unwrap();
        assert_eq!(flow.chunks, vec![StreamChunk::TurnComplete(TurnFinishReason::Length)]);
        assert!(flow.done);
        let mut completed_flag = handler(true, false);
        completed_flag.completion_emitted = true;
        let flow = completed_flag
            .on_event(sse(json!({"type": "response.incomplete"})))
            .unwrap();
        assert!(flow.chunks.is_empty());
        assert!(flow.done);
        let flow = no_tools
            .on_event(sse(json!({"type": "response.incomplete"})))
            .unwrap();
        assert!(flow.chunks.is_empty());
        assert!(flow.done);

        // Usage mapping with and without reasoning tokens.
        let mut usage_handler = handler(false, false);
        let flow = usage_handler
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {
                    "usage": {
                        "input_tokens": 12,
                        "output_tokens": 5,
                        "output_tokens_details": {"reasoning_tokens": 3}
                    },
                    "output": []
                }
            })))
            .unwrap();
        assert!(flow.done);
        assert_eq!(
            usage_handler.on_end(),
            vec![StreamChunk::Usage(Usage {
                input_tokens: 12,
                output_tokens: 5,
                reasoning_tokens: Some(3),
                duration_ms: None,
                tps: None,
            })]
        );
        let mut zero_reasoning = handler(false, false);
        zero_reasoning
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"usage": {"input_tokens": 1, "output_tokens": 2}}
            })))
            .unwrap();
        assert_eq!(zero_reasoning.usage.as_ref().unwrap().reasoning_tokens, None);
        // Completed without a usage object takes the no-usage skip path.
        let mut no_usage = handler(false, false);
        no_usage
            .on_event(sse(json!({"type": "response.completed", "response": {}})))
            .unwrap();
        assert!(no_usage.usage.is_none());
    }

    #[test]
    fn stream_tool_events_cover_fallback_indexes_arguments_and_completed_outputs() {
        let mut h = handler(true, false);
        // Added call falling back from call_id to id.
        let added = h
            .on_event(sse(json!({
                "type": "response.output_item.added",
                "item": {"id": "fc_item", "type": "function_call", "name": "f", "arguments": "{"}
            })))
            .unwrap();
        assert_eq!(
            added.chunks,
            vec![StreamChunk::ToolCallStart { id: "fc_item".into(), name: "f".into() }]
        );
        // Non-function items and missing items are ignored.
        assert!(h
            .on_event(sse(json!({
                "type": "response.output_item.added",
                "output_index": 1,
                "item": {"id": "msg", "type": "message"}
            })))
            .unwrap()
            .chunks
            .is_empty());
        assert!(h
            .on_event(sse(json!({"type": "response.output_item.added"})))
            .unwrap()
            .chunks
            .is_empty());
        // Function call item missing name does not announce.
        assert!(h
            .on_event(sse(json!({
                "type": "response.output_item.added",
                "output_index": 2,
                "item": {"id": "fc_no_name", "type": "function_call", "call_id": "call_no_name"}
            })))
            .unwrap()
            .chunks
            .is_empty());

        // Delta fallback via item_id (match item_id and call_id) and unmatched.
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_item",
            "delta": "\"a\":1}"
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "fc_item",
            "delta": ""
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.delta",
            "item_id": "missing",
            "delta": "x"
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.delta",
            "output_index": 99,
            "delta": "x"
        })))
        .unwrap();
        h.on_event(sse(json!({"type": "response.function_call_arguments.delta"})))
            .unwrap();

        // Done fallback via item_id, output_index, unmatched, and missing arguments.
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.done",
            "item_id": "fc_item",
            "arguments": "{\"a\":1}"
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.done",
            "output_index": 2,
            "arguments": "{}"
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.done",
            "item_id": "missing",
            "arguments": "{}"
        })))
        .unwrap();
        h.on_event(sse(json!({
            "type": "response.function_call_arguments.done",
            "output_index": 99,
            "arguments": "{}"
        })))
        .unwrap();
        h.on_event(sse(json!({"type": "response.function_call_arguments.done"})))
            .unwrap();

        // output_item.done populates completed_items for later fallback.
        h.on_event(sse(json!({
            "type": "response.output_item.done",
            "item": {"type": "function_call", "call_id": "call_done", "name": "done", "arguments": "{}"}
        })))
        .unwrap();
        h.on_event(sse(json!({"type": "response.output_item.done"}))).unwrap();

        let flow = h
            .on_event(sse(json!({"type": "response.completed", "response": {}})))
            .unwrap();
        assert!(flow.chunks.iter().any(
            |c| matches!(c, StreamChunk::ToolCall(call) if call.id == "call_done" && call.name == "done")
        ));

        // Response output wins over completed_items and covers argument/detail fallbacks.
        let mut direct = handler(true, false);
        let flow = direct
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {
                    "output": [
                        {"type": "function_call", "id": "fc_id_only", "name": "f", "arguments": {"a": 1}},
                        {"type": "function_call", "call_id": "call_missing_args", "name": "g"},
                        {"type": "message", "role": "assistant", "content": "ignored"}
                    ]
                }
            })))
            .unwrap();
        assert!(matches!(
            flow.chunks.as_slice(),
            [
                StreamChunk::ToolCall(ToolCall { id, name, arguments: arguments_one }),
                StreamChunk::ToolCall(ToolCall { id: second_id, name: second_name, arguments: arguments_two }),
                StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)
            ] if id == "fc_id_only"
                && name == "f"
                && arguments_one == "{\"a\":1}"
                && second_id == "call_missing_args"
                && second_name == "g"
                && arguments_two.is_empty()
        ));
        assert!(flow.done);
        assert!(direct.continuation.lock().unwrap().is_some());

        // Pending calls fallback when neither response.output nor completed_items exist.
        let mut pending = handler(true, false);
        pending
            .on_event(sse(json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {"id": "fc_pending", "type": "function_call", "call_id": "call_pending", "name": "p", "arguments": "{}"}
            })))
            .unwrap();
        let flow = pending
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"output": []}
            })))
            .unwrap();
        assert!(matches!(
            flow.chunks.first(),
            Some(StreamChunk::ToolCall(call)) if call.id == "call_pending" && call.name == "p"
        ));

        // Completed with no calls clears continuation and completes with Stop.
        let mut no_calls = handler(true, false);
        let flow = no_calls
            .on_event(sse(json!({"type": "response.completed", "response": {}})))
            .unwrap();
        assert_eq!(flow.chunks, vec![StreamChunk::TurnComplete(TurnFinishReason::Stop)]);
        // Status with a non-failed, non-incomplete string falls through.
        let mut unusual = handler(true, false);
        let flow = unusual
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {"status": "completed", "output": []}
            })))
            .unwrap();
        assert!(flow.done);
    }

    #[test]
    fn stream_events_survive_poisoned_continuation_lock() {
        let mut found = handler(true, false);
        poison_continuation(&found.continuation);
        let flow = found
            .on_event(sse(json!({
                "type": "response.completed",
                "response": {
                    "output": [{"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"}]
                }
            })))
            .unwrap();
        assert!(matches!(flow.chunks.first(), Some(StreamChunk::ToolCall(_))));

        let mut not_found = handler(true, false);
        poison_continuation(&not_found.continuation);
        let flow = not_found
            .on_event(sse(json!({"type": "response.completed", "response": {}})))
            .unwrap();
        assert_eq!(flow.chunks, vec![StreamChunk::TurnComplete(TurnFinishReason::Stop)]);
    }

    #[tokio::test]
    async fn stream_reports_poisoned_continuation_lock() {
        let adapter = OpenAiResponsesAdapter::new(
            ProviderConfig {
                protocol: Protocol::OpenAiResponses,
                base_url: "http://127.0.0.1:1".into(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
            reqwest::Client::new(),
        );
        poison_continuation(&adapter.continuation);
        let err = adapter
            .stream(responses_req("gpt-5.4"), CancellationToken::new())
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("lock poisoned"));
    }
}
