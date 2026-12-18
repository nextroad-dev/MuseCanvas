//! Anthropic Messages (`POST {base}/messages`, `GET {base}/models`).
#![allow(dead_code, unused_variables)]

use super::{ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::contract::{AppError, AppResult, RemoteModel};
use async_trait::async_trait;
use futures_util::stream::BoxStream;
use tokio_util::sync::CancellationToken;

pub struct AnthropicAdapter {
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl AnthropicAdapter {
    pub fn new(cfg: ProviderConfig, http: reqwest::Client) -> Self {
        Self { cfg, http }
    }
}

#[async_trait]
impl ProviderAdapter for AnthropicAdapter {
    async fn stream(
        &self,
        req: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        Err(AppError::not_implemented())
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
        Err(AppError::not_implemented())
    }
}
