//! Provider adapters: one implementation of [`ProviderAdapter`] per wire protocol.
//!
//! Adapters are stateless wrappers around a shared `reqwest::Client`; they translate a
//! [`ChatRequest`] into the protocol's HTTP/SSE call and yield [`StreamChunk`]s.
//! Error classification: HTTP 401/403 -> `Auth`, 429 -> `RateLimit`, other non-2xx ->
//! `Provider`, transport failures -> `Network`.

pub mod anthropic;
pub mod capabilities;
pub mod catalog;
pub mod gemini;
mod http;
pub mod image;
pub mod openai_chat;
pub mod openai_responses;
mod sse;
#[cfg(test)]
mod tests;

use crate::contract::{
    AppError, AppResult, AuthMode, MessageRole, Protocol, ReasoningSummaryMode, RemoteModel,
    ThinkingSetting, Usage,
};
use async_trait::async_trait;
use base64::Engine;
use futures_util::stream::BoxStream;
use serde_json::Value;
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

/// Provider requests stop if no body data arrives for two minutes or a response
/// takes more than fifteen minutes. These limits also cover reasoning-only turns.
pub const STREAM_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
pub const STREAM_TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Allowed raster image MIME types for outbound multimodal payloads.
pub const ALLOWED_IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp"];

/// Validated raster image part attached to a user message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePart {
    pub mime_type: String,
    pub base64_data: String,
    /// Optional provider detail hint (`auto` | `low` | `high`).
    pub detail: Option<String>,
    pub asset_id: Option<String>,
}

/// Maps a 0-based `ChatRequest.messages` index to its explicitly attached images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageImages {
    pub message_index: usize,
    pub images: Vec<ImagePart>,
}

/// Validates image attachments before any adapter serializes outbound JSON.
pub fn validate_message_images(
    messages: &[ChatMessage],
    message_images: &[MessageImages],
) -> AppResult<BTreeMap<usize, Vec<ImagePart>>> {
    let mut map: BTreeMap<usize, Vec<ImagePart>> = BTreeMap::new();
    for entry in message_images {
        let msg = messages.get(entry.message_index).ok_or_else(|| {
            AppError::invalid(format!(
                "图像附件引用的消息下标越界：{}",
                entry.message_index
            ))
        })?;
        if msg.role != MessageRole::User {
            return Err(AppError::invalid("仅用户消息允许携带图像附件"));
        }
        for img in &entry.images {
            let mime = img.mime_type.trim().to_ascii_lowercase();
            if !ALLOWED_IMAGE_MIMES.contains(&mime.as_str()) {
                return Err(AppError::invalid(format!(
                    "不支持的图像 MIME 类型：{}（仅支持 PNG/JPEG/WebP）",
                    img.mime_type
                )));
            }
            let b64 = img.base64_data.trim();
            if b64.is_empty() {
                return Err(AppError::invalid("图像 Base64 数据为空"));
            }
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| AppError::invalid("图像 Base64 数据格式无效"))?;
            if let Some(detail) = img.detail.as_deref() {
                if !matches!(detail, "auto" | "low" | "high") {
                    return Err(AppError::invalid(format!(
                        "不支持的图像 detail 参数：{detail}"
                    )));
                }
            }
            map.entry(entry.message_index).or_default().push(ImagePart {
                mime_type: mime,
                base64_data: b64.to_owned(),
                detail: img.detail.clone(),
                asset_id: img.asset_id.clone(),
            });
        }
    }
    Ok(map)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDefinition {
    /// Stable protocol-safe alias assigned by the Rust tool registry.
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    /// Provider-visible alias; the runtime resolves it through the registry.
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnFinishReason {
    Stop,
    ToolCalls,
    Length,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub tool_call_name: Option<String>,
    /// Validated raster images owned directly by this user message so they survive
    /// tool-loop turns and `trim_context` without index drift.
    pub images: Vec<ImagePart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Remote model id (`models.remote_id`).
    pub model: String,
    pub system: Option<String>,
    /// History in chronological order. Tool exchanges exist only in this run's context.
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    /// Omitted for the provider/model default. The runtime validates this against
    /// model-specific capability rules before building the request.
    pub thinking: Option<ThinkingSetting>,
    /// Controls whether and how reasoning summaries are requested and emitted.
    pub reasoning_summary: ReasoningSummaryMode,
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
    ReasoningDelta(String),
    ToolCallStart { id: String, name: String },
    ToolCall(ToolCall),
    TurnComplete(TurnFinishReason),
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

    /// Starts a streaming completion with typed raster image parts attached to user
    /// messages. Callers MUST verify model vision support before invoking.
    async fn stream_multimodal(
        &self,
        req: ChatRequest,
        message_images: Vec<MessageImages>,
        cancel: CancellationToken,
    ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
        if message_images.is_empty() {
            return self.stream(req, cancel).await;
        }
        Err(AppError::invalid(
            "当前协议适配器未实现经验证的图像输入格式，请切换已验证视觉能力的模型",
        ))
    }

    async fn list_models(&self) -> AppResult<Vec<RemoteModel>>;
}

pub fn adapter_for(
    cfg: ProviderConfig,
    http: reqwest::Client,
) -> AppResult<Box<dyn ProviderAdapter>> {
    match cfg.protocol {
        Protocol::OpenAiChat => Ok(Box::new(openai_chat::OpenAiChatAdapter::new(cfg, http))),
        Protocol::OpenAiResponses => Ok(Box::new(openai_responses::OpenAiResponsesAdapter::new(
            cfg, http,
        ))),
        Protocol::Anthropic => Ok(Box::new(anthropic::AnthropicAdapter::new(cfg, http))),
        Protocol::Gemini => Ok(Box::new(gemini::GeminiAdapter::new(cfg, http))),
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use futures_util::stream::{self, StreamExt};

    struct DummyAdapter;

    #[async_trait::async_trait]
    impl ProviderAdapter for DummyAdapter {
        async fn stream(
            &self,
            _req: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
            Ok(stream::empty::<AppResult<StreamChunk>>().boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn validate_message_images_rejects_empty_base64() {
        let messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "hello".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }];
        let images = vec![MessageImages {
            message_index: 0,
            images: vec![ImagePart {
                mime_type: "image/png".into(),
                base64_data: "   ".into(),
                detail: None,
                asset_id: None,
            }],
        }];
        let err = validate_message_images(&messages, &images).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
        assert!(err.message.contains("Base64"));
    }

    #[tokio::test]
    async fn default_stream_multimodal_forwards_empty_and_rejects_images() {
        let adapter = DummyAdapter;
        let req = ChatRequest {
            model: "m".into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: crate::contract::ReasoningSummaryMode::Off,
        };
        let streamed = adapter
            .stream_multimodal(req.clone(), Vec::new(), CancellationToken::new())
            .await
            .unwrap();
        assert!(streamed.collect::<Vec<_>>().await.is_empty());

        let err = adapter
            .stream_multimodal(
                req,
                vec![MessageImages {
                    message_index: 0,
                    images: vec![ImagePart {
                        mime_type: "image/png".into(),
                        base64_data: "aGVsbG8=".into(),
                        detail: None,
                        asset_id: None,
                    }],
                }],
                CancellationToken::new(),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
    }
}
