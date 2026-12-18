//! OpenAI Responses protocol adapter (Phase 0 stub; implemented in Phase 1).
//! Supports both standard OpenAI Responses API and ChatGPT/Codex backend Responses.

use super::{ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppError, AppResult, RemoteModel};
use async_trait::async_trait;
use futures_util::stream::BoxStream;
use tokio_util::sync::CancellationToken;

pub struct OpenAiResponsesAdapter {
    _cfg: ProviderConfig,
    _http: reqwest::Client,
}

impl OpenAiResponsesAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self { _cfg: cfg, _http: http }
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiResponsesAdapter {
    async fn stream(
        &self,
        _req: ChatRequest,
        _cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        Err(AppError::not_implemented())
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        Err(AppError::not_implemented())
    }
}
