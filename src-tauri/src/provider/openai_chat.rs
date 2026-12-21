//! OpenAI Chat Completions (`POST {base}/chat/completions`, `GET {base}/models`).

use super::http::{bad_chunk, endpoint, error_message, get_json, parse_remote_models, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{
    validate_message_images, ChatMessage, ChatRequest, ImagePart, MessageImages, ProviderAdapter,
    ProviderConfig, StreamChunk, ToolCall, TurnFinishReason,
};
use crate::contract::{
    AppError, AppResult, ErrorKind, ReasoningSummaryMode, RemoteModel, ThinkingSetting, Usage,
};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::ACCEPT;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct DeepSeekContinuation {
    call_ids: HashSet<String>,
    reasoning_content: String,
}

pub struct OpenAiChatAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
    continuation: Arc<Mutex<Option<DeepSeekContinuation>>>,
}

impl OpenAiChatAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self {
            cfg,
            http,
            continuation: Arc::new(Mutex::new(None)),
        }
    }
}

fn supports_deepseek_reasoning_content(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model == "deepseek-v3.2"
        || model
            .strip_prefix("deepseek-v3.2-")
            .is_some_and(|suffix| !suffix.starts_with("speciale"))
}

fn is_openrouter_endpoint(base_url: &str) -> bool {
    base_url.to_ascii_lowercase().contains("openrouter.ai")
}

/// Extracts incremental reasoning text from `choices[0].delta` with strict priority
/// so providers that emit both `reasoning` and `reasoning_details` (e.g. OpenRouter)
/// never produce duplicated reasoning text.
fn extract_reasoning_delta(delta: &Value) -> Option<String> {
    if let Some(text) = delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(text.to_owned());
    }
    if let Some(details) = delta.get("reasoning_details").and_then(Value::as_array) {
        let mut combined = String::new();
        for item in details {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "reasoning.summary" => {
                    if let Some(s) = item.get("summary").and_then(Value::as_str) {
                        combined.push_str(s);
                    }
                }
                "reasoning.text" => {
                    if let Some(s) = item.get("text").and_then(Value::as_str) {
                        combined.push_str(s);
                    }
                }
                _ => {}
            }
        }
        if !combined.is_empty() {
            return Some(combined);
        }
    }
    if let Some(text) = delta
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(text.to_owned());
    }
    delta
        .get("reasoning_text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn request_body(
    req: &ChatRequest,
    base_url: &str,
    continuation: Option<&DeepSeekContinuation>,
    images: &BTreeMap<usize, Vec<ImagePart>>,
) -> Value {
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    let reasoning_model = super::capabilities::is_openai_reasoning_model(&req.model);
    if let Some(system) = req.system.as_deref().filter(|s| !s.is_empty()) {
        let role = if reasoning_model {
            "developer"
        } else {
            "system"
        };
        messages.push(json!({"role": role, "content": system}));
    }
    let continuation = if supports_deepseek_reasoning_content(&req.model) {
        continuation
    } else {
        None
    };
    messages.extend(req.messages.iter().enumerate().map(|(idx, message)| {
        let msg_imgs = images.get(&idx).map(Vec::as_slice).unwrap_or(&[]);
        message_body(message, continuation, msg_imgs)
    }));
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(n) = req.max_tokens {
        let limit_key = if reasoning_model {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body[limit_key] = json!(n);
    }
    if let Some(ThinkingSetting::Effort { value }) = &req.thinking {
        body["reasoning_effort"] = json!(value);
        if is_openrouter_endpoint(base_url) && req.reasoning_summary == ReasoningSummaryMode::Off {
            body["reasoning"] = json!({ "effort": value, "exclude": true });
        }
    } else if is_openrouter_endpoint(base_url) && req.reasoning_summary == ReasoningSummaryMode::Off
    {
        body["reasoning"] = json!({ "exclude": true });
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(req
            .tools
            .iter()
            .map(|tool| json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                    "strict": false
                }
            }))
            .collect::<Vec<_>>());
        body["tool_choice"] = json!("auto");
    }
    body
}

