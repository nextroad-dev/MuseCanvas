//! OpenAI Responses protocol adapter (`POST {base}/responses`, `GET {base}/models`).
//! Supports both standard OpenAI Responses API (`AuthMode::ApiKey`) and
//! ChatGPT/Codex backend Responses (`AuthMode::CodexOAuth`).

use super::http::{bad_chunk, endpoint, error_message, get_json, send};
use super::sse::{sse_stream, Flow, SseEvent, SseHandler};
use super::{ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppError, AppResult, AuthMode, ErrorKind, MessageRole, RemoteModel, Usage};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::ACCEPT;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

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
}

impl OpenAiResponsesAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self { cfg, http }
    }
}

fn build_input_items(req: &ChatRequest) -> Vec<Value> {
    req.messages
        .iter()
        .map(|m| {
            let content_type = match m.role {
                MessageRole::Assistant => "output_text",
                _ => "input_text",
            };
            json!({
                "type": "message",
                "role": m.role.as_str(),
                "content": [{ "type": content_type, "text": m.content }],
            })
        })
        .collect()
}

fn request_body(req: &ChatRequest, auth_mode: AuthMode) -> Value {
    let input = build_input_items(req);
    let system = req.system.as_deref().filter(|s| !s.is_empty());
    match auth_mode {
        AuthMode::CodexOAuth => {
            json!({
                "model": req.model,
                "instructions": system.unwrap_or("You are a helpful assistant."),
                "input": input,
                "stream": true,
                "store": false,
            })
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
            body
        }
    }
}

#[derive(Default)]
struct ResponsesStream {
    usage: Option<Usage>,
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
            "response.completed" => {
                if let Some(u) = v.pointer("/response/usage").filter(|u| u.is_object()) {
                    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                    self.usage = Some(Usage {
                        input_tokens: n("input_tokens"),
                        output_tokens: n("output_tokens"),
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
        self.usage.take().map(StreamChunk::Usage).into_iter().collect()
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiResponsesAdapter {
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        let mut builder = self
            .http
            .post(endpoint(&self.cfg.base_url, "responses"))
            .bearer_auth(&self.cfg.api_key)
            .header(ACCEPT, "text/event-stream");

        if self.cfg.auth_mode == AuthMode::CodexOAuth {
            builder = builder.header("originator", "codex_cli_rs");
            if let Some(account_id) = self.cfg.account_id.as_deref().filter(|s| !s.is_empty()) {
                builder = builder.header("chatgpt-account-id", account_id);
            }
        }

        builder = builder.json(&request_body(&req, self.cfg.auth_mode));
        match send(builder, Some(&cancel)).await? {
            Some(resp) => Ok(sse_stream(resp, cancel, ResponsesStream::default())),
            None => Ok(stream::empty().boxed()),
        }
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        if self.cfg.auth_mode == AuthMode::CodexOAuth {
            return Ok(CODEX_DEFAULT_MODELS
                .iter()
                .map(|&id| RemoteModel {
                    remote_id: id.to_owned(),
                    name: id.to_owned(),
                })
                .collect());
        }
        let v = get_json(
            self.http
                .get(endpoint(&self.cfg.base_url, "models"))
                .bearer_auth(&self.cfg.api_key),
        )
        .await?;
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
