//! OpenAI Chat Completions (`POST {base}/chat/completions`, `GET {base}/models`).

use super::http::{bad_chunk, endpoint, error_message, get_json, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppError, AppResult, ErrorKind, RemoteModel, Usage};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::ACCEPT;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

pub struct OpenAiChatAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl OpenAiChatAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self { cfg, http }
    }
}

fn request_body(req: &ChatRequest) -> Value {
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    if let Some(system) = req.system.as_deref().filter(|s| !s.is_empty()) {
        messages.push(json!({"role": "system", "content": system}));
    }
    messages.extend(req.messages.iter().map(|m| json!({"role": m.role.as_str(), "content": m.content})));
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
        body["max_tokens"] = json!(n);
    }
    body
}

/// Collects `choices[0].delta.content`; usage (sent in a final chunk when
/// `include_usage` is set) is reported once at the end.
#[derive(Default)]
struct OpenAiStream {
    usage: Option<Usage>,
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
            return Err(AppError::new(ErrorKind::Provider, format!("stream error: {}", error_message(err))));
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            self.usage = Some(Usage { input_tokens: n("prompt_tokens"), output_tokens: n("completion_tokens") });
        }
        let mut flow = Flow::default();
        if let Some(text) = v.pointer("/choices/0/delta/content").and_then(Value::as_str) {
            if !text.is_empty() {
                flow.chunks.push(StreamChunk::Delta(text.to_owned()));
            }
        }
        Ok(flow)
    }

    fn on_end(&mut self) -> Vec<StreamChunk> {
        self.usage.take().map(StreamChunk::Usage).into_iter().collect()
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiChatAdapter {
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        let builder = self
            .http
            .post(endpoint(&self.cfg.base_url, "chat/completions"))
            .bearer_auth(&self.cfg.api_key)
            .header(ACCEPT, "text/event-stream")
            .json(&request_body(&req));
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(resp, cancel, OpenAiStream::default())),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        let v = get_json(self.http.get(endpoint(&self.cfg.base_url, "models")).bearer_auth(&self.cfg.api_key)).await?;
        let data = v
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| AppError::new(ErrorKind::Provider, "models response has no `data` array"))?;
        Ok(data
            .iter()
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .map(|id| RemoteModel { remote_id: id.to_owned(), name: id.to_owned() })
            .collect())
    }
}
