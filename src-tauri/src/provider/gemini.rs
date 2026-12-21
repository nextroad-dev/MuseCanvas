//! Google Gemini `generateContent` / `streamGenerateContent` adapter.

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

const MAX_MODEL_PAGES: usize = 20;

fn query_url(base_url: &str, path: &str, pairs: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        query.append_pair(key, value);
    }
    format!("{}?{}", endpoint(base_url, path), query.finish())
}

pub struct GeminiAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
    continuation: Arc<Mutex<Option<GeminiContinuation>>>,
}

impl GeminiAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self {
            cfg,
            http,
            continuation: Arc::new(Mutex::new(None)),
        }
    }

    fn api_key(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder.header("x-goog-api-key", &self.cfg.api_key)
    }
}

fn model_name(model: &str) -> AppResult<&str> {
    let model = model.strip_prefix("models/").unwrap_or(model);
    if model.is_empty()
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(AppError::invalid("invalid Gemini model id"));
    }
    Ok(model)
}

#[derive(Debug, Clone)]
struct GeminiContinuation {
    content: Value,
    call_ids: Vec<String>,
}

fn request_body(
    req: &ChatRequest,
    continuation: Option<&GeminiContinuation>,
    images: &BTreeMap<usize, Vec<ImagePart>>,
) -> AppResult<Value> {
    let continuation_ids = continuation
        .map(|state| {
            state
                .call_ids
                .iter()
                .map(String::as_str)
                .collect::<std::collections::HashSet<_>>()
        })
        .unwrap_or_default();
    let mut continuation_used = false;
    let mut contents = Vec::with_capacity(req.messages.len());
    let mut index = 0usize;
    while index < req.messages.len() {
        let message = &req.messages[index];
        match message.role {
            MessageRole::User => {
                let mut parts = Vec::new();
                if !message.content.is_empty() || images.get(&index).is_none_or(Vec::is_empty) {
                    parts.push(json!({ "text": message.content }));
                }
                if let Some(msg_imgs) = images.get(&index) {
                    for img in msg_imgs {
                        parts.push(json!({
                            "inlineData": {
                                "mimeType": img.mime_type,
                                "data": img.base64_data
                            }
                        }));
                    }
                }
                contents.push(json!({ "role": "user", "parts": parts }));
                index += 1;
            }
            MessageRole::Assistant if !message.tool_calls.is_empty() => {
                let message_ids = message
                    .tool_calls
                    .iter()
                    .map(|call| call.id.as_str())
                    .collect::<std::collections::HashSet<_>>();
                if !continuation_used
                    && !continuation_ids.is_empty()
                    && message_ids == continuation_ids
                {
                    contents.push(
                        continuation
                            .expect("ids require continuation")
                            .content
                            .clone(),
                    );
                    continuation_used = true;
                } else {
                    let mut parts = Vec::new();
                    if !message.content.is_empty() {
                        parts.push(json!({ "text": message.content }));
                    }
                    for call in &message.tool_calls {
                        let args: Value = serde_json::from_str(&call.arguments).map_err(|_| {
                            AppError::invalid("tool call history contains malformed arguments")
                        })?;
                        parts.push(json!({ "functionCall": { "name": call.name, "args": args } }));
                    }
                    contents.push(json!({ "role": "model", "parts": parts }));
                }
                index += 1;
            }
            MessageRole::Assistant => {
                contents.push(json!({ "role": "model", "parts": [{ "text": message.content }] }));
                index += 1;
            }
            MessageRole::System => index += 1,
            MessageRole::Tool => {
                let mut parts = Vec::new();
                while index < req.messages.len() && req.messages[index].role == MessageRole::Tool {
                    let result = &req.messages[index];
                    let name = result.tool_call_name.as_deref().ok_or_else(|| {
                        AppError::invalid("Gemini function response is missing its function name")
                    })?;
                    parts.push(json!({
                        "functionResponse": {
                            "name": name,
                            "response": { "result": result.content }
                        }
                    }));
                    index += 1;
                }
                contents.push(json!({ "role": "user", "parts": parts }));
            }
        }
    }
    let mut body = json!({ "contents": contents });
    if let Some(system) = req.system.as_deref().filter(|text| !text.is_empty()) {
        body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
    }
    let mut generation = json!({});
    if let Some(temperature) = req.temperature {
        generation["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = req.max_tokens {
        generation["maxOutputTokens"] = json!(max_tokens);
    }
    let include_thoughts = req.reasoning_summary != ReasoningSummaryMode::Off;
    if let Some(thinking) = &req.thinking {
        match thinking {
            ThinkingSetting::Level { value } => {
                generation["thinkingConfig"] = json!({
                    "thinkingLevel": value,
                    "includeThoughts": include_thoughts,
                });
            }
            ThinkingSetting::Budget { tokens } => {
                generation["thinkingConfig"] = json!({
                    "thinkingBudget": tokens,
                    "includeThoughts": include_thoughts,
                });
            }
            ThinkingSetting::Effort { .. } => {}
        }
    } else if include_thoughts && is_gemini_thinking_model(&req.model) {
        generation["thinkingConfig"] = json!({ "includeThoughts": true });
    }
    if !generation.as_object().is_some_and(|map| map.is_empty()) {
        body["generationConfig"] = generation;
    }
    if !req.tools.is_empty() {
        body["tools"] = json!([{
            "functionDeclarations": req.tools.iter().map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "parameters": sanitize_gemini_schema(&tool.parameters),
            })).collect::<Vec<_>>(),
        }]);
        body["toolConfig"] = json!({ "functionCallingConfig": { "mode": "AUTO" } });
    }
    Ok(body)
}

