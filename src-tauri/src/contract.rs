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
    #[serde(serialize_with = "crate::privacy::serialize_diagnostic")]
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: crate::privacy::redact_diagnostic(&message.into()),
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemPromptMode {
    #[default]
    Inherit,
    Append,
    Replace,
    Empty,
}
text_enum!(SystemPromptMode {
    Inherit => "inherit",
    Append => "append",
    Replace => "replace",
    Empty => "empty",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebSearchMode {
    Off,
    Manual,
    #[default]
    Model,
}
text_enum!(WebSearchMode {
    Off => "off",
    Manual => "manual",
    Model => "model",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolApprovalPolicy {
    #[default]
    Ask,
    Allow,
    Deny,
}
text_enum!(ToolApprovalPolicy {
    Ask => "ask",
    Allow => "allow",
    Deny => "deny",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReasoningSummaryMode {
    Off,
    #[default]
    Concise,
    Detailed,
}
text_enum!(ReasoningSummaryMode {
    Off => "off",
    Concise => "concise",
    Detailed => "detailed",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LanguageStyle {
    #[default]
    Default,
    Direct,
    Warm,
    Professional,
    Candid,
    Expressive,
}
text_enum!(LanguageStyle {
    Default => "default",
    Direct => "direct",
    Warm => "warm",
    Professional => "professional",
    Candid => "candid",
    Expressive => "expressive",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkStyle {
    #[default]
    Default,
    ActionFirst,
    ClarifyFirst,
    Structured,
    Exploratory,
}
text_enum!(WorkStyle {
    Default => "default",
    ActionFirst => "actionFirst",
    ClarifyFirst => "clarifyFirst",
    Structured => "structured",
    Exploratory => "exploratory",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResponseLength {
    #[default]
    Default,
    Concise,
    Detailed,
}
text_enum!(ResponseLength {
    Default => "default",
    Concise => "concise",
    Detailed => "detailed",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplyLanguage {
    #[default]
    Auto,
    ZhCn,
    En,
}
text_enum!(ReplyLanguage {
    Auto => "auto",
    ZhCn => "zhCn",
    En => "en",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EmojiPolicy {
    #[default]
    Default,
    Minimal,
    Moderate,
}
text_enum!(EmojiPolicy {
    Default => "default",
    Minimal => "minimal",
    Moderate => "moderate",
});

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleConfig {
    pub language_style: LanguageStyle,
    pub work_style: WorkStyle,
    pub response_length: ResponseLength,
    pub reply_language: ReplyLanguage,
    pub direct_conclusion: bool,
    pub proactive_critique: bool,
    pub emoji_policy: EmojiPolicy,
    pub extra_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleProfile {
    pub active_pack_id: Option<String>,
    pub config: StyleConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomStylePack {
    pub id: String,
    pub name: String,
    pub description: String,
    pub config: StyleConfig,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomStylePackInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub config: StyleConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StylePackDeleteImpact {
    pub pack_id: String,
    pub name: String,
    pub used_by_global: bool,
    pub project_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StylePackDeleteResult {
    pub deleted_pack_id: String,
    pub detached_global: bool,
    pub detached_project_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum ProjectStyleOverride {
    Pack {
        #[serde(rename = "packId")]
        pack_id: String,
        #[serde(default)]
        snapshot: StyleConfig,
    },
    Custom {
        #[serde(default)]
        config: StyleConfig,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchProviderKind {
    Tavily,
    Exa,
    Brave,
}
text_enum!(SearchProviderKind {
    Tavily => "tavily",
    Exa => "exa",
    Brave => "brave",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchTestStatus {
    Ok,
    AuthFailed,
    RateLimited,
    Error,
}
text_enum!(SearchTestStatus {
    Ok => "ok",
    AuthFailed => "authFailed",
    RateLimited => "rateLimited",
    Error => "error",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchProviderInfo {
    pub id: String,
    pub kind: SearchProviderKind,
    pub name: String,
    pub revision: u32,
    pub has_key: bool,
    pub is_default: bool,
    pub last_test_at: Option<i64>,
    pub last_test_status: Option<SearchTestStatus>,
    pub last_test_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchProviderCreateInput {
    pub kind: SearchProviderKind,
    pub name: String,
    pub api_key: String,
    #[serde(default)]
    pub set_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchProviderUpdateInput {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub set_default: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchProviderTestResult {
    pub provider: SearchProviderInfo,
    pub status: SearchTestStatus,
    pub duration_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchProviderKind {
    Firecrawl,
    Jina,
    Tavily,
    Exa,
    Zhipu,
    Unifuncs,
    Spider,
    Olostep,
    Parallel,
    Cloudflare,
    Crawl4ai,
}
text_enum!(FetchProviderKind {
    Firecrawl => "firecrawl",
    Jina => "jina",
    Tavily => "tavily",
    Exa => "exa",
    Zhipu => "zhipu",
    Unifuncs => "unifuncs",
    Spider => "spider",
    Olostep => "olostep",
    Parallel => "parallel",
    Cloudflare => "cloudflare",
    Crawl4ai => "crawl4ai",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchCostTier {
    FreeLocal,
    FreeRemote,
    ReusedQuota,
    PaidApi,
}
text_enum!(FetchCostTier {
    FreeLocal => "freeLocal",
    FreeRemote => "freeRemote",
    ReusedQuota => "reusedQuota",
    PaidApi => "paidApi",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchPaidFallbackPolicy {
    #[default]
    AskBeforePaid,
    AutoFallback,
    LocalOnly,
}
text_enum!(FetchPaidFallbackPolicy {
    AskBeforePaid => "askBeforePaid",
    AutoFallback => "autoFallback",
    LocalOnly => "localOnly",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchTestStatus {
    Ok,
    AuthFailed,
    RateLimited,
    Error,
}
text_enum!(FetchTestStatus {
    Ok => "ok",
    AuthFailed => "authFailed",
    RateLimited => "rateLimited",
    Error => "error",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FetchReuseSourceCategory {
    ModelProvider,
    SearchProvider,
}
text_enum!(FetchReuseSourceCategory {
    ModelProvider => "modelProvider",
    SearchProvider => "searchProvider",
});

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FetchStepTarget {
    LocalHttp,
    LocalBrowser,
    #[serde(rename_all = "camelCase")]
    ReusedModelProvider {
        provider_id: String,
        adapter_kind: FetchProviderKind,
    },
    #[serde(rename_all = "camelCase")]
    ReusedSearchProvider {
        search_provider_id: String,
        adapter_kind: FetchProviderKind,
    },
    #[serde(rename_all = "camelCase")]
    FetchProvider {
        fetch_provider_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchPipelineStep {
    pub id: String,
    pub target: FetchStepTarget,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchPipelineConfig {
    #[serde(default)]
    pub paid_fallback_policy: FetchPaidFallbackPolicy,
    pub steps: Vec<FetchPipelineStep>,
}

impl Default for FetchPipelineConfig {
    fn default() -> Self {
        Self {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                FetchPipelineStep {
                    id: "local-http".to_owned(),
                    target: FetchStepTarget::LocalHttp,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "local-browser".to_owned(),
                    target: FetchStepTarget::LocalBrowser,
                    enabled: true,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchProviderInfo {
    pub id: String,
    pub kind: FetchProviderKind,
    pub name: String,
    pub base_url: Option<String>,
    pub account_id: Option<String>,
    pub auth_optional: bool,
    pub revision: u32,
    pub has_key: bool,
    pub cost_tier: FetchCostTier,
    pub last_test_at: Option<i64>,
    pub last_test_status: Option<FetchTestStatus>,
    pub last_test_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchReusableCandidate {
    pub source_category: FetchReuseSourceCategory,
    pub source_id: String,
    pub source_name: String,
    pub adapter_kind: FetchProviderKind,
    pub has_key: bool,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub cost_tier: FetchCostTier,
    pub step_id: Option<String>,
    pub enabled_in_pipeline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchOverview {
    pub config: FetchPipelineConfig,
    pub model_candidates: Vec<FetchReusableCandidate>,
    pub search_candidates: Vec<FetchReusableCandidate>,
    pub fetch_providers: Vec<FetchProviderInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchProviderCreateInput {
    pub kind: FetchProviderKind,
    pub name: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub auth_optional: bool,
    #[serde(default = "default_true")]
    pub add_to_pipeline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchProviderUpdateInput {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub clear_base_url: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub clear_account_id: bool,
    #[serde(default)]
    pub auth_optional: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchProviderTestPreview {
    pub provider_name: String,
    pub kind: FetchProviderKind,
    pub cost_tier: FetchCostTier,
    pub endpoint: String,
    pub test_url: String,
    pub potential_cost_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchProviderTestResult {
    pub provider: Option<FetchProviderInfo>,
    pub status: FetchTestStatus,
    pub duration_ms: u64,
    pub message: String,
    pub title: Option<String>,
    pub excerpt_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuntimePreferences {
    pub global_instructions: String,
    pub context_budget_tokens: Option<u32>,
    pub default_model_id: Option<String>,
    pub manual_model_id: Option<String>,
    pub strict_offline: bool,
    pub tools_enabled: bool,
    pub allowed_tools: Vec<String>,
    pub artifact_enabled: bool,
    pub artifact_partial_migration_notice: bool,
    pub web_search_enabled: bool,
    pub web_search_mode: WebSearchMode,
    pub default_search_provider_id: Option<String>,
    pub reasoning_summary_mode: ReasoningSummaryMode,
    pub style_profile: StyleProfile,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePreferencesPatch {
    pub global_instructions: Option<String>,
    pub context_budget_tokens: Option<u32>,
    #[serde(default)]
    pub clear_context_budget: bool,
    pub default_model_id: Option<String>,
    #[serde(default)]
    pub clear_default_model: bool,
    pub manual_model_id: Option<String>,
    #[serde(default)]
    pub clear_manual_model: bool,
    pub strict_offline: Option<bool>,
    pub tools_enabled: Option<bool>,
    pub allowed_tools: Option<Vec<String>>,
    pub artifact_enabled: Option<bool>,
    #[serde(default)]
    pub dismiss_artifact_partial_notice: Option<bool>,
    pub web_search_enabled: Option<bool>,
    pub web_search_mode: Option<WebSearchMode>,
    pub default_search_provider_id: Option<String>,
    #[serde(default)]
    pub clear_default_search_provider: bool,
    pub reasoning_summary_mode: Option<ReasoningSummaryMode>,
    pub style_profile: Option<StyleProfile>,
}

/// Sanitized local-only outbound network audit entry (never stores request body, headers, paths, or credentials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundAuditEntry {
    pub id: String,
    pub timestamp: i64,
    pub destination: String,
    pub category: String,
    pub bytes: u64,
    pub outcome: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub system_prompt_mode: SystemPromptMode,
    pub system_prompt_override: Option<String>,
    pub context_budget_tokens: Option<u32>,
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub tool_approval_policy: ToolApprovalPolicy,
    #[serde(default = "default_true")]
    pub web_search_enabled: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub archived_at: Option<i64>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default)]
    pub original_project_id: Option<String>,
    #[serde(default)]
    pub ephemeral: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutBinding {
    pub command_id: String,
    pub scope: String,
    pub chord: String,
    #[serde(default)]
    pub conflict_with: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartFilter {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub filter_ast: serde_json::Value,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationBatchInput {
    pub ids: Vec<String>,
    pub action: String,
    #[serde(default)]
    pub target: Option<String>,
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationBatchItemResult {
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationBatchResult {
    pub request_id: String,
    pub idempotent_replay: bool,
    pub item_results: Vec<ConversationBatchItemResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationPurgeInput {
    pub conversation_id: String,
    pub purge_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowWorkspaceState {
    pub window_id: String,
    pub view_mode: String,
    pub bounds: WindowBounds,
    #[serde(default)]
    pub conversation_id: Option<String>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalShortcutConfig {
    pub enabled: bool,
    pub chord: String,
    pub registered: bool,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub display_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureRequest {
    pub region: CaptureRegion,
    #[serde(default)]
    pub include_cursor: bool,
    #[serde(default)]
    pub png_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureStageResult {
    pub temp_id: String,
    pub preview_base64: String,
    pub width: u32,
    pub height: u32,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureStroke {
    pub points: Vec<(f64, f64)>,
    pub color: String,
    pub width: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRedaction {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureAnnotation {
    pub temp_id: String,
    #[serde(default)]
    pub strokes: Vec<CaptureStroke>,
    #[serde(default)]
    pub redactions: Vec<CaptureRedaction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureCommitResult {
    pub attachment_id: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentConfig {
    pub enabled_tools: Vec<String>,
    pub context_budget_tokens: Option<u32>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled_tools: Vec::new(),
            context_budget_tokens: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpTransport {
    Stdio,
    StreamableHttp,
}
text_enum!(McpTransport {
    Stdio => "stdio",
    StreamableHttp => "streamableHttp",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub working_directory: Option<String>,
    pub environment_variables: Vec<String>,
    pub url: Option<String>,
    pub allow_private_network: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerInput {
    pub id: Option<String>,
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub working_directory: Option<String>,
    #[serde(default)]
    pub environment_variables: Vec<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub allow_private_network: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    pub name: String,
    pub registry_name: Option<String>,
    pub title: Option<String>,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerInfo {
    pub config: McpServerConfig,
    pub connected: bool,
    pub protocol_version: Option<String>,
    pub configured_credentials: Vec<String>,
    pub tools: Vec<McpToolInfo>,
    pub status_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub system_prompt: String,
    pub model_id: Option<String>,
    pub config: AgentConfig,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInput {
    pub name: String,
    pub system_prompt: String,
    pub model_id: Option<String>,
    #[serde(default)]
    pub config: AgentConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolInfo {
    pub name: String,
    pub description: String,
    pub permission: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchSource {
    pub id: String,
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub published_at: Option<String>,
    pub retrieved_at: i64,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub snippet_basis: Option<String>,
    #[serde(default)]
    pub supports_facts: Option<bool>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub canonical_url: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub local_label: Option<String>,
    #[serde(default)]
    pub duplicate_of: Option<String>,
    #[serde(default)]
    pub republication_of: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedSearchSource {
    pub id: String,
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub published_at: Option<String>,
    pub retrieved_at: i64,
    pub provider_id: String,
    pub provider_name: String,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchResult {
    pub provider: String,
    pub search_depth: String,
    pub retrieved_at: i64,
    pub sources: Vec<WebSearchSource>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub provider_revision: Option<u32>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub unsupported_filters: Vec<String>,
}

// ---------------------------------------------------------------- artifacts

/// Fixed-capacity custom artifact type key (`custom:<typeKey>`) — keeps `ArtifactType: Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CustomTypeKey {
    len: u8,
    buf: [u8; 63],
}

impl CustomTypeKey {
    fn new(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return None;
        }
        let mut buf = [0u8; 63];
        buf[..bytes.len()].copy_from_slice(bytes);
        Some(Self {
            len: bytes.len() as u8,
            buf,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

impl std::fmt::Display for CustomTypeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ArtifactType {
    Markdown,
    Code,
    Html,
    Svg,
    Chart,
    Composition,
    Image,
    Sheet,
    Slides,
    /// Imported immutable static website; file access uses the scoped webapp commands.
    WebApp,
    /// Declarative custom artifact type rendered from `custom_artifact_types` (`custom:<typeKey>`).
    Custom(CustomTypeKey),
}

impl ArtifactType {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Markdown => "markdown",
            Self::Code => "code",
            Self::Html => "html",
            Self::Svg => "svg",
            Self::Chart => "chart",
            Self::Composition => "composition",
            Self::Image => "image",
            Self::Sheet => "sheet",
            Self::Slides => "slides",
            Self::WebApp => "webapp",
            Self::Custom(key) => key.as_str(),
        }
    }

    pub fn custom_type_key(&self) -> Option<&str> {
        match self {
            Self::Custom(key) => key.as_str().strip_prefix("custom:"),
            _ => None,
        }
    }
}

impl std::fmt::Display for ArtifactType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<ArtifactType> for String {
    fn from(value: ArtifactType) -> Self {
        value.as_str().to_owned()
    }
}

impl TryFrom<String> for ArtifactType {
    type Error = AppError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for ArtifactType {
    type Err = AppError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "markdown" => Ok(Self::Markdown),
            "code" => Ok(Self::Code),
            "html" => Ok(Self::Html),
            "svg" => Ok(Self::Svg),
            "chart" => Ok(Self::Chart),
            "composition" => Ok(Self::Composition),
            "image" => Ok(Self::Image),
            "sheet" => Ok(Self::Sheet),
            "slides" => Ok(Self::Slides),
            "webapp" => Ok(Self::WebApp),
            other => {
                if let Some(key) = other.strip_prefix("custom:") {
                    let valid_key = !key.is_empty()
                        && key.len() <= 48
                        && key.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                        });
                    if valid_key {
                        if let Some(fixed) = CustomTypeKey::new(other) {
                            return Ok(Self::Custom(fixed));
                        }
                    }
                }
                Err(AppError::invalid(format!("unknown ArtifactType: {other}")))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    pub id: String,
    pub conversation_id: String,
    pub r#type: ArtifactType,
    pub title: String,
    pub current_version_id: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDocument {
    pub id: String,
    pub conversation_id: String,
    pub r#type: ArtifactType,
    pub title: String,
    pub version_id: String,
    pub version_number: u32,
    pub parent_version_id: Option<String>,
    pub source: String,
    pub message_id: Option<String>,
    pub language: Option<String>,
    pub content: String,
    pub sha256: String,
    pub change_summary: Option<String>,
    pub reverted_from_version_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersion {
    pub id: String,
    pub version_number: u32,
    pub parent_id: Option<String>,
    pub source: String,
    pub message_id: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub change_summary: Option<String>,
    pub reverted_from_version_id: Option<String>,
    pub sha256: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub milestone: bool,
    #[serde(default)]
    pub branch_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPreviewViewport {
    pub pane_id: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub rotated: bool,
    pub theme: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverflowRect {
    pub selector: String,
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub height: f64,
    pub overflow_px: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlCaptureMetrics {
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub full_height: u32,
    pub requires_tiling: bool,
    pub tile_count: u32,
    pub overflow_rects: Vec<OverflowRect>,
}

/// Result of registering an HTML Artifact preview document.
///
/// `url` is the address the preview iframe must load. It is produced by the backend
/// because the origin of a custom protocol differs per platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPreviewRegistration {
    pub id: String,
    pub url: String,
}

/// Imported frames must unload at this native registration's deadline. This is
/// deliberately separate from the legacy HTML preview contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAppPreviewRegistration {
    pub id: String,
    pub url: String,
    /// Unix milliseconds; clients must never extend the lifetime themselves.
    pub expires_at: i64,
}

/// A native-picked, frozen directory awaiting explicit user confirmation.
/// No absolute host paths or reusable filesystem grants cross IPC.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAppImportPreview {
    pub import_id: String,
    pub entry_point: String,
    pub files: Vec<crate::webapp::WebAppFile>,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAppFileContent {
    pub path: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub text: Option<String>,
    pub truncated: bool,
}

/// Optional reference to the artifact currently shown in the workspace so follow-up
/// edits can target it without dumping large artifact bodies into every chat turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveArtifactContext {
    pub artifact_id: String,
    pub displayed_version_id: Option<String>,
}

// ---------------------------------------------------------------- messages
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

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tps: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallStatus {
    Preparing,
    AwaitingApproval,
    Running,
    Completed,
    Rejected,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallSummary {
    pub call_id: String,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_display_name: Option<String>,
    pub status: ToolCallStatus,
    pub summary: String,
    #[serde(default)]
    pub side_effect_committed: bool,
    #[serde(default)]
    pub outcome_uncertain: bool,
    pub artifact_id: Option<String>,
    pub artifact_version_id: Option<String>,
    #[serde(default)]
    pub artifact_title: Option<String>,
    #[serde(default)]
    pub artifact_type: Option<ArtifactType>,
    #[serde(default)]
    pub artifact_operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_result: Option<ComputeResultDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolApprovalDecision {
    AllowOnce,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MessageBlock {
    Thinking { text: String },
    Text { text: String },
    ToolCall { call_id: String },
}

/// `usage` and `error` are stored as JSON in the `messages.usage` / `messages.error` columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: MessageRole,
    pub content: String,
    #[serde(default)]
    pub reasoning_content: Option<String>,
    pub status: MessageStatus,
    /// Local `models.id` that produced an assistant message.
    pub model_id: Option<String>,
    pub usage: Option<Usage>,
    pub error: Option<AppError>,
    pub tool_calls: Vec<ToolCallSummary>,
    #[serde(default)]
    pub blocks: Vec<MessageBlock>,
    #[serde(default)]
    pub sources: Vec<AttachedSearchSource>,
    #[serde(default)]
    pub attachments: Vec<MessageAssetSummary>,
    #[serde(default)]
    pub project_instruction_revision_id: Option<String>,
    #[serde(default)]
    pub project_instruction_revision: Option<u32>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub parent_message_id: Option<String>,
    #[serde(default)]
    pub variant_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTabLayout {
    pub conversation_id: String,
    pub tab_ids: Vec<String>,
    pub pinned: Vec<String>,
    pub split: bool,
    #[serde(default)]
    pub active_id: Option<String>,
    #[serde(default)]
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MentionKind {
    ArtifactVersion,
    File,
    Conversation,
    Project,
    Message,
    Source,
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionReference {
    pub kind: MentionKind,
    pub id: String,
    #[serde(default)]
    pub version_id: Option<String>,
    pub scope: String,
    pub excerpt_hash: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub valid: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBrandProfile {
    pub project_id: String,
    pub palette: serde_json::Value,
    pub font_refs: Vec<String>,
    pub asset_ids: Vec<String>,
    #[serde(default)]
    pub missing_fonts: Vec<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBrandDiffPreview {
    pub project_id: String,
    pub changes: Vec<String>,
    pub font_fallbacks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateParamDef {
    pub key: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTemplate {
    pub id: String,
    pub name: String,
    pub schema_version: u32,
    pub artifact_type: String,
    pub content: String,
    pub params: Vec<TemplateParamDef>,
    pub defaults: std::collections::BTreeMap<String, String>,
    pub asset_hashes: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateRenderResult {
    pub content: String,
    pub artifact_type: String,
    pub escaped_params: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextItemPolicy {
    pub item_id: String,
    pub item_kind: String,
    pub pinned: bool,
    pub excluded: bool,
    pub token_estimate: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPlan {
    pub conversation_id: String,
    pub budget_tokens: u32,
    pub token_estimate: u32,
    pub pinned: Vec<String>,
    pub excluded: Vec<String>,
    pub summary_revision: u32,
    pub summary_text: String,
    #[serde(default)]
    pub blocked_reason: Option<String>,
    #[serde(default)]
    pub items: Vec<ContextItemPolicy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedRequestPreview {
    pub request_id: String,
    pub conversation_id: String,
    pub ephemeral: bool,
    pub model_id: String,
    pub redacted_preview: serde_json::Value,
    pub redacted_segments: u32,
    pub estimated_bytes: u64,
    #[serde(default)]
    pub blocked_reason: Option<String>,
    #[serde(default)]
    pub budget_tokens: Option<u32>,
    #[serde(default)]
    pub trimmed: bool,
}

// ---------------------------------------------------------------- C01-C04: Visual editing

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositionVisualPatch {
    pub node_ids: Vec<String>,
    #[serde(default)]
    pub style_patch: Option<serde_json::Value>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub asset_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualNodeRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualNodeOperation {
    pub op: String,
    pub node_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub rect: Option<VisualNodeRect>,
    #[serde(default)]
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRegionAnnotation {
    pub id: String,
    pub artifact_id: String,
    pub base_version_id: String,
    pub region: AnnotationRegion,
    pub note: String,
    #[serde(default)]
    pub proposal_id: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalDecisionEntry {
    pub proposal_id: String,
    pub decision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactProposalBatchDecisionInput {
    pub conversation_id: String,
    pub artifact_id: String,
    pub base_version_id: String,
    pub proposal_ids: Vec<String>,
    pub decisions: Vec<ProposalDecisionEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactProposalBatchDecisionResult {
    #[serde(default)]
    pub applied_version_id: Option<String>,
    pub accepted_ids: Vec<String>,
    pub rejected_ids: Vec<String>,
    pub kept_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceByteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolatedNodeSelection {
    pub tag: String,
    #[serde(default)]
    pub id_attr: Option<String>,
    pub source_range: SourceByteRange,
    pub node_fingerprint: String,
    pub dynamic_readonly: bool,
    pub text_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolatedEditOp {
    pub op: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub attr_name: Option<String>,
    #[serde(default)]
    pub attr_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolatedVisualEditInput {
    pub conversation_id: String,
    pub artifact_id: String,
    pub base_version_id: String,
    pub source_range: SourceByteRange,
    pub node_fingerprint: String,
    pub nonce: String,
    pub operations: Vec<IsolatedEditOp>,
}

/// Stable composite cursor for keyset message pagination (`created_at`, `id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageCursor {
    pub created_at: i64,
    pub id: String,
}

/// Paginated slice of messages returned in chronological ascending order (`created_at ASC, id ASC`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub has_older: bool,
    pub has_newer: bool,
    pub oldest_cursor: Option<MessageCursor>,
    pub newest_cursor: Option<MessageCursor>,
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
    #[serde(default)]
    pub context_tokens: Option<u32>,
    #[serde(default)]
    pub max_input_tokens: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub reasoning_levels: Vec<String>,
    #[serde(default)]
    pub is_chat_model: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelSyncSource {
    Preset,
    Remote,
    Unknown,
}
text_enum!(ModelSyncSource {
    Preset => "preset",
    Remote => "remote",
    Unknown => "unknown",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSyncStatus {
    pub last_synced_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub source: ModelSyncSource,
    pub stale: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelsRefreshResult {
    pub remote_models: Vec<RemoteModel>,
    pub updated_existing_count: usize,
    pub sync_status: ModelSyncStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilityState {
    Supported,
    #[default]
    Unknown,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilitySource {
    OfficialRule,
    ProviderMetadata,
    ThirdPartyCatalog,
    ProtocolDefault,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityCatalogStatus {
    pub source: String,
    pub entry_count: u32,
    pub last_synced_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityDetail {
    pub state: CapabilityState,
    pub source: CapabilitySource,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilityDetails {
    pub streaming: CapabilityDetail,
    pub system_instruction: CapabilityDetail,
    pub tool_calling: CapabilityDetail,
    pub temperature: CapabilityDetail,
    pub thinking: CapabilityDetail,
    #[serde(default = "default_unknown_capability_detail")]
    pub vision: CapabilityDetail,
}

fn default_unknown_capability_detail() -> CapabilityDetail {
    CapabilityDetail {
        state: CapabilityState::Unknown,
        source: CapabilitySource::Unknown,
        reason: "尚未验证视觉输入能力".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeatureState {
    Available,
    Disabled,
    NeedsSetup,
    ManualOnly,
    Disconnected,
    NoEnabledTools,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureStatus {
    pub state: FeatureState,
    pub label: String,
    pub detail: String,
    pub settings_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolBlocker {
    pub code: String,
    pub message: String,
    pub settings_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolAvailability {
    pub available: bool,
    pub effective_tools: Vec<String>,
    pub blockers: Vec<ToolBlocker>,
    #[serde(default)]
    pub artifact_available: bool,
    #[serde(default)]
    pub web_search_available: bool,
    #[serde(default)]
    pub web_search_provider_name: Option<String>,
    #[serde(default)]
    pub artifact_status: Option<FeatureStatus>,
    #[serde(default)]
    pub web_search_status: Option<FeatureStatus>,
    #[serde(default)]
    pub mcp_status: Option<FeatureStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ThinkingSetting {
    Effort { value: String },
    Budget { tokens: u32 },
    Level { value: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingOption {
    pub id: String,
    pub label: String,
    pub setting: ThinkingSetting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    pub streaming: CapabilityState,
    pub system_instruction: CapabilityState,
    pub tool_calling: CapabilityState,
    pub temperature: CapabilityState,
    #[serde(default)]
    pub vision: CapabilityState,
    pub thinking_options: Vec<ThinkingOption>,
    pub context_tokens: Option<u32>,
    #[serde(default)]
    pub max_input_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub evidence: String,
    pub checked_at: String,
    pub rule_version: String,
    pub normalized_model_id: String,
    pub is_chat_model: CapabilityState,
    pub details: ModelCapabilityDetails,
    #[serde(default)]
    pub metadata_fetched_at: Option<i64>,
    #[serde(default)]
    pub metadata_source: Option<String>,
    #[serde(default)]
    pub metadata_stale: bool,
    #[serde(default)]
    pub refresh_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProbeResult {
    pub request_accepted: bool,
    pub response_text_observed: bool,
    pub duration_ms: u64,
    pub note: String,
}

// ---------------------------------------------------------------- chat

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendResult {
    pub request_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredMessageAttachment {
    pub asset: AssetRecord,
    pub slice: Option<AssetSliceSelector>,
    pub selected_for_send: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRollbackResult {
    pub conversation_id: String,
    pub removed_message_ids: Vec<String>,
    pub restored_content: String,
    pub restored_sources: Vec<AttachedSearchSource>,
    pub restored_attachments: Vec<RestoredMessageAttachment>,
    pub restored_edit_target: Option<ArtifactEditTargetRef>,
    pub cancelled_proposal_count: u32,
}

/// Events streamed over the per-request `Channel<ChatEvent>`.
/// JSON: `{"type":"delta","text":".."}`, `{"type":"usage","inputTokens":1,"outputTokens":2}`,
/// `{"type":"done"}`, `{"type":"error","error":{"kind":"auth","message":".."}}`.
/// `Done` is also sent after cancellation (message status becomes `cancelled`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatEvent {
    ArtifactDraft { request_id: String, artifact_id: String, seq:u32, title:String, content:String },
    Delta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    Usage(Usage),
    ToolApprovalRequired {
        request_id: String,
        call_id: String,
        approval_id: String,
        tool_name: String,
        permission: String,
        summary: String,
        target: String,
        outbound_fields: Vec<String>,
        parameter_names: Vec<String>,
        result_destination: String,
        #[serde(default)]
        headline: Option<String>,
        #[serde(default)]
        recipient: Option<String>,
        #[serde(default)]
        outbound_preview: Option<String>,
        #[serde(default)]
        cost_hint: Option<String>,
        #[serde(default)]
        risk_note: Option<String>,
    },
    ToolStatus {
        call_id: String,
        tool_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_display_name: Option<String>,
        status: ToolCallStatus,
        summary: String,
        side_effect_committed: bool,
        outcome_uncertain: bool,
        artifact_id: Option<String>,
        artifact_version_id: Option<String>,
        artifact_title: Option<String>,
        artifact_type: Option<ArtifactType>,
        artifact_operation: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compute_result: Option<ComputeResultDetail>,
    },
    ResearchProgress {
        run_id: String,
        batch_id: Option<String>,
        stage: ResearchStage,
        budget_used: u32,
        budget_limit: u32,
        reconfirm_required: bool,
        message: String,
    },
    SourcesUpdated {
        message_id: String,
        sources: Vec<SourceBindingView>,
    },
    ArtifactProposalCreated {
        proposal_id: String,
        conversation_id: String,
        artifact_id: String,
        base_version_id: String,
        summary: String,
    },
    MemoryProposalCreated {
        proposal: MemoryProposal,
    },
    TaskProgressUpdated {
        task: ConversationTask,
    },
    Done,
    Error {
        error: AppError,
    },
}

// ---------------------------------------------------------------- S1: artifact targeted edits, diff & export

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactTargetKind {
    MarkdownParagraph,
    CodeLines,
    CompositionNode,
    WholeDocument,
}
text_enum!(ArtifactTargetKind {
    MarkdownParagraph => "markdownParagraph",
    CodeLines => "codeLines",
    CompositionNode => "compositionNode",
    WholeDocument => "wholeDocument",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEditTarget {
    pub kind: ArtifactTargetKind,
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub paragraph_index: Option<u32>,
    #[serde(default)]
    pub occurrence: Option<u32>,
    #[serde(default)]
    pub heading_path: Vec<String>,
    #[serde(default)]
    pub preview_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEditTargetRef {
    pub conversation_id: String,
    pub artifact_id: String,
    pub version_id: String,
    pub artifact_title: String,
    pub artifact_type: ArtifactType,
    pub target: ArtifactEditTarget,
    pub original_hash: String,
    pub original_fragment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTargetResolved {
    pub artifact_id: String,
    pub version_id: String,
    pub target: ArtifactEditTarget,
    pub original_fragment: String,
    pub original_hash: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactProposalStatus {
    Pending,
    Applied,
    Rejected,
    Stale,
    Cancelled,
}
text_enum!(ArtifactProposalStatus {
    Pending => "pending",
    Applied => "applied",
    Rejected => "rejected",
    Stale => "stale",
    Cancelled => "cancelled",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEditProposal {
    pub id: String,
    pub conversation_id: String,
    pub artifact_id: String,
    pub base_version_id: String,
    pub target: ArtifactEditTarget,
    pub original_hash: String,
    pub original_fragment: String,
    pub proposed_fragment: String,
    pub proposed_title: Option<String>,
    pub change_summary: String,
    pub request_id: Option<String>,
    pub call_id: Option<String>,
    pub status: ArtifactProposalStatus,
    pub result_version_id: Option<String>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEditProposalCreateInput {
    pub conversation_id: String,
    pub artifact_id: String,
    pub base_version_id: String,
    pub target: ArtifactEditTarget,
    pub proposed_fragment: String,
    #[serde(default)]
    pub proposed_title: Option<String>,
    #[serde(default)]
    pub change_summary: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub call_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDiffLine {
    pub kind: DiffLineKind,
    pub from_line: Option<u32>,
    pub to_line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactNodeDiffKind {
    Unchanged,
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactNodeDiff {
    pub node_id: String,
    pub node_type: String,
    pub kind: ArtifactNodeDiffKind,
    pub before_json: Option<String>,
    pub after_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDiff {
    pub artifact_id: String,
    pub artifact_type: ArtifactType,
    pub from_version_id: String,
    pub from_version_number: u32,
    pub to_version_id: String,
    pub to_version_number: u32,
    pub from_title: String,
    pub to_title: String,
    pub lines: Vec<ArtifactDiffLine>,
    pub nodes: Vec<ArtifactNodeDiff>,
    #[serde(default)]
    pub summary_items: Vec<String>,
    pub identical: bool,
    pub from_content: String,
    pub to_content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactMultiCompareResult {
    pub artifact_id: String,
    pub base_version_id: String,
    pub compare_ids: Vec<String>,
    pub diffs: Vec<ArtifactDiff>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactExportMode {
    Raw,
    SafeStatic,
    Png,
    Pdf,
    Zip,
    Pptx,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRiskItem {
    pub kind: String,
    pub detail: String,
    pub severity: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactExportPreview {
    pub artifact_id: String,
    pub version_id: String,
    pub mode: ArtifactExportMode,
    pub page_breaks: Vec<u32>,
    pub page_count: u32,
    pub manifest: Vec<ExportRiskItem>,
    pub digest: String,
    pub has_inline_scripts: bool,
    pub missing_images: Vec<String>,
    pub external_links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineZipEntry {
    pub relative_path: String,
    pub sha256: String,
    pub bytes: u64,
    #[serde(default)]
    pub source_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineZipManifest {
    pub written_path: String,
    pub entries: Vec<OfflineZipEntry>,
    pub blocked: Vec<String>,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactExportSourcesFormat {
    #[default]
    None,
    Markdown,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactExportInput {
    pub conversation_id: String,
    pub artifact_id: String,
    #[serde(default)]
    pub version_id: Option<String>,
    pub target_path: String,
    pub mode: ArtifactExportMode,
    #[serde(default)]
    pub allow_overwrite: bool,
    #[serde(default)]
    pub sources_format: ArtifactExportSourcesFormat,
    #[serde(default)]
    pub acknowledge_raw_untrusted: bool,
    #[serde(default)]
    pub png_base64: Option<String>,
    #[serde(default)]
    pub png_tiles_base64: Vec<String>,
    #[serde(default)]
    pub pdf_html: Option<String>,
    #[serde(default)]
    pub preview_digest: Option<String>,
    #[serde(default)]
    pub preview_page_breaks: Vec<u32>,
    #[serde(default)]
    pub known_local_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactExportResult {
    pub path: String,
    pub bytes_written: u64,
    pub sha256: String,
    pub mode: ArtifactExportMode,
    pub sidecar_path: Option<String>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------- S2: attachments & multimodal

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssetKind {
    Image,
    Text,
    Markdown,
    Csv,
    Pdf,
    Xlsx,
    Docx,
    Other,
}
text_enum!(AssetKind {
    Image => "image",
    Text => "text",
    Markdown => "markdown",
    Csv => "csv",
    Pdf => "pdf",
    Xlsx => "xlsx",
    Docx => "docx",
    Other => "other",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssetParseStatus {
    Pending,
    Parsed,
    Partial,
    Unsupported,
    Failed,
    Cancelled,
}
text_enum!(AssetParseStatus {
    Pending => "pending",
    Parsed => "parsed",
    Partial => "partial",
    Unsupported => "unsupported",
    Failed => "failed",
    Cancelled => "cancelled",
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRecord {
    pub id: String,
    pub sha256: String,
    pub original_name: String,
    pub kind: AssetKind,
    pub mime: String,
    pub size_bytes: u64,
    pub parse_status: AssetParseStatus,
    pub parse_error: Option<String>,
    pub meta: Option<serde_json::Value>,
    pub ref_count: u32,
    pub confirmed: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSliceSelector {
    #[serde(default)]
    pub page_start: Option<u32>,
    #[serde(default)]
    pub page_end: Option<u32>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub row_start: Option<u32>,
    #[serde(default)]
    pub row_end: Option<u32>,
    #[serde(default)]
    pub col_start: Option<u32>,
    #[serde(default)]
    pub col_end: Option<u32>,
    #[serde(default)]
    pub line_start: Option<u32>,
    #[serde(default)]
    pub line_end: Option<u32>,
    #[serde(default)]
    pub include_as_image: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPreview {
    pub asset: AssetRecord,
    pub text_preview: Option<String>,
    pub page_count: Option<u32>,
    pub sheet_names: Vec<String>,
    pub row_count: Option<u32>,
    pub col_count: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub image_data_url: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSliceContent {
    pub asset_id: String,
    pub sha256: String,
    pub original_name: String,
    pub kind: AssetKind,
    pub slice: AssetSliceSelector,
    pub text: Option<String>,
    pub estimated_tokens: u32,
    pub byte_size: usize,
    pub locator: serde_json::Value,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetReferenceImpact {
    pub asset_id: String,
    pub message_ref_count: u32,
    pub project_ref_count: u32,
    pub source_snapshot_count: u32,
    pub total_refs: u32,
    pub can_delete_file: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSendPreview {
    pub model_id: String,
    pub model_vision_state: CapabilityState,
    pub slices: Vec<AssetSliceContent>,
    pub total_bytes: usize,
    pub estimated_tokens: u32,
    pub budget_limit_tokens: u32,
    pub over_budget: bool,
    pub warnings: Vec<String>,
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAssetBinding {
    pub project_id: String,
    pub asset: AssetRecord,
    pub display_name: String,
    pub selected_slice: Option<AssetSliceSelector>,
    pub selected_for_context: bool,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedAssetImport {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetImportResult {
    pub assets: Vec<AssetRecord>,
    pub rejected: Vec<RejectedAssetImport>,
}

// ---------------------------------------------------------------- S3: projects, local search & library

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default = "default_project_icon")]
    pub icon: String,
    pub archived: bool,
    pub current_instruction_revision_id: Option<String>,
    pub current_instruction_revision: Option<u32>,
    #[serde(default)]
    pub style_override: Option<ProjectStyleOverride>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_project_icon() -> String {
    "folder".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInstructionRevision {
    pub id: String,
    pub project_id: String,
    pub revision: u32,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub project: Project,
    pub conversation_count: u32,
    pub artifact_count: u32,
    pub asset_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryArtifactItem {
    pub artifact_id: String,
    pub conversation_id: String,
    pub conversation_title: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub r#type: ArtifactType,
    pub title: String,
    pub current_version_id: String,
    pub version_count: u32,
    pub updated_at: i64,
    pub copied_from_artifact_id: Option<String>,
    pub copied_from_version_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDetail {
    pub project: Project,
    pub current_instructions: Option<ProjectInstructionRevision>,
    pub instruction_history: Vec<ProjectInstructionRevision>,
    pub conversations: Vec<Conversation>,
    pub artifacts: Vec<LibraryArtifactItem>,
    pub assets: Vec<ProjectAssetBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleteImpact {
    pub project_id: String,
    pub name: String,
    pub conversation_count: u32,
    pub artifact_count: u32,
    pub asset_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleteResult {
    pub deleted_project_id: String,
    pub unassigned_conversations: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchScope {
    #[default]
    All,
    Project,
    Conversation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchEntityKind {
    #[default]
    All,
    Message,
    Artifact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalSearchMode {
    Fts5Trigram,
    Fts5Unicode,
    LikeFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchCapability {
    pub mode: LocalSearchMode,
    pub fts5_available: bool,
    pub trigram_available: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchQuery {
    pub query: String,
    #[serde(default)]
    pub scope: SearchScope,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub entity_kind: SearchEntityKind,
    #[serde(default)]
    pub artifact_type: Option<ArtifactType>,
    #[serde(default)]
    pub include_historical_versions: bool,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub offset: Option<u32>,
    #[serde(default)]
    pub search_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchHit {
    pub doc_id: String,
    pub entity_kind: String,
    pub entity_id: String,
    pub conversation_id: String,
    pub conversation_title: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub version_id: Option<String>,
    pub version_number: Option<u32>,
    pub is_current_version: bool,
    pub artifact_type: Option<ArtifactType>,
    pub title: String,
    pub snippet: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchResult {
    pub mode: LocalSearchMode,
    pub hits: Vec<LocalSearchHit>,
    pub total_approx: u64,
    pub has_more: bool,
    pub duration_ms: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchRebuildResult {
    pub indexed_messages: u64,
    pub indexed_artifacts: u64,
    pub duration_ms: u64,
    pub mode: LocalSearchMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryListQuery {
    #[serde(default)]
    pub scope: SearchScope,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub artifact_type: Option<ArtifactType>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryListResult {
    pub items: Vec<LibraryArtifactItem>,
    pub total: u64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCopyResult {
    pub artifact: ArtifactDocument,
    pub copied_from_artifact_id: String,
    pub copied_from_version_id: String,
    pub copied_from_conversation_id: String,
}

// ---------------------------------------------------------------- S4: research runs & citations

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResearchStage {
    Draft,
    AwaitingConfirm,
    Searching,
    Synthesizing,
    Generating,
    Completed,
    Rejected,
    Cancelled,
    Partial,
    Failed,
}
text_enum!(ResearchStage {
    Draft => "draft",
    AwaitingConfirm => "awaitingConfirm",
    Searching => "searching",
    Synthesizing => "synthesizing",
    Generating => "generating",
    Completed => "completed",
    Rejected => "rejected",
    Cancelled => "cancelled",
    Partial => "partial",
    Failed => "failed",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Web,
    Manual,
    AttachmentPage,
    TableRow,
}
text_enum!(SourceKind {
    Web => "web",
    Manual => "manual",
    AttachmentPage => "attachmentPage",
    TableRow => "tableRow",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SnippetBasis {
    SearchSnippet,
    WebPageBody,
    LinkLeadOnly,
    AttachmentExcerpt,
    TableRow,
    ManualEntry,
}
text_enum!(SnippetBasis {
    SearchSnippet => "searchSnippet",
    WebPageBody => "webPageBody",
    LinkLeadOnly => "linkLeadOnly",
    AttachmentExcerpt => "attachmentExcerpt",
    TableRow => "tableRow",
    ManualEntry => "manualEntry",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CitationLabelGroup {
    Manual,
    AutoBatch,
    Attachment,
}
text_enum!(CitationLabelGroup {
    Manual => "manual",
    AutoBatch => "autoBatch",
    Attachment => "attachment",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceVerificationStatus {
    Verified,
    Unverified,
    AssetMissing,
    LinkLeadOnly,
}
text_enum!(SourceVerificationStatus {
    Verified => "verified",
    Unverified => "unverified",
    AssetMissing => "assetMissing",
    LinkLeadOnly => "linkLeadOnly",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRun {
    pub id: String,
    pub conversation_id: String,
    pub request_id: Option<String>,
    pub goal: String,
    pub subquestions: Vec<String>,
    pub expected_output: Option<String>,
    pub mode: String,
    pub allowed_provider_id: Option<String>,
    pub allowed_provider_name: Option<String>,
    pub allowed_provider_kind: Option<SearchProviderKind>,
    pub allowed_provider_revision: Option<u32>,
    pub stage: ResearchStage,
    pub budget_limit: u32,
    pub budget_used: u32,
    pub turn_cap: u32,
    pub current_turn: u32,
    pub reconfirm_required: bool,
    pub error_kind: Option<ErrorKind>,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchBatch {
    pub id: String,
    pub run_id: String,
    pub seq: u32,
    pub turn_index: u32,
    pub call_id: Option<String>,
    pub query_hash: String,
    pub query_text: String,
    pub filters: serde_json::Value,
    pub provider_id: Option<String>,
    pub provider_name: Option<String>,
    pub provider_kind: Option<SearchProviderKind>,
    pub provider_revision: Option<u32>,
    pub status: String,
    pub counted_toward_budget: bool,
    pub reused_from_batch_id: Option<String>,
    pub duration_ms: u64,
    pub error_kind: Option<ErrorKind>,
    pub error_message: Option<String>,
    pub result_count: u32,
    pub created_at: i64,
    pub completed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSnapshot {
    pub id: String,
    pub kind: SourceKind,
    pub title: String,
    pub safe_url: Option<String>,
    pub canonical_url: Option<String>,
    pub domain: Option<String>,
    pub retrieved_at: i64,
    pub published_at: Option<String>,
    pub provider_id: Option<String>,
    pub provider_display_name: Option<String>,
    pub provider_kind: Option<SearchProviderKind>,
    pub batch_id: Option<String>,
    pub run_id: Option<String>,
    pub query_text: Option<String>,
    pub snippet: String,
    pub snippet_basis: SnippetBasis,
    pub supports_facts: bool,
    pub asset_id: Option<String>,
    pub asset_sha256: Option<String>,
    pub asset_name: Option<String>,
    pub locator: Option<serde_json::Value>,
    pub warnings: Vec<String>,
    pub duplicate_of_source_id: Option<String>,
    pub republication_of_source_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBindingView {
    pub binding_id: String,
    pub local_label: String,
    pub label_group: CitationLabelGroup,
    pub position: Option<i64>,
    pub anchor: Option<serde_json::Value>,
    pub verification_status: SourceVerificationStatus,
    pub snapshot: SourceSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRunDetail {
    pub run: ResearchRun,
    pub batches: Vec<SearchBatch>,
    pub sources: Vec<SourceSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchProviderTestPreview {
    pub provider_id: String,
    pub provider_name: String,
    pub kind: SearchProviderKind,
    pub endpoint: String,
    pub test_query: String,
    pub potential_cost_note: String,
}

// ---------------------------------------------------------------- S5: backup

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFileEntry {
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCounts {
    pub projects: u64,
    pub conversations: u64,
    pub messages: u64,
    pub artifacts: u64,
    pub artifact_versions: u64,
    pub assets: u64,
    pub research_runs: u64,
    pub search_batches: u64,
    pub source_snapshots: u64,
    pub search_providers: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub format_version: u32,
    pub app_version: String,
    pub schema_version: i64,
    pub created_at: i64,
    pub includes_private_history: bool,
    pub file_protection_note: String,
    pub excluded_categories: Vec<String>,
    pub counts: BackupCounts,
    pub files: Vec<BackupFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSavePathSelection {
    pub path: String,
    pub overwrite_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactExportPathSelection {
    pub path: String,
    pub overwrite_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupExportResult {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub manifest: BackupManifest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackupReconfigureKind {
    ModelProvider,
    SearchProvider,
    FetchProvider,
    McpServer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReconfigureNotice {
    pub kind: BackupReconfigureKind,
    pub id: String,
    pub name: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPreview {
    pub archive_path: String,
    pub archive_sha256: String,
    pub manifest: BackupManifest,
    pub integrity_ok: bool,
    pub foreign_keys_ok: bool,
    pub migrations_needed: bool,
    pub warnings: Vec<String>,
    pub reconfigure_notices: Vec<BackupReconfigureNotice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreResult {
    pub restored_from_path: String,
    pub safety_backup_path: Option<String>,
    pub counts: BackupCounts,
    pub schema_version: i64,
    pub reconfigure_notices: Vec<BackupReconfigureNotice>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------- Agent capabilities (A/C/E/G)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryCategory {
    #[serde(rename="creative_style")]
    CreativeStyle,
    #[serde(rename="workflow_format")]
    WorkflowFormat,
    #[serde(rename="profile_context")]
    ProfileContext,
    #[serde(rename="constraints")]
    Constraints,

    Name,
    Language,
    Style,
    Preference,
}
text_enum!(MemoryCategory {
    CreativeStyle => "creative_style",
    WorkflowFormat => "workflow_format",
    ProfileContext => "profile_context",
    Constraints => "constraints",

    Name => "name",
    Language => "language",
    Style => "style",
    Preference => "preference",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMemory {
    pub hit_count: i64,
    pub source_session_title: Option<String>,
    #[serde(rename="sourceSessionId")]
    pub source_session_id: Option<String>,
    pub id: String,
    pub category: MemoryCategory,
    pub content: String,
    pub enabled: bool,
    pub send_to_model: bool,
    pub source_conversation_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMemoryInput {
    pub category: MemoryCategory,
    pub content: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub send_to_model: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMemoryPatch {
    pub id: String,
    #[serde(default)]
    pub category: Option<MemoryCategory>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub send_to_model: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryProposalStatus {
    Pending,
    Confirmed,
    Rejected,
}
text_enum!(MemoryProposalStatus {
    Pending => "pending",
    Confirmed => "confirmed",
    Rejected => "rejected",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryProposal {
    pub id: String,
    pub conversation_id: String,
    pub message_id: Option<String>,
    pub category: MemoryCategory,
    pub proposed_content: String,
    pub existing_memory_id: Option<String>,
    pub existing_content: Option<String>,
    pub status: MemoryProposalStatus,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComputeRunStatus {
    Ok,
    SyntaxError,
    RuntimeError,
    Timeout,
    MemoryLimit,
    OutputLimit,
    Cancelled,
}
text_enum!(ComputeRunStatus {
    Ok => "ok",
    SyntaxError => "syntaxError",
    RuntimeError => "runtimeError",
    Timeout => "timeout",
    MemoryLimit => "memoryLimit",
    OutputLimit => "outputLimit",
    Cancelled => "cancelled",
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeResultDetail {
    pub code: String,
    #[serde(default)]
    pub input_label: Option<String>,
    #[serde(default)]
    pub input_sha256: Option<String>,
    pub status: ComputeRunStatus,
    pub stdout: String,
    pub stderr: String,
    #[serde(default)]
    pub structured_result: Option<serde_json::Value>,
    pub duration_ms: u64,
    pub runtime_version: String,
    pub truncated: bool,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputePlatformStatus {
    pub available: bool,
    pub platform: String,
    #[serde(default)]
    pub runtime_name: Option<String>,
    #[serde(default)]
    pub runtime_version: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageAssetSummary {
    pub asset_id: String,
    pub original_name: String,
    pub kind: AssetKind,
    pub mime: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub local_label: Option<String>,
    #[serde(default)]
    pub slice: Option<AssetSliceSelector>,
    pub selected_for_send: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationAssetItem {
    pub asset: AssetRecord,
    /// `"conversation"` or `"project"`.
    pub source: String,
    pub display_name: String,
    #[serde(default)]
    pub last_slice: Option<AssetSliceSelector>,
    pub revoked: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskStepStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}
text_enum!(TaskStepStatus {
    Pending => "pending",
    Running => "running",
    Completed => "completed",
    Failed => "failed",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressStep {
    pub id: String,
    pub seq: u32,
    pub title: String,
    pub status: TaskStepStatus,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub side_effect_committed: bool,
    #[serde(default = "default_step_revision")]
    pub revision: u32,
    #[serde(default)]
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub output_version_id: Option<String>,
    pub updated_at: i64,
}

fn default_step_revision() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationTask {
    pub id: String,
    pub conversation_id: String,
    pub title: String,
    pub status: TaskStepStatus,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub assistant_message_id: Option<String>,
    pub completed_count: u32,
    pub total_count: u32,
    pub steps: Vec<TaskProgressStep>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResumeContext {
    pub task: ConversationTask,
    pub resume_prompt: String,
}

// ---------------------------------------------------------------- Agent Routing, Parallel Compare & Evidence (D01-D05)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRoutingRule {
    pub task_kind: String,
    #[serde(default)]
    pub primary_id: Option<String>,
    #[serde(default)]
    pub allowed_fallbacks: Vec<String>,
    pub consent: bool,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingFallbackDecision {
    #[serde(default)]
    pub selected_model_id: Option<String>,
    pub switched: bool,
    pub reason: String,
    pub requires_reauth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelCompareBranch {
    pub run_id: String,
    pub model_id: String,
    pub status: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub usage_tokens: u64,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelCompareRun {
    pub id: String,
    pub conversation_id: String,
    pub run_ids: Vec<String>,
    pub budget: u64,
    pub reserved: u64,
    pub usage: u64,
    #[serde(default)]
    pub synthesis_id: Option<String>,
    pub status: String,
    #[serde(default)]
    pub branches: Vec<ParallelCompareBranch>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRange {
    pub start: usize,
    pub end: usize,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceSnapshotRef {
    pub snapshot_id: String,
    #[serde(default)]
    pub binding_id: Option<String>,
    #[serde(default)]
    pub range: Option<EvidenceRange>,
    #[serde(default)]
    pub fetched_at: Option<i64>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub supports_claim: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceClaimCheck {
    pub claim_id: String,
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub range: Option<EvidenceRange>,
    #[serde(default)]
    pub fetched_at: Option<i64>,
    #[serde(default)]
    pub published_at: Option<String>,
    pub verdict: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub binding_id: Option<String>,
    #[serde(default)]
    pub snapshot_refs: Vec<EvidenceSnapshotRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRefreshDiffLine {
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRefreshPreview {
    pub id: String,
    pub old_snapshot_id: String,
    pub new_hash: String,
    pub diff: Vec<SourceRefreshDiffLine>,
    pub binding_id: String,
    pub changed: bool,
    pub offline_fallback: bool,
    pub confirmed: bool,
}

// ---------------------------------------------------------------- New Artifacts: Image, Sheet, Chart Binding, Slides & PPTX (E01-E06)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenerateInput {
    pub conversation_id: String,
    pub prompt: String,
    #[serde(default)]
    pub reference_ids: Vec<String>,
    pub count: u32,
    #[serde(default)]
    pub seed: Option<u64>,
    pub model_id: String,
    #[serde(default)]
    pub consent_granted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCandidate {
    pub id: String,
    pub index: u32,
    pub status: String,
    pub seed: u64,
    #[serde(default)]
    pub png_base64: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenerateResult {
    pub candidates: Vec<ImageCandidate>,
    pub partial_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePadding {
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub left: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCapabilities {
    pub inpaint: bool,
    pub outpaint: bool,
    pub crop: bool,
    pub upscale: bool,
    pub matting: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageEditInput {
    pub conversation_id: String,
    pub artifact_id: String,
    pub version_id: String,
    #[serde(default)]
    pub mask_id: Option<String>,
    #[serde(default)]
    pub crop: Option<ImageCropRect>,
    #[serde(default)]
    pub padding: Option<ImagePadding>,
    #[serde(default)]
    pub scale: Option<u32>,
    #[serde(default)]
    pub alpha: Option<bool>,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetTabSpec {
    pub name: String,
    pub column_types: Vec<String>,
    pub cells: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetWorkbookSpec {
    pub sheets: Vec<SheetTabSpec>,
    pub column_types: Vec<String>,
    pub cells: Vec<Vec<String>>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetFilterRule {
    pub column: usize,
    pub op: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetPivotSpec {
    pub group_by: usize,
    pub value_column: usize,
    pub agg: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetQueryInput {
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub filters: Vec<SheetFilterRule>,
    #[serde(default)]
    pub pivot: Option<SheetPivotSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetPivotRow {
    pub group_key: String,
    pub value: f64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetQueryResult {
    pub filtered_rows: Vec<Vec<String>>,
    pub pivot_rows: Vec<SheetPivotRow>,
    pub total: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartDataBinding {
    pub id: String,
    pub artifact_id: String,
    #[serde(default)]
    pub dataset_artifact_id: Option<String>,
    pub dataset_version: String,
    pub range: String,
    pub script_hash: String,
    pub series_map: serde_json::Value,
    pub stale: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideShapeSpec {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub rasterized: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlidePageSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub shapes: Vec<SlideShapeSpec>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub script: String,
    pub slide_revision: u32,
    #[serde(default)]
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideDeckSpec {
    pub slide_ids: Vec<String>,
    pub theme: String,
    pub pages: Vec<SlidePageSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlidesExportOptions {
    pub page_size: String,
    #[serde(default)]
    pub shapes: Vec<SlideShapeSpec>,
    pub notes_mode: String,
    #[serde(default)]
    pub font_map: std::collections::BTreeMap<String, String>,
}

// ---------------------------------------------------------------- Project Platform, Transfer, Custom Types & Opt-in Sync (F01-F08)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardTransform {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub ref_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardEdge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBoardState {
    pub project_id: String,
    pub nodes: Vec<BoardNode>,
    pub edges: Vec<BoardEdge>,
    pub transform: BoardTransform,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBoardSelectionPayload {
    pub project_id: String,
    pub selection: Vec<String>,
    pub preview_items: Vec<BoardNode>,
    pub consent_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyImpactPreview {
    pub from_version: String,
    pub to_version: String,
    pub affected_ids: Vec<String>,
    pub cycle_detected: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyUpdateInput {
    pub artifact_id: String,
    pub from_version: String,
    pub to_version: String,
    pub update_set: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyUpdateResult {
    pub updated_ids: Vec<String>,
    pub stale_ids: Vec<String>,
    pub preserved_old_pointers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowParamDef {
    pub key: String,
    pub label: String,
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStepDef {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub tool_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectWorkflow {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub steps: Vec<WorkflowStepDef>,
    pub params: Vec<WorkflowParamDef>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunInput {
    pub workflow_id: String,
    #[serde(default)]
    pub input_refs: Vec<String>,
    #[serde(default)]
    pub param_values: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub tool_authorized: bool,
    /// Stops at a resumable checkpoint after this many steps per execution batch.
    #[serde(default)]
    pub max_steps_before_checkpoint: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunState {
    pub run_id: String,
    pub workflow_id: String,
    pub status: String,
    pub completed_step_ids: Vec<String>,
    #[serde(default)]
    pub checkpoint: Option<String>,
    pub outputs: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageBlobEntry {
    pub hash: String,
    pub ref_count: u32,
    pub bytes: u64,
    #[serde(default)]
    pub project_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRetentionPolicy {
    pub retention: u32,
    pub keep_latest: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupPreview {
    pub preview_id: String,
    pub reclaimable_bytes: u64,
    pub quarantined_hashes: Vec<String>,
    pub committed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTransferManifest {
    pub schema_version: u32,
    pub project_id: String,
    pub project_name: String,
    pub checksums: std::collections::BTreeMap<String, String>,
    pub counts: std::collections::BTreeMap<String, u64>,
    pub excluded_categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTransferImportResult {
    pub manifest: ProjectTransferManifest,
    pub id_map: std::collections::BTreeMap<String, String>,
    pub imported_project_id: String,
    pub remapped_for_collision: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomArtifactTypeDefinition {
    pub type_key: String,
    pub schema_version: u32,
    pub renderer: serde_json::Value,
    pub export_modes: Vec<String>,
    #[serde(default = "default_true_bool")]
    pub active: bool,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfig {
    pub enabled: bool,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub paired_device_id: Option<String>,
    /// Persisted per-project sync scopes (version/assets/board selection) so reopening settings
    /// can restore the exact selection instead of overwriting it with empty defaults.
    #[serde(default)]
    pub project_scopes: Vec<SyncProjectScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProjectScope {
    pub project_id: String,
    #[serde(default)]
    pub selected_version_ids: Vec<String>,
    #[serde(default)]
    pub include_assets: bool,
    #[serde(default)]
    pub include_board: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncScopePreview {
    pub project_id: String,
    pub included_versions: Vec<String>,
    pub included_assets: Vec<String>,
    pub included_board: bool,
    pub excluded_categories: Vec<String>,
    pub missing_dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflictEntry {
    pub object_id: String,
    pub local_version: String,
    pub remote_version: String,
    pub kept_both: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncTombstone {
    pub id: String,
    pub project_id: String,
    pub object_id: String,
    pub deleted_at: i64,
    pub remote_confirmed: bool,
    #[serde(default)]
    pub receipt_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncState {
    pub cursor: String,
    pub tombstones: Vec<SyncTombstone>,
    pub conflicts: Vec<SyncConflictEntry>,
    pub paused_offline: bool,
    pub synced_objects: u64,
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
        let mut map = self
            .map
            .lock()
            .map_err(|e| AppError::internal(e.to_string()))?;
        map.insert(provider_id.to_owned(), secret.to_owned());
        Ok(())
    }
    fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
        let map = self
            .map
            .lock()
            .map_err(|e| AppError::internal(e.to_string()))?;
        Ok(map.get(provider_id).cloned())
    }
    fn delete(&self, provider_id: &str) -> AppResult<()> {
        let mut map = self
            .map
            .lock()
            .map_err(|e| AppError::internal(e.to_string()))?;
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
        let e = ChatEvent::Usage(Usage {
            input_tokens: 1,
            output_tokens: 2,
            ..Default::default()
        });
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({"type": "usage", "inputTokens": 1, "outputTokens": 2})
        );
        let e = ChatEvent::Usage(Usage {
            input_tokens: 10,
            output_tokens: 20,
            reasoning_tokens: Some(8),
            duration_ms: Some(1000),
            tps: Some(20.0),
        });
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "usage",
                "inputTokens": 10,
                "outputTokens": 20,
                "reasoningTokens": 8,
                "durationMs": 1000,
                "tps": 20.0
            })
        );
        let e = ChatEvent::ReasoningDelta {
            text: "thinking...".into(),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({"type": "reasoningDelta", "text": "thinking..."})
        );
        let blocks = vec![
            MessageBlock::Thinking { text: "step 1".into() },
            MessageBlock::ToolCall { call_id: "call-1".into() },
            MessageBlock::Text { text: "done".into() },
        ];
        assert_eq!(
            serde_json::to_value(blocks).unwrap(),
            json!([
                {"type": "thinking", "text": "step 1"},
                {"type": "toolCall", "callId": "call-1"},
                {"type": "text", "text": "done"}
            ])
        );
        let e = ChatEvent::ToolApprovalRequired {
            request_id: "req-1".into(),
            call_id: "call-1".into(),
            approval_id: "apr-1".into(),
            tool_name: "artifact.create".into(),
            permission: "write local artifact".into(),
            summary: "Create artifact".into(),
            target: "local artifact store".into(),
            outbound_fields: vec!["title".into()],
            parameter_names: vec!["title".into(), "content".into()],
            result_destination: "current model".into(),
            headline: Some("需要授权".into()),
            recipient: None,
            outbound_preview: Some("preview".into()),
            cost_hint: Some("cost".into()),
            risk_note: Some("risk".into()),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "toolApprovalRequired",
                "requestId": "req-1",
                "callId": "call-1",
                "approvalId": "apr-1",
                "toolName": "artifact.create",
                "permission": "write local artifact",
                "summary": "Create artifact",
                "target": "local artifact store",
                "outboundFields": ["title"],
                "parameterNames": ["title", "content"],
                "resultDestination": "current model",
                "headline": "需要授权",
                "recipient": null,
                "outboundPreview": "preview",
                "costHint": "cost",
                "riskNote": "risk"
            })
        );
        let e = ChatEvent::ToolStatus {
            call_id: "call-1".into(),
            tool_name: "artifact.create".into(),
            tool_display_name: None,
            status: ToolCallStatus::Completed,
            summary: "done".into(),
            side_effect_committed: true,
            outcome_uncertain: false,
            artifact_id: Some("art-1".into()),
            artifact_version_id: Some("ver-1".into()),
            artifact_title: Some("Demo".into()),
            artifact_type: Some(ArtifactType::Html),
            artifact_operation: Some("create".into()),
            compute_result: None,
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "toolStatus",
                "callId": "call-1",
                "toolName": "artifact.create",
                "status": "completed",
                "summary": "done",
                "sideEffectCommitted": true,
                "outcomeUncertain": false,
                "artifactId": "art-1",
                "artifactVersionId": "ver-1",
                "artifactTitle": "Demo",
                "artifactType": "html",
                "artifactOperation": "create"
            })
        );
        let preparing = ChatEvent::ToolStatus {
            call_id: "call-2".into(),
            tool_name: "mcp.abc.def".into(),
            tool_display_name: Some("Docs / search".into()),
            status: ToolCallStatus::Preparing,
            summary: "正在准备调用外部工具…".into(),
            side_effect_committed: false,
            outcome_uncertain: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        };
        assert_eq!(
            serde_json::to_value(preparing).unwrap(),
            json!({
                "type": "toolStatus",
                "callId": "call-2",
                "toolName": "mcp.abc.def",
                "toolDisplayName": "Docs / search",
                "status": "preparing",
                "summary": "正在准备调用外部工具…",
                "sideEffectCommitted": false,
                "outcomeUncertain": false,
                "artifactId": null,
                "artifactVersionId": null,
                "artifactTitle": null,
                "artifactType": null,
                "artifactOperation": null
            })
        );
        let e = ChatEvent::ArtifactDraft {
            request_id: "req-1".into(),
            artifact_id: "art-1".into(),
            seq: 2,
            title: "Draft".into(),
            content: "{}".into(),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "artifactDraft",
                "requestId": "req-1",
                "artifactId": "art-1",
                "seq": 2,
                "title": "Draft",
                "content": "{}"
            })
        );
        let e = ChatEvent::ArtifactProposalCreated {
            proposal_id: "prop-1".into(),
            conversation_id: "conv-1".into(),
            artifact_id: "art-1".into(),
            base_version_id: "ver-1".into(),
            summary: "Update title".into(),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "artifactProposalCreated",
                "proposalId": "prop-1",
                "conversationId": "conv-1",
                "artifactId": "art-1",
                "baseVersionId": "ver-1",
                "summary": "Update title"
            })
        );
        let e = ChatEvent::ResearchProgress {
            run_id: "run-1".into(),
            batch_id: Some("batch-1".into()),
            stage: ResearchStage::Searching,
            budget_used: 1,
            budget_limit: 5,
            reconfirm_required: false,
            message: "Searching".into(),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "researchProgress",
                "runId": "run-1",
                "batchId": "batch-1",
                "stage": "searching",
                "budgetUsed": 1,
                "budgetLimit": 5,
                "reconfirmRequired": false,
                "message": "Searching"
            })
        );
        let e = ChatEvent::SourcesUpdated {
            message_id: "msg-1".into(),
            sources: vec![],
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({
                "type": "sourcesUpdated",
                "messageId": "msg-1",
                "sources": []
            })
        );
        let e = ChatEvent::Error {
            error: AppError::new(ErrorKind::RateLimit, "slow down"),
        };
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            json!({"type": "error", "error": {"kind": "rateLimit", "message": "slow down"}})
        );
        assert_eq!(
            serde_json::to_value(ChatEvent::Done).unwrap(),
            json!({"type": "done"})
        );
    }

    #[test]
    fn text_enums_match_serde() {
        for p in [
            Protocol::OpenAiChat,
            Protocol::OpenAiResponses,
            Protocol::Anthropic,
            Protocol::Gemini,
        ] {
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
        assert_eq!(
            serde_json::to_value(MessageRole::Assistant).unwrap(),
            json!("assistant")
        );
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

    #[test]
    fn error_constructors_conversions_and_json_error_mapping() {
        let stub = AppError::not_implemented();
        assert_eq!(stub.kind, ErrorKind::Internal);
        assert_eq!(stub.message, "not implemented");

        let parse_err = serde_json::from_str::<i32>("not-json").unwrap_err();
        let mapped: AppError = parse_err.into();
        assert_eq!(mapped.kind, ErrorKind::Internal);
        assert!(!mapped.message.is_empty());
    }

    #[test]
    fn serde_defaults_fill_optional_and_boolean_fields() {
        // default_true for FetchProviderCreateInput and Conversation.
        let fetch: FetchProviderCreateInput =
            serde_json::from_value(json!({"kind": "tavily", "name": "p"})).unwrap();
        assert!(fetch.add_to_pipeline);
        assert!(!fetch.auth_optional);

        let conversation: Conversation = serde_json::from_value(json!({
            "id": "c", "title": "t", "systemPromptMode": "inherit",
            "systemPromptOverride": null, "contextBudgetTokens": null,
            "preferredModelId": null, "createdAt": 0, "updatedAt": 0
        }))
        .unwrap();
        assert!(conversation.web_search_enabled);

        let mention: MentionReference = serde_json::from_value(json!({
            "kind": "file", "id": "f", "scope": "conversation", "excerptHash": "h"
        }))
        .unwrap();
        assert!(mention.valid);

        // default_unknown_capability_detail when vision is omitted.
        let details: ModelCapabilityDetails = serde_json::from_value(json!({
            "streaming": {"state": "unknown", "source": "unknown", "reason": ""},
            "systemInstruction": {"state": "unknown", "source": "unknown", "reason": ""},
            "toolCalling": {"state": "unknown", "source": "unknown", "reason": ""},
            "temperature": {"state": "unknown", "source": "unknown", "reason": ""},
            "thinking": {"state": "unknown", "source": "unknown", "reason": ""}
        }))
        .unwrap();
        assert_eq!(details.vision.state, CapabilityState::Unknown);
        assert_eq!(details.vision.source, CapabilitySource::Unknown);
        assert_eq!(details.vision.reason, "尚未验证视觉输入能力");

        // default_project_icon when icon is omitted.
        let project: Project = serde_json::from_value(json!({
            "id": "p", "name": "P", "description": "", "archived": false,
            "currentInstructionRevisionId": null, "currentInstructionRevision": null,
            "createdAt": 0, "updatedAt": 0
        }))
        .unwrap();
        assert_eq!(project.icon, "folder");

        // default_step_revision when revision is omitted.
        let step: TaskProgressStep = serde_json::from_value(json!({
            "id": "s", "seq": 1, "title": "Step", "status": "pending", "updatedAt": 0
        }))
        .unwrap();
        assert_eq!(step.revision, 1);

        // default_true_bool when active is omitted.
        let custom: CustomArtifactTypeDefinition = serde_json::from_value(json!({
            "typeKey": "board", "schemaVersion": 1, "renderer": {},
            "exportModes": []
        }))
        .unwrap();
        assert!(custom.active);
    }

    #[test]
    fn custom_type_key_and_artifact_type_helpers() {
        assert!(CustomTypeKey::new("").is_none());
        assert!(CustomTypeKey::new(&"k".repeat(64)).is_none());
        let key = CustomTypeKey::new("custom:board").unwrap();
        assert_eq!(key.as_str(), "custom:board");
        assert_eq!(key.to_string(), "custom:board");

        let artifact: ArtifactType = "custom:board".parse().unwrap();
        assert_eq!(artifact.custom_type_key(), Some("board"));
        assert_eq!(artifact.as_str(), "custom:board");
        assert_eq!(ArtifactType::Markdown.custom_type_key(), None);
        assert!("custom:Unknown".parse::<ArtifactType>().is_err());
        assert!("bogus".parse::<ArtifactType>().is_err());
    }

    #[test]
    fn poisoned_in_memory_credential_store_reports_internal_errors() {
        let store = InMemoryCredentialStore::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = store.map.lock().unwrap();
            panic!("poison credential map");
        }));
        assert_eq!(store.set("p", "s").unwrap_err().kind, ErrorKind::Internal);
        assert_eq!(store.get("p").unwrap_err().kind, ErrorKind::Internal);
        assert_eq!(store.delete("p").unwrap_err().kind, ErrorKind::Internal);
    }
}
