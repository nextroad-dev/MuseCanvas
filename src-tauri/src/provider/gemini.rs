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

    fn completed_at_eof(&self) -> bool {
        self.finish_reason.is_some()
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
    use crate::contract::{AuthMode, Protocol};
    use axum::routing::get;
    use axum::Router;
    use tokio_util::sync::CancellationToken;

    fn gemini_request(model: &str) -> ChatRequest {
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

    fn image() -> ImagePart {
        ImagePart {
            mime_type: "image/png".into(),
            base64_data: "aGVsbG8=".into(),
            detail: None,
            asset_id: None,
        }
    }

    fn handler(track_tools: bool, emit_reasoning: bool) -> GeminiStream {
        GeminiStream {
            usage: None,
            continuation: Arc::new(Mutex::new(None)),
            track_tools,
            emit_reasoning,
            calls: BTreeMap::new(),
            candidate_content: None,
            finish_reason: None,
        }
    }

    fn sse(payload: Value) -> SseEvent {
        SseEvent {
            event: None,
            data: payload.to_string(),
        }
    }

    fn poison_continuation(cont: &Arc<Mutex<Option<GeminiContinuation>>>) {
        let cloned = cont.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = cloned.lock().unwrap();
            panic!("poison continuation lock");
        }));
    }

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

    #[test]
    fn model_name_validates_and_strips_prefix() {
        assert_eq!(model_name("models/gemini-2.5-pro").unwrap(), "gemini-2.5-pro");
        assert_eq!(model_name("gemini_3.0-preview").unwrap(), "gemini_3.0-preview");
        assert_eq!(model_name("").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(model_name("bad/id").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(model_name("bad id").unwrap_err().kind, ErrorKind::Invalid);
    }

    #[test]
    fn request_body_covers_images_system_tools_and_thinking_edges() {
        let mut req = gemini_request("gemini-2.5-pro");
        req.system = Some("sys".into());
        req.temperature = Some(0.5);
        req.max_tokens = Some(2048);
        req.messages = vec![
            msg(MessageRole::User, ""),
            msg(MessageRole::System, "ignored system"),
            ChatMessage {
                role: MessageRole::Assistant,
                content: "plan".into(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "mc_web_search".into(),
                    arguments: r#"{"query":"x"}"#.into(),
                }],
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            msg(MessageRole::Assistant, "hello"),
            ChatMessage {
                role: MessageRole::Tool,
                content: "result".into(),
                tool_calls: Vec::new(),
                tool_call_id: Some("call_1".into()),
                tool_call_name: Some("mc_web_search".into()),
                images: Vec::new(),
            },
        ];
        let mut images = BTreeMap::new();
        images.insert(0usize, vec![image()]);
        let body = request_body(&req, None, &images).unwrap();
        assert_eq!(body["systemInstruction"], json!({"parts": [{"text": "sys"}]}));
        assert_eq!(body["generationConfig"]["temperature"], json!(0.5));
        assert_eq!(body["generationConfig"]["maxOutputTokens"], json!(2048));
        assert_eq!(
            body["contents"][0],
            json!({"role": "user", "parts": [{"inlineData": {"mimeType": "image/png", "data": "aGVsbG8="}}]})
        );
        assert_eq!(
            body["contents"][1],
            json!({"role": "model", "parts": [
                {"text": "plan"},
                {"functionCall": {"name": "mc_web_search", "args": {"query": "x"}}}
            ]})
        );
        assert_eq!(body["contents"][2], json!({"role": "model", "parts": [{"text": "hello"}]}));
        assert_eq!(
            body["contents"][3],
            json!({"role": "user", "parts": [{"functionResponse": {"name": "mc_web_search", "response": {"result": "result"}}}]})
        );

        let mut malformed = gemini_request("gemini-2.5-pro");
        malformed.messages = vec![ChatMessage {
            role: MessageRole::Assistant,
            content: String::new(),
            tool_calls: vec![ToolCall {
                id: "call_bad".into(),
                name: "f".into(),
                arguments: "not-json".into(),
            }],
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }];
        let err = request_body(&malformed, None, &BTreeMap::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("malformed arguments"));

        let mut missing_tool_name = gemini_request("gemini-2.5-pro");
        missing_tool_name.messages = vec![ChatMessage {
            role: MessageRole::Tool,
            content: "result".into(),
            tool_calls: Vec::new(),
            tool_call_id: Some("c1".into()),
            tool_call_name: None,
            images: Vec::new(),
        }];
        let err = request_body(&missing_tool_name, None, &BTreeMap::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("missing its function name"));

        // Effort thinking arm is a no-op for Gemini.
        let mut effort = gemini_request("gemini-2.5-pro");
        effort.thinking = Some(ThinkingSetting::Effort { value: "low".into() });
        let body = request_body(&effort, None, &BTreeMap::new()).unwrap();
        assert!(body.get("generationConfig").is_none());

        // Default includeThoughts for known thinking models.
        let mut thoughts = gemini_request("models/gemini-3-pro");
        thoughts.reasoning_summary = ReasoningSummaryMode::Concise;
        let body = request_body(&thoughts, None, &BTreeMap::new()).unwrap();
        assert_eq!(
            body["generationConfig"]["thinkingConfig"],
            json!({"includeThoughts": true})
        );
        for model in ["gemini-2.5-pro", "gemini-4-ultra", "gpt-4o"] {
            let mut req = gemini_request(model);
            req.reasoning_summary = ReasoningSummaryMode::Concise;
            let body = request_body(&req, None, &BTreeMap::new()).unwrap();
            if model == "gpt-4o" {
                assert!(body.get("generationConfig").is_none());
            } else {
                assert_eq!(
                    body["generationConfig"]["thinkingConfig"],
                    json!({"includeThoughts": true})
                );
            }
        }
    }

    #[test]
    fn sanitize_gemini_schema_covers_non_object_and_present_enum() {
        assert_eq!(sanitize_gemini_schema(&json!("raw")), json!("raw"));
        let preserved = sanitize_gemini_schema(&json!({"const": "a", "enum": ["a", "b"]}));
        assert_eq!(preserved, json!({"enum": ["a", "b"]}));
        let non_object_props = sanitize_gemini_schema(&json!({"properties": "nope", "type": "object"}));
        assert_eq!(non_object_props, json!({"type": "object"}));
        let nested = sanitize_gemini_schema(&json!({
            "properties": {
                "a": {"type": "string", "maxLength": 5},
                "b": {"const": "fixed"}
            },
            "items": {"type": "number", "minLength": 1}
        }));
        assert_eq!(
            nested,
            json!({
                "properties": {
                    "a": {"type": "string"},
                    "b": {"enum": ["fixed"]}
                },
                "items": {"type": "number"}
            })
        );
    }

    #[test]
    fn stream_event_covers_errors_block_reasons_and_finish_reasons() {
        let mut h = handler(false, false);
        assert!(h
            .on_event(SseEvent {
                event: None,
                data: "  ".into(),
            })
            .unwrap()
            .chunks
            .is_empty());

        let err = h
            .on_event(sse(json!({"error": {"message": "boom", "type": "bad"}})))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("boom (bad)"));

        let err = h
            .on_event(sse(json!({"promptFeedback": {"blockReason": "SAFETY"}})))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("blocked the request (SAFETY)"));

        let err = h
            .on_event(sse(json!({
                "candidates": [{"index": 0, "finishReason": "BLOCKLIST"}]
            })))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("blocked the response (BLOCKLIST)"));

        // Non-zero candidate index is ignored.
        let flow = h
            .on_event(sse(json!({
                "candidates": [{"index": 1, "content": {"parts": [{"text": "skipped"}]}}]
            })))
            .unwrap();
        assert!(flow.chunks.is_empty());

        // MAX_TOKENS maps to Length; unknown reason maps to Other.
        assert!(h
            .on_event(sse(json!({
                "candidates": [{"index": 0, "finishReason": "MAX_TOKENS", "content": {"parts": [{"text": "cut"}]}}]
            })))
            .unwrap()
            .chunks
            .iter()
            .any(|c| matches!(c, StreamChunk::Delta(t) if t == "cut")));
        assert_eq!(h.finish_reason, Some(TurnFinishReason::Length));

        assert!(h
            .on_event(sse(json!({"candidates": [{"index": 0, "finishReason": "RECITATION"}]})))
            .unwrap()
            .chunks
            .is_empty());
        assert_eq!(h.finish_reason, Some(TurnFinishReason::Other));

        // functionCall part while tool tracking is disabled is still skipped cleanly.
        assert!(h
            .on_event(sse(json!({
                "candidates": [{"index": 0, "content": {"parts": [{"functionCall": {"name": "f", "args": {}}}]}}]
            })))
            .unwrap()
            .chunks
            .is_empty());

        // Usage metadata with reasoning tokens.
        h.on_event(sse(json!({
            "usageMetadata": {"promptTokenCount": 11, "candidatesTokenCount": 4, "thoughtsTokenCount": 2},
            "candidates": []
        })))
        .unwrap();
        let usage = h.usage.as_ref().unwrap();
        assert_eq!(usage.input_tokens, 11);
        assert_eq!(usage.output_tokens, 6);
        assert_eq!(usage.reasoning_tokens, Some(2));

        // Empty text / missing text parts produce no deltas.
        assert!(h
            .on_event(sse(json!({
                "candidates": [{"index": 0, "content": {"parts": [
                    {"text": ""},
                    {"text": "ok"},
                    {"no_text": true}
                ]}}]
            })))
            .unwrap()
            .chunks
            .iter()
            .any(|c| matches!(c, StreamChunk::Delta(t) if t == "ok")));

        // No candidates key at all.
        assert!(h
            .on_event(sse(json!({"usageMetadata": {"promptTokenCount": 1}})))
            .unwrap()
            .chunks
            .is_empty());

        // Emit reasoning branches: thought parts with text, empty text, and missing text.
        let mut reasoning = handler(false, true);
        let flow = reasoning
            .on_event(sse(json!({
                "candidates": [{"index": 0, "content": {"parts": [
                    {"thought": true, "text": "hmm"},
                    {"thought": true, "text": ""},
                    {"thought": true}
                ]}}]
            })))
            .unwrap();
        assert_eq!(flow.chunks, vec![StreamChunk::ReasoningDelta("hmm".into())]);
        // Thought parts are suppressed when reasoning emission is off.
        let mut no_reasoning = handler(false, false);
        let flow = no_reasoning
            .on_event(sse(json!({
                "candidates": [{"index": 0, "content": {"parts": [{"thought": true, "text": "hidden"}]}}]
            })))
            .unwrap();
        assert!(flow.chunks.is_empty());
    }

    #[test]
    fn stream_tool_call_covers_default_args_duplicate_announcement_and_tracking() {
        let mut h = handler(true, false);
        let first = h
            .on_event(sse(json!({
                "candidates": [{
                    "index": 0,
                    "content": {"role": "model", "parts": [
                        {"functionCall": {"id": "fc_1", "name": "f"}},
                        {"functionCall": {"id": "fc_2", "name": "h", "args": {"x": 1}}}
                    ]}
                }]
            })))
            .unwrap();
        assert_eq!(
            first.chunks,
            vec![
                StreamChunk::ToolCallStart { id: "fc_1".into(), name: "f".into() },
                StreamChunk::ToolCallStart { id: "fc_2".into(), name: "h".into() }
            ]
        );

        // Repeated identical function calls do not re-announce.
        let second = h
            .on_event(sse(json!({
                "candidates": [{
                    "index": 0,
                    "content": {"role": "model", "parts": [
                        {"functionCall": {"id": "fc_1", "name": "f"}},
                        {"functionCall": {"id": "fc_2", "name": "h", "args": {"x": 1}}}
                    ]}
                }]
            })))
            .unwrap();
        assert!(second.chunks.is_empty());

        // Missing id generates one; missing/empty name prevents announcement.
        let third = h
            .on_event(sse(json!({
                "candidates": [{
                    "index": 0,
                    "content": {"role": "model", "parts": [
                        {"functionCall": {"id": "fc_1", "name": "f"}},
                        {"functionCall": {"id": "fc_2", "name": "h", "args": {"x": 1}}},
                        {"functionCall": {"args": {"y": 2}}},
                        {"functionCall": {"id": "fc_empty_name", "name": "", "args": {}}}
                    ]}
                }]
            })))
            .unwrap();
        assert!(third.chunks.is_empty());

        let end = h.on_end();
        assert!(end.iter().any(|c| matches!(c, StreamChunk::ToolCall(call) if call.id == "fc_1" && call.arguments == "{}")));
        assert!(end.iter().any(|c| matches!(c, StreamChunk::ToolCall(call) if call.id == "fc_2")));
        assert!(matches!(end.last(), Some(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls))));

        // Length finish reason is preserved even with tool calls.
        let mut truncated = handler(true, false);
        truncated
            .on_event(sse(json!({
                "candidates": [{
                    "index": 0,
                    "finishReason": "MAX_TOKENS",
                    "content": {"role": "model", "parts": [{"functionCall": {"id": "fc_cut", "name": "f", "args": {}}}]}
                }]
            })))
            .unwrap();
        assert!(matches!(
            truncated.on_end().last(),
            Some(StreamChunk::TurnComplete(TurnFinishReason::Length))
        ));
    }

    #[test]
    fn on_end_covers_continuation_paths_and_poisoned_locks() {
        let mut with_call = handler(true, false);
        with_call.calls.insert(
            0,
            PartialFunctionCall {
                id: "fc_1".into(),
                name: "f".into(),
                arguments: "{}".into(),
                announced: true,
            },
        );
        with_call.candidate_content = Some(json!({"role": "model"}));
        poison_continuation(&with_call.continuation);
        let chunks = with_call.on_end();
        assert!(matches!(chunks.first(), Some(StreamChunk::ToolCall(_))));

        // Candidate content without calls takes the clear branch.
        let mut no_calls = handler(true, false);
        let chunks = no_calls.on_end();
        assert!(matches!(
            chunks.as_slice(),
            [StreamChunk::TurnComplete(TurnFinishReason::Other)]
        ));

        // Poisoned lock with no candidate content/calls still completes.
        let mut poisoned_empty = handler(true, false);
        poisoned_empty.finish_reason = Some(TurnFinishReason::Length);
        poison_continuation(&poisoned_empty.continuation);
        assert_eq!(
            poisoned_empty.on_end(),
            vec![StreamChunk::TurnComplete(TurnFinishReason::Length)]
        );
    }

    #[tokio::test]
    async fn stream_multimodal_reports_poisoned_continuation_lock() {
        let adapter = GeminiAdapter::new(
            ProviderConfig {
                protocol: Protocol::Gemini,
                base_url: "http://127.0.0.1:1".into(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
            reqwest::Client::new(),
        );
        poison_continuation(&adapter.continuation);
        let err = adapter
            .stream(gemini_request("gemini-2.5-pro"), CancellationToken::new())
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("lock poisoned"));
    }

    #[tokio::test]
    async fn list_models_reports_missing_models_and_token_limits() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route(
                "/missing/v1beta/models",
                get(|| async { axum::Json(json!({"object": "list"})) }),
            )
            .route(
                "/ok/v1beta/models",
                get(|| async {
                    axum::Json(json!({
                        "models": [
                            {"name": "models/gemini-2.5-pro", "displayName": "Gemini 2.5 Pro", "supportedGenerationMethods": ["generateContent"], "inputTokenLimit": 1048576, "outputTokenLimit": 65536},
                            {"name": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"], "inputTokenLimit": 5000000000u64, "outputTokenLimit": 0},
                            {"name": "models/embedding-001", "supportedGenerationMethods": ["generateContent"], "inputTokenLimit": 0, "outputTokenLimit": 8192},
                            {"name": "models/bad model", "supportedGenerationMethods": ["generateContent"]},
                            {"name": "models/no-generate", "supportedGenerationMethods": ["embedContent"]},
                            {"name": "", "supportedGenerationMethods": ["generateContent"]},
                            {"displayName": "no-name"}
                        ]
                    }))
                }),
            );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let missing = GeminiAdapter::new(
            ProviderConfig {
                protocol: Protocol::Gemini,
                base_url: format!("http://{addr}/missing/v1beta"),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
            client.clone(),
        );
        let err = missing.list_models().await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("no `models` array"));

        let adapter = GeminiAdapter::new(
            ProviderConfig {
                protocol: Protocol::Gemini,
                base_url: format!("http://{addr}/ok/v1beta"),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
            client,
        );
        let models = adapter.list_models().await.unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].remote_id, "gemini-2.5-pro");
        assert_eq!(models[0].max_input_tokens, Some(1_048_576));
        assert_eq!(models[0].max_output_tokens, Some(65_536));
        assert_eq!(models[1].max_input_tokens, None);
        assert_eq!(models[1].max_output_tokens, None);
        assert_eq!(models[2].remote_id, "embedding-001");
        assert_eq!(models[2].max_input_tokens, None);
        assert_eq!(models[2].max_output_tokens, Some(8192));
        assert_eq!(models[2].is_chat_model, Some(false));
    }
}
