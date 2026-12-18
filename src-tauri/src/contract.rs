//! Interface contract shared by every backend module and mirrored 1:1 in
//! `src/lib/contract.ts`. All types serialize as camelCase JSON.
//!
//! Conventions: ids are UUID v7 strings, timestamps are unix milliseconds (`i64`).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Mutex;

// ---------------------------------------------------------------- errors

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    NotFound,
    Invalid,
    Auth,
    Network,
    RateLimit,
    Provider,
    Internal,
}

/// The error type of every Tauri command and backend function.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[error("{kind:?}: {message}")]
pub struct AppError {
    pub kind: ErrorKind,
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }
    /// Placeholder used by phase-0 stubs.
    pub fn not_implemented() -> Self {
        Self::internal("not implemented")
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => Self::not_found("record not found"),
            other => Self::internal(other.to_string()),
        }
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        Self::internal(e.to_string())
    }
}

/// Generates `as_str` / `FromStr` for enums stored as TEXT in SQLite, using
/// exactly the same strings as their serde representation.
macro_rules! text_enum {
    ($ty:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        impl $ty {
            pub fn as_str(&self) -> &'static str {
                match self { $(Self::$variant => $s),+ }
            }
        }
        impl FromStr for $ty {
            type Err = AppError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($s => Ok(Self::$variant),)+
                    other => Err(AppError::invalid(format!(
                        concat!("unknown ", stringify!($ty), ": {}"), other
                    ))),
                }
            }
        }
    };
}

