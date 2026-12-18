//! Provider adapters: one implementation of [`ProviderAdapter`] per wire protocol.
//!
//! Adapters are stateless wrappers around a shared `reqwest::Client`; they translate a
//! [`ChatRequest`] into the protocol's HTTP/SSE call and yield [`StreamChunk`]s.
//! Error classification: HTTP 401/403 -> `Auth`, 429 -> `RateLimit`, other non-2xx ->
//! `Provider`, transport failures -> `Network`.

pub mod anthropic;
mod http;
pub mod openai_chat;
pub mod openai_responses;
mod sse;
#[cfg(test)]
mod tests;

use crate::contract::{AppError, AppResult, AuthMode, MessageRole, Protocol, RemoteModel, Usage};
use async_trait::async_trait;
use futures_util::stream::BoxStream;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Remote model id (`models.remote_id`).
    pub model: String,
    pub system: Option<String>,
    /// History in chronological order; only `user` / `assistant` roles.
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderConfig {
    pub protocol: Protocol,
    /// Base URL without trailing slash, e.g. `https://api.openai.com/v1`.
    pub base_url: String,
    pub api_key: String,
    pub auth_mode: AuthMode,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamChunk {
    Delta(String),
    Usage(Usage),
}

#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    /// Starts a streaming completion. The returned stream ends when the provider
    /// finishes or when `cancel` fires (then it simply ends, without an error).
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>>;

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>>;
}

pub fn adapter_for(cfg: ProviderConfig, http: reqwest::Client) -> AppResult<Box<dyn ProviderAdapter>> {
    match cfg.protocol {
        Protocol::OpenAiChat => Ok(Box::new(openai_chat::OpenAiChatAdapter::new(cfg, http))),
        Protocol::OpenAiResponses => Ok(Box::new(openai_responses::OpenAiResponsesAdapter::new(cfg, http))),
        Protocol::Anthropic => Ok(Box::new(anthropic::AnthropicAdapter::new(cfg, http))),
        other => Err(AppError::invalid(format!("protocol {} is not supported yet", other.as_str()))),
    }
}