fn message_body(
    message: &ChatMessage,
    continuation: Option<&DeepSeekContinuation>,
    images: &[ImagePart],
) -> Value {
    match message.role {
        crate::contract::MessageRole::Assistant if !message.tool_calls.is_empty() => {
            let content = if message.content.is_empty() {
                Value::Null
            } else {
                json!(message.content)
            };
            let mut body = json!({
                "role": "assistant",
                "content": content,
                "tool_calls": message.tool_calls.iter().map(|call| json!({
                    "id": call.id,
                    "type": "function",
                    "function": { "name": call.name, "arguments": call.arguments }
                })).collect::<Vec<_>>()
            });
            let message_ids = message
                .tool_calls
                .iter()
                .map(|call| call.id.clone())
                .collect::<HashSet<_>>();
            if let Some(continuation) = continuation.filter(|state| {
                !state.reasoning_content.is_empty() && state.call_ids == message_ids
            }) {
                body["reasoning_content"] = json!(continuation.reasoning_content);
            }
            body
        }
        crate::contract::MessageRole::Tool => json!({
            "role": "tool",
            "tool_call_id": message.tool_call_id,
            "content": message.content
        }),
        crate::contract::MessageRole::User if !images.is_empty() => {
            let mut parts = Vec::with_capacity(images.len() + 1);
            if !message.content.is_empty() {
                parts.push(json!({ "type": "text", "text": message.content }));
            }
            for img in images {
                let mut image_url = json!({
                    "url": format!("data:{};base64,{}", img.mime_type, img.base64_data)
                });
                if let Some(detail) = img.detail.as_deref() {
                    image_url["detail"] = json!(detail);
                }
                parts.push(json!({ "type": "image_url", "image_url": image_url }));
            }
            json!({ "role": "user", "content": parts })
        }
        _ => json!({ "role": message.role.as_str(), "content": message.content }),
    }
}

#[derive(Debug, Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
    announced_id: String,
    announced_name: String,
}

fn merge_stream_identifier(slot: &mut String, incoming: &str) {
    if incoming.is_empty() {
        return;
    }
    if slot.is_empty() {
        slot.push_str(incoming);
    } else if slot == incoming || slot.ends_with(incoming) {
        // Some OpenAI-compatible gateways repeat the full id/name on every delta chunk.
    } else if incoming.starts_with(slot.as_str()) {
        *slot = incoming.to_owned();
    } else {
        slot.push_str(incoming);
    }
}

fn finish_reason(reason: &str) -> TurnFinishReason {
    match reason {
        "tool_calls" | "function_call" => TurnFinishReason::ToolCalls,
        "stop" => TurnFinishReason::Stop,
        "length" => TurnFinishReason::Length,
        _ => TurnFinishReason::Other,
    }
}

/// Collects `choices[0].delta.content`; usage (sent in a final chunk when
/// `include_usage` is set) is reported once at the end.
#[derive(Default)]
struct OpenAiStream {
    usage: Option<Usage>,
    tool_calls: BTreeMap<u64, PartialToolCall>,
    finish_reason: Option<TurnFinishReason>,
    track_tools: bool,
    emit_reasoning: bool,
    preserve_reasoning: bool,
    reasoning_content: String,
    continuation: Arc<Mutex<Option<DeepSeekContinuation>>>,
}

