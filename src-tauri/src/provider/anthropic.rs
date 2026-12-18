//! Anthropic Messages (`POST {base}/messages`, `GET {base}/models`).

use super::http::{bad_chunk, endpoint, error_message, get_json, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppError, AppResult, ErrorKind, MessageRole, RemoteModel, Usage};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::ACCEPT;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const DEFAULT_MAX_TOKENS: u32 = 4096;
/// Safety cap on `GET /models` pagination.
const MAX_MODEL_PAGES: usize = 20;

pub struct AnthropicAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl AnthropicAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self { cfg, http }
    }

    fn authed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder.header("x-api-key", &self.cfg.api_key).header("anthropic-version", ANTHROPIC_VERSION)
    }
}

fn request_body(req: &ChatRequest) -> Value {
    // Anthropic takes the system prompt top-level; fold any system-role history in too.
    let mut system: Vec<&str> = req.system.as_deref().filter(|s| !s.is_empty()).into_iter().collect();
    let mut messages = Vec::with_capacity(req.messages.len());
    for m in &req.messages {
        match m.role {
            MessageRole::User | MessageRole::Assistant => {
                messages.push(json!({"role": m.role.as_str(), "content": m.content}));
            }
            MessageRole::System => system.push(&m.content),
            MessageRole::Tool => {}
        }
    }
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": messages,
        "stream": true,
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    body
}

/// Input usage arrives in `message_start`, cumulative output usage in `message_delta`;
/// the combined usage is reported once at the end.
#[derive(Default)]
struct AnthropicStream {
    usage: Option<Usage>,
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
        let kind = v.get("type").and_then(Value::as_str).or(ev.event.as_deref()).unwrap_or("");
        match kind {
            "message_start" => {
                if let Some(u) = v.pointer("/message/usage") {
                    let usage = self.usage.get_or_insert_with(Usage::default);
                    usage.input_tokens = input_tokens(u).unwrap_or(0);
                    usage.output_tokens = tokens(u, "output_tokens").unwrap_or(0);
                }
                Ok(Flow::default())
            }
            "content_block_delta" => {
                let delta = v.get("delta");
                let is_text = delta.and_then(|d| d.get("type")).and_then(Value::as_str) == Some("text_delta");
                match delta.and_then(|d| d.get("text")).and_then(Value::as_str) {
                    Some(text) if is_text && !text.is_empty() => Ok(Flow::chunk(StreamChunk::Delta(text.to_owned()))),
                    _ => Ok(Flow::default()),
                }
            }
            "message_delta" => {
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
                let msg = v.get("error").map(error_message).unwrap_or_else(|| data.to_owned());
                Err(AppError::new(ErrorKind::Provider, format!("stream error: {msg}")))
            }
            // ping, content_block_start / content_block_stop and future event types
            _ => Ok(Flow::default()),
        }
    }

    fn on_end(&mut self) -> Vec<StreamChunk> {
        self.usage.take().map(StreamChunk::Usage).into_iter().collect()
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

#[async_trait]
impl ProviderAdapter for AnthropicAdapter {
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        let builder = self
            .authed(self.http.post(endpoint(&self.cfg.base_url, "messages")))
            .header(ACCEPT, "text/event-stream")
            .json(&request_body(&req));
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(resp, cancel, AnthropicStream::default())),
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
            let data = v
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::new(ErrorKind::Provider, "models response has no `data` array"))?;
            models.extend(data.iter().filter_map(|m| {
                let id = m.get("id").and_then(Value::as_str)?;
                let name = m.get("display_name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(id);
                Some(RemoteModel { remote_id: id.to_owned(), name: name.to_owned() })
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
}