// ---------------------------------------------------------------- conversations

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub agent_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}
text_enum!(MessageRole { System => "system", User => "user", Assistant => "assistant", Tool => "tool" });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageStatus {
    Pending,
    Streaming,
    Done,
    Error,
    Cancelled,
}
text_enum!(MessageStatus {
    Pending => "pending",
    Streaming => "streaming",
    Done => "done",
    Error => "error",
    Cancelled => "cancelled",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// `usage` and `error` are stored as JSON in the `messages.usage` / `messages.error` columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: MessageRole,
    pub content: String,
    pub status: MessageStatus,
    /// Local `models.id` that produced an assistant message.
    pub model_id: Option<String>,
    pub usage: Option<Usage>,
    pub error: Option<AppError>,
    pub created_at: i64,
}

// ---------------------------------------------------------------- providers & models

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    #[serde(rename = "openai-chat")]
    OpenAiChat,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "gemini")]
    Gemini,
}
text_enum!(Protocol {
    OpenAiChat => "openai-chat",
    OpenAiResponses => "openai-responses",
    Anthropic => "anthropic",
    Gemini => "gemini",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AuthMode {
    #[default]
    #[serde(rename = "api-key")]
    ApiKey,
    #[serde(rename = "codex-oauth")]
    CodexOAuth,
}
text_enum!(AuthMode {
    ApiKey => "api-key",
    CodexOAuth => "codex-oauth",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeta {
    pub email: Option<String>,
    pub plan_type: Option<String>,
    pub account_id: Option<String>,
    pub expires_at: Option<i64>,
}

/// Provider as sent to the frontend. The API key itself never leaves Rust.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub preset_id: Option<String>,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub auth_mode: AuthMode,
    pub account_meta: Option<AccountMeta>,
    pub enabled: bool,
    pub has_key: bool,
    pub created_at: i64,
}

/// Provider row as stored in SQLite (repo layer). Commands combine it with the
/// credential store to build a [`Provider`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRecord {
    pub id: String,
    pub preset_id: Option<String>,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub auth_mode: AuthMode,
    pub account_meta: Option<AccountMeta>,
    pub enabled: bool,
    pub created_at: i64,
}

impl ProviderRecord {
    pub fn into_provider(self, has_key: bool) -> Provider {
        Provider {
            id: self.id,
            preset_id: self.preset_id,
            name: self.name,
            protocol: self.protocol,
            base_url: self.base_url,
            auth_mode: self.auth_mode,
            account_meta: self.account_meta,
            enabled: self.enabled,
            has_key,
            created_at: self.created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProvider {
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    /// Optional key stored in the credential store on creation (never in SQLite).
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub auth_mode: Option<AuthMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexAuthStart {
    pub login_id: String,
    pub auth_url: String,
    pub redirect_uri: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexAuthState {
    Pending,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexAuthStatus {
    pub state: CodexAuthState,
    pub provider: Option<Provider>,
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingEntry {
    pub key: String,
    pub value: String,
}

/// Partial update; `None` fields are left unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub protocol: Option<Protocol>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub provider_id: String,
    /// Model id as the provider API knows it, e.g. `gpt-4o`.
    pub remote_id: String,
    pub name: String,
}

/// A model reported by a provider's list-models endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModel {
    pub remote_id: String,
    /// Display name; equals `remote_id` when the provider gives none.
    pub name: String,
}

// ---------------------------------------------------------------- chat

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendResult {
    pub request_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
}

/// Events streamed over the per-request `Channel<ChatEvent>`.
/// JSON: `{"type":"delta","text":".."}`, `{"type":"usage","inputTokens":1,"outputTokens":2}`,
/// `{"type":"done"}`, `{"type":"error","error":{"kind":"auth","message":".."}}`.
/// `Done` is also sent after cancellation (message status becomes `cancelled`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ChatEvent {
    Delta { text: String },
    Usage(Usage),
    Done,
    Error { error: AppError },
}

// ---------------------------------------------------------------- credentials

/// Secret storage keyed by provider id. Implementations: `credential::KeyringCredentialStore`
/// (Windows Credential Manager) and [`InMemoryCredentialStore`] (tests).
pub trait CredentialStore: Send + Sync {
    fn set(&self, provider_id: &str, secret: &str) -> AppResult<()>;
    fn get(&self, provider_id: &str) -> AppResult<Option<String>>;
    /// Deleting a missing entry is not an error.
    fn delete(&self, provider_id: &str) -> AppResult<()>;
}

#[derive(Debug, Default)]
pub struct InMemoryCredentialStore {
    map: Mutex<HashMap<String, String>>,
}

impl InMemoryCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialStore for InMemoryCredentialStore {
    fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
        let mut map = self.map.lock().map_err(|e| AppError::internal(e.to_string()))?;
        map.insert(provider_id.to_owned(), secret.to_owned());
        Ok(())
    }
    fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
        let map = self.map.lock().map_err(|e| AppError::internal(e.to_string()))?;
        Ok(map.get(provider_id).cloned())
    }
    fn delete(&self, provider_id: &str) -> AppResult<()> {
        let mut map = self.map.lock().map_err(|e| AppError::internal(e.to_string()))?;
        map.remove(provider_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_event_wire_format() {
        let e = ChatEvent::Usage(Usage { input_tokens: 1, output_tokens: 2 });
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({"type": "usage", "inputTokens": 1, "outputTokens": 2})
        );
        let e = ChatEvent::Error { error: AppError::new(ErrorKind::RateLimit, "slow down") };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({"type": "error", "error": {"kind": "rateLimit", "message": "slow down"}})
        );
        assert_eq!(serde_json::to_value(ChatEvent::Done).unwrap(), json!({"type": "done"}));
    }

    #[test]
    fn text_enums_match_serde() {
        for p in [Protocol::OpenAiChat, Protocol::OpenAiResponses, Protocol::Anthropic, Protocol::Gemini] {
            assert_eq!(serde_json::to_value(p).unwrap(), json!(p.as_str()));
            assert_eq!(p.as_str().parse::<Protocol>().unwrap(), p);
        }
        for s in [
            MessageStatus::Pending,
            MessageStatus::Streaming,
            MessageStatus::Done,
            MessageStatus::Error,
            MessageStatus::Cancelled,
        ] {
            assert_eq!(serde_json::to_value(s).unwrap(), json!(s.as_str()));
        }
        assert_eq!(serde_json::to_value(MessageRole::Assistant).unwrap(), json!("assistant"));
        for a in [AuthMode::ApiKey, AuthMode::CodexOAuth] {
            assert_eq!(serde_json::to_value(a).unwrap(), json!(a.as_str()));
            assert_eq!(a.as_str().parse::<AuthMode>().unwrap(), a);
        }
        assert!("bogus".parse::<Protocol>().is_err());
        assert!("bogus".parse::<AuthMode>().is_err());
    }

    #[test]
    fn sqlite_no_rows_maps_to_not_found() {
        let e: AppError = rusqlite::Error::QueryReturnedNoRows.into();
        assert_eq!(e.kind, ErrorKind::NotFound);
    }

    #[test]
    fn in_memory_credentials() {
        let store = InMemoryCredentialStore::new();
        assert_eq!(store.get("p").unwrap(), None);
        store.set("p", "sk").unwrap();
        assert_eq!(store.get("p").unwrap().as_deref(), Some("sk"));
        store.delete("p").unwrap();
        store.delete("p").unwrap();
        assert_eq!(store.get("p").unwrap(), None);
    }
}
