//! Anthropic Messages (`POST {base}/messages`, `GET {base}/models`).

use super::http::{bad_chunk, endpoint, error_message, get_json, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{
    validate_message_images, ChatMessage, ChatRequest, ImagePart, MessageImages, ProviderAdapter,
    ProviderConfig, StreamChunk, ToolCall, TurnFinishReason,
};
use crate::contract::{
    AppError, AppResult, ErrorKind, MessageRole, ReasoningSummaryMode, RemoteModel,
    ThinkingSetting, Usage,
};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::ACCEPT;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const DEFAULT_MAX_TOKENS: u32 = 4096;
/// Safety cap on `GET /models` pagination.
const MAX_MODEL_PAGES: usize = 20;

pub struct AnthropicAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
    continuation: Arc<Mutex<Option<Vec<Value>>>>,
}

impl AnthropicAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self {
            cfg,
            http,
            continuation: Arc::new(Mutex::new(None)),
        }
    }

    fn authed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder
            .header("x-api-key", &self.cfg.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
    }
}

fn request_body(
    req: &ChatRequest,
    continuation: Option<&[Value]>,
    images: &BTreeMap<usize, Vec<ImagePart>>,
) -> AppResult<Value> {
    let mut system: Vec<&str> = req
        .system
        .as_deref()
        .filter(|s| !s.is_empty())
        .into_iter()
        .collect();
    let mut messages = Vec::with_capacity(req.messages.len());
    let continuation_ids = continuation
        .unwrap_or_default()
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|block| block.get("id").and_then(Value::as_str))
        .collect::<std::collections::HashSet<_>>();
    let mut used_continuation = false;
    let mut index = 0usize;
    while index < req.messages.len() {
        let message = &req.messages[index];
        match message.role {
            MessageRole::User => {
                if let Some(msg_imgs) = images.get(&index).filter(|imgs| !imgs.is_empty()) {
                    let mut blocks = Vec::with_capacity(msg_imgs.len() + 1);
                    for img in msg_imgs {
                        blocks.push(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": img.mime_type,
                                "data": img.base64_data
                            }
                        }));
                    }
                    if !message.content.is_empty() {
                        blocks.push(json!({"type": "text", "text": message.content}));
                    }
                    messages.push(json!({"role": "user", "content": blocks}));
                } else {
                    messages.push(json!({"role": "user", "content": message.content}));
                }
                index += 1;
            }
            MessageRole::Assistant if !message.tool_calls.is_empty() => {
                let message_ids = message
                    .tool_calls
                    .iter()
                    .map(|call| call.id.as_str())
                    .collect::<std::collections::HashSet<_>>();
                let matches_continuation = !used_continuation
                    && !continuation_ids.is_empty()
                    && message_ids == continuation_ids;
                let content = if matches_continuation {
                    used_continuation = true;
                    continuation.unwrap_or_default().to_vec()
                } else {
                    let mut blocks = Vec::new();
                    if !message.content.is_empty() {
                        blocks.push(json!({"type":"text","text":message.content}));
                    }
                    for call in &message.tool_calls {
                        let input =
                            serde_json::from_str::<Value>(&call.arguments).map_err(|_| {
                                AppError::invalid("tool call history contains malformed arguments")
                            })?;
                        blocks.push(
                            json!({"type":"tool_use","id":call.id,"name":call.name,"input":input}),
                        );
                    }
                    blocks
                };
                messages.push(json!({"role":"assistant","content":content}));
                index += 1;
            }
            MessageRole::Assistant => {
                messages.push(json!({"role":"assistant","content":message.content}));
                index += 1;
            }
            MessageRole::System => {
                system.push(&message.content);
                index += 1;
            }
            MessageRole::Tool => {
                let mut results = Vec::new();
                while index < req.messages.len() && req.messages[index].role == MessageRole::Tool {
                    let result = &req.messages[index];
                    results.push(json!({
                        "type":"tool_result",
                        "tool_use_id":result.tool_call_id,
                        "content":result.content
                    }));
                    index += 1;
                }
                messages.push(json!({"role":"user","content":results}));
            }
        }
    }
    let effective_max_tokens = match (&req.thinking, req.max_tokens) {
        (Some(ThinkingSetting::Budget { tokens }), Some(explicit_max)) => {
            if explicit_max <= *tokens {
                return Err(AppError::invalid(
                    "Anthropic thinking budget must be smaller than max_tokens",
                ));
            }
            explicit_max
        }
        (Some(ThinkingSetting::Budget { tokens }), None) => {
            tokens.saturating_add(DEFAULT_MAX_TOKENS)
        }
        (_, explicit_max) => explicit_max.unwrap_or(DEFAULT_MAX_TOKENS),
    };
    let mut body = json!({
        "model": req.model,
        "max_tokens": effective_max_tokens,
        "messages": messages,
        "stream": true,
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(ThinkingSetting::Effort { value }) = &req.thinking {
        let display = match req.reasoning_summary {
            ReasoningSummaryMode::Off => "omitted",
            ReasoningSummaryMode::Concise | ReasoningSummaryMode::Detailed => "summarized",
        };
        body["thinking"] = json!({ "type": "adaptive", "display": display });
        body["output_config"] = json!({ "effort": value });
    }
    if let Some(ThinkingSetting::Budget { tokens }) = &req.thinking {
        if req.reasoning_summary == ReasoningSummaryMode::Off {
            body["thinking"] =
                json!({ "type": "enabled", "budget_tokens": tokens, "display": "omitted" });
        } else {
            body["thinking"] = json!({ "type": "enabled", "budget_tokens": tokens });
        }
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(req
            .tools
            .iter()
            .map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": tool.parameters,
            }))
            .collect::<Vec<_>>());
        body["tool_choice"] = json!({"type":"auto"});
    }
    Ok(body)
}