impl SseHandler for OpenAiStream {
    fn on_event(&mut self, ev: SseEvent) -> AppResult<Flow> {
        let data = ev.data.trim();
        if data == "[DONE]" {
            return Ok(Flow::done());
        }
        if data.is_empty() {
            return Ok(Flow::default());
        }
        let v: Value = serde_json::from_str(data).map_err(|e| bad_chunk(&e, data))?;
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("stream error: {}", error_message(err)),
            ));
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            let reasoning_tokens = u
                .pointer("/completion_tokens_details/reasoning_tokens")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0);
            self.usage = Some(Usage {
                input_tokens: n("prompt_tokens"),
                output_tokens: n("completion_tokens"),
                reasoning_tokens,
                duration_ms: None,
                tps: None,
            });
        }
        let mut flow = Flow::default();
        if let Some(delta) = v.pointer("/choices/0/delta") {
            if self.track_tools && self.preserve_reasoning {
                if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str) {
                    self.reasoning_content.push_str(reasoning);
                }
            }
            if self.emit_reasoning {
                if let Some(reasoning) = extract_reasoning_delta(delta) {
                    flow.chunks.push(StreamChunk::ReasoningDelta(reasoning));
                }
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                if !text.is_empty() {
                    flow.chunks.push(StreamChunk::Delta(text.to_owned()));
                }
            }
        }
        if let Some(choice) = v.pointer("/choices/0") {
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(finish_reason(reason));
            }
            if self.track_tools {
                if let Some(deltas) = choice
                    .pointer("/delta/tool_calls")
                    .and_then(Value::as_array)
                {
                    for delta in deltas {
                        let incoming_id = delta
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        let index = match delta.get("index").and_then(Value::as_u64) {
                            Some(idx) => idx,
                            None => {
                                if let Some(id) = incoming_id {
                                    if let Some((&existing_idx, _)) =
                                        self.tool_calls.iter().find(|(_, p)| p.id == id)
                                    {
                                        existing_idx
                                    } else if self.tool_calls.values().any(|p| !p.id.is_empty()) {
                                        self.tool_calls
                                            .keys()
                                            .next_back()
                                            .map(|last| last + 1)
                                            .unwrap_or(0)
                                    } else {
                                        0
                                    }
                                } else {
                                    self.tool_calls.keys().next_back().copied().unwrap_or(0)
                                }
                            }
                        };
                        let partial = self.tool_calls.entry(index).or_default();
                        if let Some(id) = incoming_id {
                            merge_stream_identifier(&mut partial.id, id);
                        }
                        if let Some(function) = delta.get("function") {
                            if let Some(name) = function.get("name").and_then(Value::as_str) {
                                merge_stream_identifier(&mut partial.name, name);
                            }
                            if let Some(arguments) =
                                function.get("arguments").and_then(Value::as_str)
                            {
                                partial.arguments.push_str(arguments);
                            }
                        }
                        if !partial.id.is_empty()
                            && !partial.name.is_empty()
                            && (partial.announced_id != partial.id
                                || partial.announced_name != partial.name)
                        {
                            partial.announced_id = partial.id.clone();
                            partial.announced_name = partial.name.clone();
                            flow.chunks.push(StreamChunk::ToolCallStart {
                                id: partial.id.clone(),
                                name: partial.name.clone(),
                            });
                        }
                    }
                }
            }
        }
        Ok(flow)
    }

    fn on_end(&mut self) -> Vec<StreamChunk> {
        let mut chunks = Vec::new();
        if self.track_tools {
            let calls = self
                .tool_calls
                .values()
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: if call.arguments.trim().is_empty() {
                        "{}".into()
                    } else {
                        call.arguments.clone()
                    },
                })
                .collect::<Vec<_>>();
            if !calls.is_empty() && self.preserve_reasoning && !self.reasoning_content.is_empty() {
                if let Ok(mut continuation) = self.continuation.lock() {
                    *continuation = Some(DeepSeekContinuation {
                        call_ids: calls.iter().map(|call| call.id.clone()).collect(),
                        reasoning_content: std::mem::take(&mut self.reasoning_content),
                    });
                }
            } else if let Ok(mut continuation) = self.continuation.lock() {
                *continuation = None;
            }
            let has_calls = !calls.is_empty();
            chunks.extend(calls.into_iter().map(StreamChunk::ToolCall));
            // Tolerate OpenAI-compatible gateways that emit `stop` / null finish_reason
            // after complete tool_calls, while preserving `Length` truncation as an error.
            let resolved_finish =
                if has_calls && !matches!(self.finish_reason, Some(TurnFinishReason::Length)) {
                    TurnFinishReason::ToolCalls
                } else {
                    self.finish_reason.unwrap_or(TurnFinishReason::Other)
                };
            chunks.push(StreamChunk::TurnComplete(resolved_finish));
        }
        chunks.extend(self.usage.take().map(StreamChunk::Usage));
        chunks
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
impl ProviderAdapter for OpenAiChatAdapter {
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
            .map_err(|_| AppError::internal("OpenAI Chat continuation lock poisoned"))?
            .clone();
        let builder = self
            .http
            .post(endpoint(&self.cfg.base_url, "chat/completions"))
            .bearer_auth(&self.cfg.api_key)
            .header(ACCEPT, "text/event-stream")
            .json(&request_body(
                &req,
                &self.cfg.base_url,
                continuation.as_ref(),
                &images,
            ));
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(
                resp,
                cancel,
                OpenAiStream {
                    track_tools: !req.tools.is_empty(),
                    emit_reasoning: req.reasoning_summary != ReasoningSummaryMode::Off,
                    preserve_reasoning: supports_deepseek_reasoning_content(&req.model),
                    continuation: self.continuation.clone(),
                    ..Default::default()
                },
            )),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        let v = get_json(
            self.http
                .get(endpoint(&self.cfg.base_url, "models"))
                .bearer_auth(&self.cfg.api_key),
        )
        .await?;
        parse_remote_models(&v)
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
    fn openai_stream_deduplicates_repeated_id_and_name_and_tolerates_stop_finish() {
        let mut handler = OpenAiStream {
            track_tools: true,
            ..Default::default()
        };
        // Gateway repeats full id & name on every delta chunk and ends with finish_reason="stop".
        let first = handler
            .on_event(sse(json!({
                "choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": "mc_web_search", "arguments": "{\"query\":"}}]}, "finish_reason": null}]
            })))
            .unwrap();
        assert_eq!(
            first.chunks,
            vec![StreamChunk::ToolCallStart {
                id: "call_1".into(),
                name: "mc_web_search".into(),
            }]
        );
        let second = handler
            .on_event(sse(json!({
                "choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": "mc_web_search", "arguments": "\"rust\"}"}}]}, "finish_reason": "stop"}]
            })))
            .unwrap();
        assert!(second.chunks.is_empty());
        let chunks = handler.on_end();
        assert_eq!(
            chunks,
            vec![
                StreamChunk::ToolCall(ToolCall {
                    id: "call_1".into(),
                    name: "mc_web_search".into(),
                    arguments: r#"{"query":"rust"}"#.into(),
                }),
                StreamChunk::TurnComplete(TurnFinishReason::ToolCalls),
            ]
        );
    }

    #[test]
    fn openai_stream_splits_unindexed_parallel_calls_defaults_empty_args_and_preserves_length() {
        let mut handler = OpenAiStream {
            track_tools: true,
            ..Default::default()
        };
        // Parallel calls without `index` and with empty arguments string.
        handler
            .on_event(sse(json!({
                "choices": [{"delta": {"tool_calls": [
                    {"id": "call_a", "function": {"name": "mc_artifact_list", "arguments": ""}},
                    {"id": "call_b", "function": {"name": "mc_web_search", "arguments": "{\"query\":\"a\"}"}}
                ]}, "finish_reason": null}]
            })))
            .unwrap();
        let chunks = handler.on_end();
        assert_eq!(
            chunks,
            vec![
                StreamChunk::ToolCall(ToolCall {
                    id: "call_a".into(),
                    name: "mc_artifact_list".into(),
                    arguments: "{}".into(),
                }),
                StreamChunk::ToolCall(ToolCall {
                    id: "call_b".into(),
                    name: "mc_web_search".into(),
                    arguments: r#"{"query":"a"}"#.into(),
                }),
                StreamChunk::TurnComplete(TurnFinishReason::ToolCalls),
            ]
        );

        // Truncation (`length`) must NOT be promoted to ToolCalls.
        let mut truncated = OpenAiStream {
            track_tools: true,
            ..Default::default()
        };
        truncated
            .on_event(sse(json!({
                "choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_cut", "function": {"name": "mc_web_search", "arguments": "{\"query\":\"trun"}}]}, "finish_reason": "length"}]
            })))
            .unwrap();
        let chunks = truncated.on_end();
        assert!(matches!(
            chunks.last(),
            Some(StreamChunk::TurnComplete(TurnFinishReason::Length))
        ));
    }
}