/// Strips JSON Schema keywords that Gemini's OpenAPI-subset `Schema` object rejects
/// (such as `additionalProperties`, `$schema`, `minLength`, `maxLength`, `const`),
/// while preserving core types, enums, required fields, and nested structures.
pub(crate) fn sanitize_gemini_schema(schema: &Value) -> Value {
    let Some(obj) = schema.as_object() else {
        return schema.clone();
    };
    let mut out = serde_json::Map::new();
    for (key, value) in obj {
        match key.as_str() {
            "$schema"
            | "additionalProperties"
            | "minLength"
            | "maxLength"
            | "minProperties"
            | "maxProperties"
            | "default"
            | "examples" => continue,
            "const" => {
                if !obj.contains_key("enum") {
                    out.insert("enum".into(), Value::Array(vec![value.clone()]));
                }
            }
            "properties" => {
                if let Some(props) = value.as_object() {
                    let sanitized = props
                        .iter()
                        .map(|(prop_name, prop_schema)| {
                            (prop_name.clone(), sanitize_gemini_schema(prop_schema))
                        })
                        .collect();
                    out.insert("properties".into(), Value::Object(sanitized));
                }
            }
            "items" => {
                out.insert("items".into(), sanitize_gemini_schema(value));
            }
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(out)
}

#[derive(Debug)]
struct PartialFunctionCall {
    id: String,
    name: String,
    arguments: String,
    announced: bool,
}

struct GeminiStream {
    usage: Option<Usage>,
    continuation: Arc<Mutex<Option<GeminiContinuation>>>,
    track_tools: bool,
    emit_reasoning: bool,
    calls: BTreeMap<usize, PartialFunctionCall>,
    candidate_content: Option<Value>,
    finish_reason: Option<TurnFinishReason>,
}

fn is_gemini_thinking_model(model: &str) -> bool {
    let m = model
        .strip_prefix("models/")
        .unwrap_or(model)
        .to_ascii_lowercase();
    m.starts_with("gemini-2.5") || m.starts_with("gemini-3") || m.starts_with("gemini-4")
}

impl SseHandler for GeminiStream {
    fn on_event(&mut self, event: SseEvent) -> AppResult<Flow> {
        let data = event.data.trim();
        if data.is_empty() {
            return Ok(Flow::default());
        }
        let value: Value = serde_json::from_str(data).map_err(|error| bad_chunk(&error, data))?;
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("stream error: {}", error_message(error)),
            ));
        }
        if let Some(block_reason) = value
            .pointer("/promptFeedback/blockReason")
            .and_then(Value::as_str)
        {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("Gemini blocked the request ({block_reason})"),
            ));
        }
        if let Some(metadata) = value.get("usageMetadata").filter(|item| item.is_object()) {
            let candidates_tokens = metadata
                .get("candidatesTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let thoughts_tokens = metadata
                .get("thoughtsTokenCount")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0);
            self.usage = Some(Usage {
                input_tokens: metadata
                    .get("promptTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                output_tokens: candidates_tokens.saturating_add(thoughts_tokens.unwrap_or(0)),
                reasoning_tokens: thoughts_tokens,
                duration_ms: None,
                tps: None,
            });
        }
        let mut flow = Flow::default();
        if let Some(candidates) = value.get("candidates").and_then(Value::as_array) {
            for candidate in candidates {
                let candidate_index = candidate.get("index").and_then(Value::as_u64).unwrap_or(0);
                if candidate_index != 0 {
                    continue;
                }
                if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                    if matches!(
                        reason,
                        "SAFETY" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII"
                    ) {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            format!("Gemini blocked the response ({reason})"),
                        ));
                    }
                    self.finish_reason = Some(match reason {
                        "STOP" => TurnFinishReason::Stop,
                        "MAX_TOKENS" => TurnFinishReason::Length,
                        _ => TurnFinishReason::Other,
                    });
                }
                let Some(parts) = candidate
                    .pointer("/content/parts")
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for (part_index, part) in parts.iter().enumerate() {
                    if let Some(function_call) = part.get("functionCall") {
                        if self.track_tools {
                            let name = function_call
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let arguments = function_call
                                .get("args")
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            let id = function_call
                                .get("id")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or_else(|| self.calls.get(&part_index).map(|call| call.id.clone()))
                                .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
                            let already_announced = self
                                .calls
                                .get(&part_index)
                                .is_some_and(|call| call.announced && call.id == id && call.name == name);
                            let announced = if !id.is_empty() && !name.is_empty() && !already_announced {
                                flow.chunks.push(StreamChunk::ToolCallStart {
                                    id: id.clone(),
                                    name: name.clone(),
                                });
                                true
                            } else {
                                already_announced
                            };
                            self.calls.insert(
                                part_index,
                                PartialFunctionCall {
                                    id,
                                    name,
                                    arguments: arguments.to_string(),
                                    announced,
                                },
                            );
                            if let Some(content) = candidate.get("content") {
                                self.candidate_content = Some(content.clone());
                            }
                        }
                        continue;
                    }
                    if part.get("thought").and_then(Value::as_bool) == Some(true) {
                        if self.emit_reasoning {
                            if let Some(text) = part
                                .get("text")
                                .and_then(Value::as_str)
                                .filter(|text| !text.is_empty())
                            {
                                flow.chunks
                                    .push(StreamChunk::ReasoningDelta(text.to_owned()));
                            }
                        }
                        continue;
                    }
                    if let Some(text) = part
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        flow.chunks.push(StreamChunk::Delta(text.to_owned()));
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
                .calls
                .values()
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                })
                .collect::<Vec<_>>();
            if let Some(content) = self.candidate_content.take().filter(|_| !calls.is_empty()) {
                if let Ok(mut continuation) = self.continuation.lock() {
                    *continuation = Some(GeminiContinuation {
                        content,
                        call_ids: calls.iter().map(|call| call.id.clone()).collect(),
                    });
                }
            } else if let Ok(mut continuation) = self.continuation.lock() {
                *continuation = None;
            }
            chunks.extend(calls.into_iter().map(StreamChunk::ToolCall));
            chunks.push(StreamChunk::TurnComplete(
                if !self.calls.is_empty()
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
impl ProviderAdapter for GeminiAdapter {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        self.stream_multimodal(request, Vec::new(), cancel).await
    }

    async fn stream_multimodal(
        &self,
        request: ChatRequest,
        message_images: Vec<MessageImages>,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        let images = merge_message_images(&request.messages, &message_images)?;
        let model = model_name(&request.model)?;
        let path = format!("models/{model}:streamGenerateContent");
        let url = query_url(&self.cfg.base_url, &path, &[("alt", "sse")]);
        let continuation = self
            .continuation
            .lock()
            .map_err(|_| AppError::internal("Gemini continuation lock poisoned"))?
            .clone();
        let request_body = request_body(&request, continuation.as_ref(), &images)?;
        let builder = self
            .api_key(self.http.post(url))
            .header(ACCEPT, "text/event-stream")
            .json(&request_body);
        match send(builder, Some(&cancel)).await? {
            Some(response) => Ok(sse_stream(
                response,
                cancel,
                GeminiStream {
                    usage: None,
                    continuation: self.continuation.clone(),
                    track_tools: !request.tools.is_empty(),
                    emit_reasoning: request.reasoning_summary != ReasoningSummaryMode::Off,
                    calls: BTreeMap::new(),
                    candidate_content: None,
                    finish_reason: None,
                },
            )),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        let mut result = Vec::new();
        let mut page_token: Option<String> = None;
        for _ in 0..MAX_MODEL_PAGES {
            let url = match page_token.as_deref() {
                Some(token) => query_url(
                    &self.cfg.base_url,
                    "models",
                    &[("pageSize", "100"), ("pageToken", token)],
                ),
                None => query_url(&self.cfg.base_url, "models", &[("pageSize", "100")]),
            };
            let value = get_json(self.api_key(self.http.get(url))).await?;
            let models = value
                .get("models")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AppError::new(
                        ErrorKind::Provider,
                        "Gemini models response has no `models` array",
                    )
                })?;
            for model in models {
                let Some(name) = model.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let id = name.strip_prefix("models/").unwrap_or(name);
                if id.is_empty() || model_name(id).is_err() {
                    continue;
                }
                let supports_generate = model
                    .get("supportedGenerationMethods")
                    .and_then(Value::as_array)
                    .is_some_and(|methods| {
                        methods
                            .iter()
                            .any(|method| method.as_str() == Some("generateContent"))
                    });
                if !supports_generate {
                    continue;
                }
                let display = model
                    .get("displayName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                let max_input_tokens = model
                    .get("inputTokenLimit")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0);
                let max_output_tokens = model
                    .get("outputTokenLimit")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v > 0);
                result.push(RemoteModel {
                    remote_id: id.to_owned(),
                    name: display.to_owned(),
                    context_tokens: None,
                    max_input_tokens,
                    max_output_tokens,
                    reasoning_levels: Vec::new(),
                    is_chat_model: if super::capabilities::is_non_chat_model(id) {
                        Some(false)
                    } else {
                        None
                    },
                });
            }
            page_token = value
                .get("nextPageToken")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty())
                .map(str::to_owned);
            if page_token.is_none() {
                break;
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn gemini_stream_emits_tool_call_start_with_matching_call_id() {
        let mut handler = GeminiStream {
            usage: None,
            continuation: Arc::new(Mutex::new(None)),
            track_tools: true,
            emit_reasoning: false,
            calls: BTreeMap::new(),
            candidate_content: None,
            finish_reason: None,
        };
        let flow = handler
            .on_event(SseEvent {
                event: None,
                data: json!({
                    "candidates": [{
                        "index": 0,
                        "content": {
                            "role": "model",
                            "parts": [{
                                "functionCall": {
                                    "name": "mc_web_fetch",
                                    "args": { "url": "https://example.com" }
                                }
                            }]
                        }
                    }]
                })
                .to_string(),
            })
            .unwrap();
        let start_id = match flow.chunks.as_slice() {
            [StreamChunk::ToolCallStart { id, name }] => {
                assert_eq!(name, "mc_web_fetch");
                assert!(!id.is_empty());
                id.clone()
            }
            other => panic!("expected ToolCallStart, got {other:?}"),
        };
        let end_chunks = handler.on_end();
        assert!(matches!(
            end_chunks.first(),
            Some(StreamChunk::ToolCall(call)) if call.id == start_id && call.name == "mc_web_fetch"
        ));
    }
}