/// Input usage arrives in `message_start`, cumulative output usage in `message_delta`;
/// the combined usage is reported once at the end.
#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

struct AnthropicStream {
    usage: Option<Usage>,
    blocks: BTreeMap<u64, Value>,
    partial_calls: BTreeMap<u64, PartialCall>,
    finish_reason: Option<TurnFinishReason>,
    continuation: Arc<Mutex<Option<Vec<Value>>>>,
    track_tools: bool,
    emit_reasoning: bool,
}

fn tokens(u: &Value, k: &str) -> Option<u64> {
    u.get(k).and_then(Value::as_u64)
}

/// Total prompt tokens, including prompt-cache reads/writes.
fn input_tokens(u: &Value) -> Option<u64> {
    let base = tokens(u, "input_tokens")?;
    Some(
        base + tokens(u, "cache_creation_input_tokens").unwrap_or(0)
            + tokens(u, "cache_read_input_tokens").unwrap_or(0),
    )
}

impl SseHandler for AnthropicStream {
    fn on_event(&mut self, ev: SseEvent) -> AppResult<Flow> {
        let data = ev.data.trim();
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
            "message_start" => {
                if let Some(u) = v.pointer("/message/usage") {
                    let usage = self.usage.get_or_insert_with(Usage::default);
                    usage.input_tokens = input_tokens(u).unwrap_or(0);
                    usage.output_tokens = tokens(u, "output_tokens").unwrap_or(0);
                }
                Ok(Flow::default())
            }
            "content_block_start" => {
                let mut flow = Flow::default();
                if self.track_tools {
                    let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                    if let Some(block) = v.get("content_block").filter(|block| block.is_object()) {
                        self.blocks.insert(index, block.clone());
                        if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                            let id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            if !id.is_empty() && !name.is_empty() {
                                flow.chunks.push(StreamChunk::ToolCallStart {
                                    id: id.clone(),
                                    name: name.clone(),
                                });
                            }
                            self.partial_calls.insert(
                                index,
                                PartialCall {
                                    id,
                                    name,
                                    arguments: String::new(),
                                },
                            );
                        }
                    }
                }
                Ok(flow)
            }
            "content_block_delta" => {
                let delta = v.get("delta");
                let delta_type = delta
                    .and_then(|item| item.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                match delta_type {
                    "text_delta" => {
                        let text = delta
                            .and_then(|item| item.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if self.track_tools {
                            if let Some(block) = self.blocks.get_mut(&index) {
                                let current = block
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned();
                                block["text"] = json!(format!("{current}{text}"));
                            }
                        }
                        if text.is_empty() {
                            Ok(Flow::default())
                        } else {
                            Ok(Flow::chunk(StreamChunk::Delta(text.to_owned())))
                        }
                    }
                    "input_json_delta" => {
                        if let Some(partial) = delta
                            .and_then(|item| item.get("partial_json"))
                            .and_then(Value::as_str)
                        {
                            if let Some(call) = self.partial_calls.get_mut(&index) {
                                call.arguments.push_str(partial);
                            }
                        }
                        Ok(Flow::default())
                    }
                    "thinking_delta" => {
                        let value = delta
                            .and_then(|item| item.get("thinking"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if self.track_tools {
                            if let Some(block) = self.blocks.get_mut(&index) {
                                let current = block
                                    .get("thinking")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned();
                                block["thinking"] = json!(format!("{current}{value}"));
                            }
                        }
                        if self.emit_reasoning && !value.is_empty() {
                            Ok(Flow::chunk(StreamChunk::ReasoningDelta(value.to_owned())))
                        } else {
                            Ok(Flow::default())
                        }
                    }
                    "signature_delta" if self.track_tools => {
                        let value = delta
                            .and_then(|item| item.get("signature"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if let Some(block) = self.blocks.get_mut(&index) {
                            let current = block
                                .get("signature")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            block["signature"] = json!(format!("{current}{value}"));
                        }
                        Ok(Flow::default())
                    }
                    _ => Ok(Flow::default()),
                }
            }
            "message_delta" => {
                if let Some(reason) = v.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.finish_reason = Some(match reason {
                        "tool_use" => TurnFinishReason::ToolCalls,
                        "end_turn" => TurnFinishReason::Stop,
                        "max_tokens" => TurnFinishReason::Length,
                        _ => TurnFinishReason::Other,
                    });
                }
                if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                    let usage = self.usage.get_or_insert_with(Usage::default);
                    if let Some(out) = tokens(u, "output_tokens") {
                        usage.output_tokens = out;
                    }
                    if let Some(input) = input_tokens(u) {
                        usage.input_tokens = input;
                    }
                }
                Ok(Flow::default())
            }
            "message_stop" => Ok(Flow::done()),
            "error" => {
                let msg = v
                    .get("error")
                    .map(error_message)
                    .unwrap_or_else(|| data.to_owned());
                Err(AppError::new(
                    ErrorKind::Provider,
                    format!("stream error: {msg}"),
                ))
            }
            // ping, content_block_start / content_block_stop and future event types
            _ => Ok(Flow::default()),
        }
    }

    fn on_end(&mut self) -> Vec<StreamChunk> {
        let mut chunks = Vec::new();
        if self.track_tools {
            let calls = self
                .partial_calls
                .iter()
                .map(|(index, call)| {
                    let arguments = if call.arguments.is_empty() {
                        self.blocks
                            .get(index)
                            .and_then(|block| block.get("input"))
                            .map(Value::to_string)
                            .unwrap_or_else(|| "{}".into())
                    } else {
                        call.arguments.clone()
                    };
                    if let Some(block) = self.blocks.get_mut(index) {
                        if let Ok(input) = serde_json::from_str::<Value>(&arguments) {
                            block["input"] = input;
                        }
                    }
                    ToolCall {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments,
                    }
                })
                .collect::<Vec<_>>();
            if !calls.is_empty() {
                if let Ok(mut continuation) = self.continuation.lock() {
                    *continuation = Some(self.blocks.values().cloned().collect());
                }
            } else if let Ok(mut continuation) = self.continuation.lock() {
                *continuation = None;
            }
            chunks.extend(calls.into_iter().map(StreamChunk::ToolCall));
            chunks.push(StreamChunk::TurnComplete(
                if !self.partial_calls.is_empty()
                    && !matches!(self.finish_reason, Some(TurnFinishReason::Length))
                {
                    TurnFinishReason::ToolCalls
                } else {
                    self.finish_reason.unwrap_or(TurnFinishReason::Other)
                },
            ));
        }
        chunks.extend(self.usage.take().map(StreamChunk::Usage));
        chunks
    }
}

/// Percent-encodes a query parameter value (RFC 3986 unreserved characters pass through).
fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
impl ProviderAdapter for AnthropicAdapter {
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
        let continuation = self
            .continuation
            .lock()
            .map_err(|_| AppError::internal("Anthropic continuation lock poisoned"))?
            .clone();
        let builder = self
            .authed(self.http.post(endpoint(&self.cfg.base_url, "messages")))
            .header(ACCEPT, "text/event-stream")
            .json(&request_body(&req, continuation.as_deref(), &images)?);
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(
                resp,
                cancel,
                AnthropicStream {
                    usage: None,
                    blocks: BTreeMap::new(),
                    partial_calls: BTreeMap::new(),
                    finish_reason: None,
                    continuation: self.continuation.clone(),
                    track_tools: !req.tools.is_empty(),
                    emit_reasoning: req.reasoning_summary != ReasoningSummaryMode::Off,
                },
            )),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        let base = endpoint(&self.cfg.base_url, "models");
        let mut models = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_MODEL_PAGES {
            let url = match &after {
                Some(id) => format!("{base}?limit=1000&after_id={}", encode_query(id)),
                None => format!("{base}?limit=1000"),
            };
            let v = get_json(self.authed(self.http.get(url))).await?;
            let data = v.get("data").and_then(Value::as_array).ok_or_else(|| {
                AppError::new(ErrorKind::Provider, "models response has no `data` array")
            })?;
            models.extend(data.iter().filter_map(|m| {
                let id = m.get("id").and_then(Value::as_str)?;
                let name = m
                    .get("display_name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                    .unwrap_or(id);
                let context_tokens = m
                    .get("max_input_tokens")
                    .or_else(|| m.get("context_window"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0);
                let max_output_tokens = m
                    .get("max_tokens")
                    .or_else(|| m.get("max_output_tokens"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0);
                Some(RemoteModel {
                    remote_id: id.to_owned(),
                    name: name.to_owned(),
                    context_tokens,
                    max_input_tokens: None,
                    max_output_tokens,
                    reasoning_levels: Vec::new(),
                    is_chat_model: if super::capabilities::is_non_chat_model(id) {
                        Some(false)
                    } else {
                        None
                    },
                })
            }));
            let has_more = v.get("has_more").and_then(Value::as_bool).unwrap_or(false);
            match v.get("last_id").and_then(Value::as_str) {
                Some(last) if has_more && !data.is_empty() => after = Some(last.to_owned()),
                _ => break,
            }
        }
        Ok(models)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_values() {
        assert_eq!(encode_query("claude-3.5_x~"), "claude-3.5_x~");
        assert_eq!(encode_query("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn anthropic_stream_emits_tool_call_start_on_content_block_start() {
        let mut handler = AnthropicStream {
            usage: None,
            blocks: BTreeMap::new(),
            partial_calls: BTreeMap::new(),
            finish_reason: None,
            continuation: Arc::new(Mutex::new(None)),
            track_tools: true,
            emit_reasoning: false,
        };
        let started = handler
            .on_event(SseEvent {
                event: Some("content_block_start".into()),
                data: json!({
                    "type": "content_block_start",
                    "index": 0,
                    "content_block": {
                        "type": "tool_use",
                        "id": "toolu_1",
                        "name": "mc_python_exec",
                        "input": {}
                    }
                })
                .to_string(),
            })
            .unwrap();
        assert_eq!(
            started.chunks,
            vec![StreamChunk::ToolCallStart {
                id: "toolu_1".into(),
                name: "mc_python_exec".into(),
            }]
        );
    }
}
