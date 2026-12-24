//! Chat runtime: builds the provider request from conversation history, drives the
//! adapter stream, forwards `ChatEvent`s to an event sink, writes the assistant
//! message (throttled ~500ms, final write on end).
//!
//! The core is Tauri-free so it can be tested with a fake adapter:
//! 1. [`resolve_target`] validates model → provider → API key (no writes).
//! 2. [`begin_send`] / [`begin_retry`] write the user/assistant rows and build the
//!    [`ChatRequest`] (one SQLite transaction, synchronous).
//! 3. [`run_stream`] drives the adapter and persists the reply through a
//!    [`ReplyStore`] (implemented for `Mutex<Connection>`); it never holds the lock
//!    across an `.await`.
//!
//! `commands::chat` glues these to `AppState` (inflight cancel tokens) and the
//! per-request `Channel<ChatEvent>`.

use crate::auth::codex::codex_access_key;
use crate::contract::{
    AppError, AppResult, ArtifactEditTargetRef, AttachedSearchSource, AuthMode, CapabilityState,
    ChatEvent, ChatRollbackResult, ChatSendResult, CredentialStore, ErrorKind, FeatureState,
    FeatureStatus, Message, MessageBlock, MessageRole, MessageStatus, Model, ReasoningSummaryMode,
    RestoredMessageAttachment, ThinkingSetting, ToolApprovalDecision, ToolApprovalPolicy,
    ToolAvailability, ToolBlocker, ToolCallStatus, ToolCallSummary, Usage, WebSearchMode,
};
use crate::provider::capabilities::ModelMetaCache;
use crate::provider::{
    ChatMessage, ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk, ToolCall,
    TurnFinishReason,
};
use crate::repo;
use crate::tools::web_search::{self, PinnedSearchProvider, SearchProvider};
use crate::tools::{
    ApprovalPresentation, ToolApprovalManager, ToolContext, ToolDescriptor, ToolFailureCategory,
    ToolRegistry,
};
use futures_util::StreamExt;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Assistant message ids whose stream task is alive in the current process. Lets
/// [`begin_retry_with_caches`] tell a genuinely running reply apart from a stale
/// `streaming`/`pending` row left behind by a previous process (crash / force-quit).
static ACTIVE_STREAM_MESSAGES: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Registers an assistant message as actively streaming until dropped. Dropping happens
/// on normal completion and during unwinding, so a panic can never pin a message as
/// "still generating".
pub struct ActiveStreamGuard {
    message_id: String,
}

impl ActiveStreamGuard {
    pub fn new(message_id: &str) -> Self {
        if let Ok(mut set) = ACTIVE_STREAM_MESSAGES.lock() {
            set.insert(message_id.to_owned());
        }
        Self {
            message_id: message_id.to_owned(),
        }
    }
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = ACTIVE_STREAM_MESSAGES.lock() {
            set.remove(&self.message_id);
        }
    }
}

fn is_stream_active(message_id: &str) -> bool {
    ACTIVE_STREAM_MESSAGES
        .lock()
        .map(|set| set.contains(message_id))
        .unwrap_or(true)
}

/// Title given to conversations created without one (see `conversation_create`).
pub const DEFAULT_TITLE: &str = "New chat";
/// Localized default title used by the Chinese UI.
pub const DEFAULT_TITLE_ZH: &str = "新会话";

fn is_default_title(title: &str) -> bool {
    matches!(title, DEFAULT_TITLE | DEFAULT_TITLE_ZH)
}
/// Maximum length (in chars) of a title derived from the first user message.
pub const AUTO_TITLE_MAX_CHARS: usize = 30;
/// Minimum interval between streaming writes of the assistant message.
pub const PERSIST_INTERVAL: Duration = Duration::from_millis(500);
/// Conservative input-window fallback when the endpoint has no verified context limit.
pub const DEFAULT_CONTEXT_BUDGET_TOKENS: u32 = 24_000;
const OUTPUT_TOKEN_RESERVE: u32 = 2_048;
const REASONING_TOKEN_RESERVE: u32 = 2_048;

/// A validated model ready to be called.
#[derive(Debug, Clone)]
pub struct ChatTarget {
    pub model: Model,
    pub config: ProviderConfig,
}

/// Rows written for a request plus the request to send to the provider.
#[derive(Debug, Clone)]
pub struct PreparedChat {
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub request: ChatRequest,
    pub enabled_tools: Vec<String>,
    pub conversation_id: String,
    pub context_budget_tokens: u32,
}

impl PreparedChat {
    pub fn into_result(self, request_id: String) -> (ChatSendResult, ChatRequest) {
        let result = ChatSendResult {
            request_id,
            user_message_id: self.user_message_id,
            assistant_message_id: self.assistant_message_id,
        };
        (result, self.request)
    }
}

/// Builds a whitelisted, redacted preview of the outbound request payload (B07).
/// Masks API keys, bearer tokens, emails, and secret prefixes before display; never writes ephemeral sessions to disk.
pub fn build_redacted_request_preview(
    conversation_id: &str,
    model_id: &str,
    messages: &[Message],
    ephemeral: bool,
) -> crate::contract::RedactedRequestPreview {
    build_redacted_request_preview_full(conversation_id, model_id, messages, None, &[], ephemeral)
}

pub(crate) fn preview_system_and_task(
    conn: &Connection,
    conversation_id: &str,
    model_id: &str,
    user_query: &str,
    effective_tools_override: Option<&[String]>,
    model_meta_cache: Option<&ModelMetaCache>,
) -> (Option<String>, Option<String>, bool) {
    let conversation = match repo::conversation::get(conn, conversation_id) {
        Ok(c) => c,
        Err(_) => return (None, None, false),
    };
    let ctx = conversation_context_with_caches(
        conn,
        &conversation,
        model_id,
        user_query,
        effective_tools_override,
        model_meta_cache,
    )
    .ok();
    let supports_system = ctx.as_ref().is_some_and(|v| v.5);
    let system = ctx.and_then(|v| v.0);
    let task = repo::task_progress::build_active_task_runtime_directive(conn, conversation_id)
        .ok()
        .flatten();
    (system, task, supports_system)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PreviewMetadata {
    pub(crate) blocked_reason: Option<String>,
    pub(crate) budget_tokens: Option<u32>,
    pub(crate) trimmed: bool,
}

pub fn build_redacted_request_preview_full(
    conversation_id: &str,
    model_id: &str,
    messages: &[Message],
    system: Option<&str>,
    extra_notes: &[String],
    ephemeral: bool,
) -> crate::contract::RedactedRequestPreview {
    build_redacted_request_preview_full_with_meta(
        conversation_id,
        model_id,
        messages,
        system,
        extra_notes,
        ephemeral,
        PreviewMetadata::default(),
    )
}

pub(crate) fn build_redacted_request_preview_full_with_meta(
    conversation_id: &str,
    model_id: &str,
    messages: &[Message],
    system: Option<&str>,
    extra_notes: &[String],
    ephemeral: bool,
    metadata: PreviewMetadata,
) -> crate::contract::RedactedRequestPreview {
    let mut redacted_segments = 0u32;
    let clean_system = system.map(|raw| {
        let (clean, count) = redact_sensitive_text(raw);
        redacted_segments = redacted_segments.saturating_add(count);
        clean
    });
    let projected: Vec<Value> = messages
        .iter()
        .map(|m| {
            // Mirror build_request: user messages include their attached search-source listing.
            let projected_content = if m.role == MessageRole::User {
                format_user_content_with_sources(&m.content, &m.sources)
            } else {
                m.content.clone()
            };
            let (clean, count) = redact_sensitive_text(&projected_content);
            redacted_segments = redacted_segments.saturating_add(count);
            serde_json::json!({
                "role": m.role.as_str(),
                "content": clean,
                "attachmentCount": m.attachments.len(),
                "sourceCount": m.sources.len(),
            })
        })
        .collect();
    let notes: Vec<String> = extra_notes
        .iter()
        .map(|raw| {
            let (clean, count) = redact_sensitive_text(raw);
            redacted_segments = redacted_segments.saturating_add(count);
            clean
        })
        .collect();
    let payload = serde_json::json!({
        "modelId": model_id,
        "ephemeral": ephemeral,
        "system": clean_system,
        "messages": projected,
        "contextNotes": notes,
    });
    let estimated_bytes = serde_json::to_vec(&payload).map(|v| v.len() as u64).unwrap_or(0);
    crate::contract::RedactedRequestPreview {
        request_id: repo::new_id(),
        conversation_id: conversation_id.to_owned(),
        ephemeral,
        model_id: model_id.to_owned(),
        redacted_preview: payload,
        redacted_segments,
        estimated_bytes,
        blocked_reason: metadata.blocked_reason,
        budget_tokens: metadata.budget_tokens,
        trimmed: metadata.trimmed,
    }
}

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

static STRICT_OFFLINE_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_strict_offline_active(active: bool) {
    STRICT_OFFLINE_ACTIVE.store(active, AtomicOrdering::SeqCst);
}

pub fn is_strict_offline_active() -> bool {
    STRICT_OFFLINE_ACTIVE.load(AtomicOrdering::SeqCst)
}

fn redact_sensitive_text(input: &str) -> (String, u32) {
    crate::privacy::redact_text(input)
}

/// Records an online or blocked outbound network audit entry (sanitized host + category + real byte count).
/// Never logs request bodies, prompts, or credentials.
pub fn record_outbound_audit_db(
    db: &std::sync::Mutex<Connection>,
    destination: &str,
    category: &str,
    bytes: u64,
    outcome: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) {
    if let Ok(conn) = db.lock() {
        let _ = repo::settings::record_outbound_audit(
            &conn,
            destination,
            category,
            bytes,
            outcome,
            conversation_id,
            request_id,
        );
    }
}

/// Checks Strict Offline mode before any outbound network operation and writes a sanitized audit entry when blocked.
pub fn ensure_outbound_allowed(
    conn: &Connection,
    destination: &str,
    category: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) -> AppResult<()> {
    if is_strict_offline_active() || repo::settings::is_strict_offline(conn) {
        let _ = repo::settings::record_outbound_audit(
            conn,
            destination,
            category,
            0,
            "blocked_offline",
            conversation_id,
            request_id,
        );
        return Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        ));
    }
    Ok(())
}

/// Validates that a model's resolved capabilities can actually serve `task_kind`.
/// Non-chat/embedding models are never eligible; tool-assisted tasks also require at least
/// unverified/attemptable tool-calling capability (never an explicitly unsupported model).
pub fn model_supports_task(
    conn: &Connection,
    model_id: &str,
    task_kind: &str,
    model_meta_cache: Option<&ModelMetaCache>,
    requires_tools: bool,
) -> AppResult<bool> {
    let caps = match model_meta_cache {
        Some(cache) => {
            crate::provider::capabilities::for_model_with_caches(conn, cache, model_id)?
        }
        None => crate::provider::capabilities::for_model(conn, model_id)?,
    };
    if caps.is_chat_model == CapabilityState::Unsupported {
        return Ok(false);
    }
    if requires_tools && caps.tool_calling == CapabilityState::Unsupported {
        return Ok(false);
    }
    // Task-specific minimum checks: coding/writing/analysis all require a verified or
    // attemptable chat model; keep task_kind normalization strict to avoid silent misrouting.
    let normalized = task_kind.trim();
    if normalized.is_empty() {
        return Ok(false);
    }
    Ok(true)
}

/// Resolves a consented, enabled, credential-backed and capability-compatible fallback target
/// for the exact `task_kind` + primary model when the primary hits HTTP 429 RateLimit (D01).
/// NEVER mutates global `manualModelId` or `preferred_model_id`.
pub fn resolve_rate_limit_fallback_target(
    conn: &Connection,
    creds: &dyn CredentialStore,
    primary_model_id: &str,
    task_kind: &str,
    model_meta_cache: Option<&ModelMetaCache>,
    requires_tools: bool,
) -> AppResult<Option<ChatTarget>> {
    let kind = task_kind.trim();
    if kind.is_empty() || is_strict_offline_active() || repo::settings::is_strict_offline(conn) {
        return Ok(None);
    }
    let rules = crate::commands::workspace_d::load_routing_rules(conn)?;
    // Select the exact rule for this task kind + primary model; never the first primary_id
    // match across unrelated task kinds, and a rule with `primary_id = None` never hijacks.
    let matching_rule = rules.into_iter().find(|r| {
        r.task_kind.trim() == kind
            && r.consent
            && r.primary_id.as_deref() == Some(primary_model_id)
            && !r.allowed_fallbacks.is_empty()
    });
    let Some(rule) = matching_rule else {
        return Ok(None);
    };
    let mut available_ids = Vec::new();
    for candidate_id in &rule.allowed_fallbacks {
        if candidate_id == primary_model_id {
            continue;
        }
        let Some(prov) = repo::model::get(conn, candidate_id)
            .ok()
            .and_then(|m| repo::provider::get(conn, &m.provider_id).ok())
        else {
            continue;
        };
        if !prov.enabled {
            continue;
        }
        // Credential/offline validation via resolve_target; skip candidates that cannot auth.
        if resolve_target(conn, creds, candidate_id).is_err() {
            continue;
        }
        if !model_supports_task(conn, candidate_id, kind, model_meta_cache, requires_tools)? {
            continue;
        }
        available_ids.push(candidate_id.clone());
    }
    if available_ids.is_empty() {
        return Ok(None);
    }
    let decision = crate::commands::workspace_d::resolve_fallback_inner(
        conn,
        kind,
        ErrorKind::RateLimit,
        &available_ids,
    )?;
    if decision.switched {
        if let Some(fallback_id) = decision.selected_model_id {
            if let Ok(target) = resolve_target(conn, creds, &fallback_id) {
                return Ok(Some(target));
            }
        }
    }
    Ok(None)
}

/// Validates `model_id` → its provider (must be enabled) → the provider's API key.
pub fn resolve_target(
    conn: &Connection,
    creds: &dyn CredentialStore,
    model_id: &str,
) -> AppResult<ChatTarget> {
    let model = repo::model::get(conn, model_id).map_err(|e| not_found_as(e, "model not found"))?;
    let provider = repo::provider::get(conn, &model.provider_id)
        .map_err(|e| not_found_as(e, "provider not found"))?;
    ensure_outbound_allowed(conn, &provider.base_url, "model", None, None)?;
    if !provider.enabled {
        return Err(AppError::invalid(format!(
            "provider \"{}\" is disabled",
            provider.name
        )));
    }
    let cred_key = match provider.auth_mode {
        AuthMode::ApiKey => provider.id.clone(),
        AuthMode::CodexOAuth => codex_access_key(&provider.id),
    };
    let api_key = creds
        .get(&cred_key)?
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Auth,
                format!("no API key set for provider \"{}\"", provider.name),
            )
        })?;
    let account_id = provider.account_meta.and_then(|m| m.account_id);
    let config = ProviderConfig {
        protocol: provider.protocol,
        base_url: provider.base_url,
        api_key,
        auth_mode: provider.auth_mode,
        account_id,
    };
    Ok(ChatTarget { model, config })
}

fn not_found_as(e: AppError, message: &str) -> AppError {
    if e.kind == ErrorKind::NotFound {
        AppError::not_found(message)
    } else {
        e
    }
}

/// Inserts the user message (`done`) and an empty assistant message (`streaming`),
/// touches the conversation, auto-titles it on the first exchange and returns the
/// request built from the history.
pub fn begin_send(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
) -> AppResult<PreparedChat> {
    begin_send_with_thinking(conn, conversation_id, target, content, None)
}

pub const TOOLS_ENABLED_SETTING: &str = "agent.tools.enabled";
pub const WEB_SEARCH_ENABLED_SETTING: &str = "web.search.enabled";

/// Snapshot of live MCP session state used to compute unified feature availability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpStatusSnapshot {
    pub configured_count: usize,
    pub connected_count: usize,
    pub registered_mcp_tools: Vec<String>,
}

pub fn mcp_status_snapshot(
    conn: &Connection,
    mcp: &crate::tools::mcp::McpManager,
    registry: &ToolRegistry,
) -> AppResult<McpStatusSnapshot> {
    let servers = repo::mcp::list(conn)?;
    let configured_count = servers.len();
    let mut connected_count = 0usize;
    for s in &servers {
        if mcp.is_connected(&s.config.id)? {
            connected_count += 1;
        }
    }
    let registered_mcp_tools = registry
        .list()?
        .into_iter()
        .map(|t| t.name)
        .filter(|name| name.starts_with("mcp."))
        .collect();
    Ok(McpStatusSnapshot {
        configured_count,
        connected_count,
        registered_mcp_tools,
    })
}

/// Separates model capability resolution from whether the current turn is eligible
/// to send tool definitions. Shared across blockers, effective tools, Artifact,
/// web search, and MCP status calculations so UI and runtime never drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelToolEligibility {
    /// Chat model whose tool calling is known to be supported.
    Supported,
    /// Chat model whose tool calling capability is unknown; tools are attempted
    /// on normal requests only when the user has enabled and allowed them.
    UnknownAttempt,
    /// Chat model explicitly known not to support tool calling.
    Unsupported,
    /// Non-chat model (embeddings, audio, image, moderation, etc.).
    NonChatModel,
}

impl ModelToolEligibility {
    pub fn from_capabilities(capabilities: &crate::contract::ModelCapabilities) -> Self {
        if capabilities.is_chat_model == CapabilityState::Unsupported {
            return Self::NonChatModel;
        }
        match capabilities.tool_calling {
            CapabilityState::Supported => Self::Supported,
            CapabilityState::Unknown => Self::UnknownAttempt,
            CapabilityState::Unsupported => Self::Unsupported,
        }
    }

    pub fn allows_sending_tools(self) -> bool {
        matches!(self, Self::Supported | Self::UnknownAttempt)
    }
}

/// Computes the exact intersection of tools allowed for this model under the single
/// built-in Agent Runtime (global toggle ∩ model eligibility ∩ user allowlist ∩ registered).
/// Shared by send, retry, and UI status queries so system prompts never drift from `request.tools`.
pub fn resolve_effective_tools(
    conn: &Connection,
    creds: &dyn CredentialStore,
    registry: &ToolRegistry,
    model_id: &str,
) -> AppResult<ToolAvailability> {
    resolve_effective_tools_with_caches(conn, creds, None, registry, model_id, None)
}

pub fn resolve_effective_tools_with_caches(
    conn: &Connection,
    creds: &dyn CredentialStore,
    model_meta_cache: Option<&ModelMetaCache>,
    registry: &ToolRegistry,
    model_id: &str,
    search_provider_override: Option<&str>,
) -> AppResult<ToolAvailability> {
    resolve_effective_tools_full(
        conn,
        creds,
        model_meta_cache,
        registry,
        None,
        model_id,
        search_provider_override,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_effective_tools_full(
    conn: &Connection,
    creds: &dyn CredentialStore,
    model_meta_cache: Option<&ModelMetaCache>,
    registry: &ToolRegistry,
    mcp_snapshot: Option<&McpStatusSnapshot>,
    model_id: &str,
    search_provider_override: Option<&str>,
) -> AppResult<ToolAvailability> {
    resolve_effective_tools_with_options(
        conn,
        creds,
        model_meta_cache,
        registry,
        mcp_snapshot,
        model_id,
        search_provider_override,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_effective_tools_with_options(
    conn: &Connection,
    creds: &dyn CredentialStore,
    model_meta_cache: Option<&ModelMetaCache>,
    registry: &ToolRegistry,
    mcp_snapshot: Option<&McpStatusSnapshot>,
    model_id: &str,
    search_provider_override: Option<&str>,
    web_search_enabled_override: Option<bool>,
    approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<ToolAvailability> {
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    let mut blockers = Vec::new();
    let policy_denied = approval_policy == Some(ToolApprovalPolicy::Deny);
    let strict_offline = prefs.strict_offline;
    let session_web_search_enabled = !strict_offline && web_search_enabled_override.unwrap_or(true);
    if strict_offline {
        blockers.push(ToolBlocker {
            code: "strict_offline".into(),
            message: "严格离线模式已开启，已禁用全部联网与远程 MCP 工具".into(),
            settings_target: Some("privacy".into()),
        });
    }
    if policy_denied {
        blockers.push(ToolBlocker {
            code: "policy_denied".into(),
            message: "当前输入框已设为拒绝工具".into(),
            settings_target: None,
        });
    } else if !prefs.tools_enabled {
        blockers.push(ToolBlocker {
            code: "global_disabled".into(),
            message: "全局工具开关未开启".into(),
            settings_target: Some("tools".into()),
        });
    }

    let model = repo::model::get(conn, model_id)?;
    let provider = repo::provider::get(conn, &model.provider_id)?;
    let capabilities = match model_meta_cache {
        Some(meta_cache) => crate::provider::capabilities::for_model_with_caches(
            conn,
            meta_cache,
            model_id,
        )?,
        None => crate::provider::capabilities::for_model(conn, model_id)?,
    };
    let provider_target = format!("models:provider:{}", provider.id);
    if !provider.enabled {
        blockers.push(ToolBlocker {
            code: "provider_disabled".into(),
            message: "当前模型所属厂商已停用".into(),
            settings_target: Some(provider_target.clone()),
        });
    }
    let eligibility = ModelToolEligibility::from_capabilities(&capabilities);
    match eligibility {
        ModelToolEligibility::NonChatModel => {
            blockers.push(ToolBlocker {
                code: "non_chat_model".into(),
                message: "当前模型属于非对话模型，不支持对话或工具调用".into(),
                settings_target: Some(provider_target.clone()),
            });
        }
        ModelToolEligibility::Unsupported => {
            blockers.push(ToolBlocker {
                code: "model_unsupported".into(),
                message: "当前模型不支持工具调用".into(),
                settings_target: Some(provider_target.clone()),
            });
        }
        ModelToolEligibility::Supported | ModelToolEligibility::UnknownAttempt => {}
    }

    if prefs.allowed_tools.is_empty() {
        blockers.push(ToolBlocker {
            code: "no_allowed_tools".into(),
            message: "尚未在「工具与连接」中开启任何工具".into(),
            settings_target: Some("tools".into()),
        });
    }

    let search_target_id = search_provider_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(prefs.default_search_provider_id.as_deref());
    let search_record = search_target_id.and_then(|id| repo::search::find(conn, id).ok().flatten());
    let search_has_key = match &search_record {
        Some(rec) => creds
            .get(&rec.credential_ref)?
            .is_some_and(|key| !key.trim().is_empty()),
        None => false,
    };
    let search_enabled = session_web_search_enabled
        && prefs.web_search_mode == WebSearchMode::Model
        && search_record.is_some()
        && search_has_key;

    let registered = registry
        .list()?
        .into_iter()
        .map(|tool| tool.name)
        .collect::<HashSet<_>>();

    let fallback_mcp;
    let mcp_snap = match mcp_snapshot {
        Some(snap) => snap,
        None => {
            let configured_count = repo::mcp::list(conn).map(|list| list.len()).unwrap_or(0);
            let registered_mcp_tools: Vec<String> = registered
                .iter()
                .filter(|n| n.starts_with("mcp."))
                .cloned()
                .collect();
            fallback_mcp = McpStatusSnapshot {
                configured_count,
                connected_count: if !registered_mcp_tools.is_empty() { 1 } else { 0 },
                registered_mcp_tools,
            };
            &fallback_mcp
        }
    };

    let artifact_registered = registered.iter().any(|t| t.starts_with("artifact."));
    let web_search_registered = registered.contains("web.search");

    let effective_tools = if policy_denied
        || !prefs.tools_enabled
        || !provider.enabled
        || !eligibility.allows_sending_tools()
        || prefs.allowed_tools.is_empty()
    {
        Vec::new()
    } else {
        if session_web_search_enabled
            && prefs.allowed_tools.iter().any(|t| t == "web.search")
            && !search_enabled
        {
            let message = match prefs.web_search_mode {
                WebSearchMode::Off => "联网检索当前已关闭",
                WebSearchMode::Manual => "联网检索设为「仅手动」，未允许模型请求",
                WebSearchMode::Model if search_record.is_none() => "尚未选择默认联网检索服务商",
                WebSearchMode::Model => "所选联网检索服务商缺少 API Key",
            };
            blockers.push(ToolBlocker {
                code: "web_search_disabled".into(),
                message: message.into(),
                settings_target: Some("tools:web-search".into()),
            });
        }
        let mut tools = prefs
            .allowed_tools
            .iter()
            .filter(|name| registered.contains(*name))
            .filter(|name| name.as_str() != "web.search" || search_enabled)
            .filter(|name| {
                !strict_offline
                    || (name.as_str() != "web.search"
                        && name.as_str() != "web.fetch"
                        && name.as_str() != "web.browse"
                        && !name.starts_with("mcp."))
            })
            .cloned()
            .collect::<Vec<_>>();
        let push_unique = |list: &mut Vec<String>, name: &str| {
            if registered.contains(name) && !list.iter().any(|t| t == name) {
                list.push(name.to_owned());
            }
        };
        if !strict_offline && session_web_search_enabled && prefs.web_search_mode != WebSearchMode::Off {
            push_unique(&mut tools, "web.fetch");
            push_unique(&mut tools, "web.browse");
        }

        push_unique(&mut tools, "attachment.read_authorized");
        push_unique(&mut tools, "conversation.search");
        push_unique(&mut tools, "conversation.read");
        push_unique(&mut tools, "task.plan");
        push_unique(&mut tools, "task.update");
        push_unique(&mut tools, "python.exec");
        if tools.is_empty() && blockers.is_empty() {
            blockers.push(ToolBlocker {
                code: "tools_unregistered".into(),
                message: "所选工具当前未注册或服务未连接".into(),
                settings_target: Some("tools:mcp".into()),
            });
        }
        tools
    };

    let artifact_available = effective_tools.iter().any(|t| t.starts_with("artifact."));
    let web_search_available = effective_tools.iter().any(|t| t == "web.search");
    let search_name = search_record.as_ref().map(|r| r.name.as_str());

    let artifact_status = compute_artifact_status(
        &prefs,
        provider.enabled,
        eligibility,
        artifact_registered,
        artifact_available,
        &provider_target,
    );
    let web_search_status = if !session_web_search_enabled {
        FeatureStatus {
            state: FeatureState::Disabled,
            label: "已关闭".into(),
            detail: "当前会话已在输入栏关闭联网搜索".into(),
            settings_target: None,
        }
    } else {
        compute_web_search_status(
            &prefs,
            provider.enabled,
            eligibility,
            search_name,
            search_has_key,
            web_search_registered,
            web_search_available,
            &provider_target,
        )
    };
    let mcp_status = compute_mcp_status(
        &prefs,
        provider.enabled,
        eligibility,
        mcp_snap,
        &provider_target,
    );

    Ok(ToolAvailability {
        available: !effective_tools.is_empty(),
        effective_tools,
        blockers,
        artifact_available,
        web_search_available,
        web_search_provider_name: search_record.map(|rec| rec.name),
        artifact_status: Some(artifact_status),
        web_search_status: Some(web_search_status),
        mcp_status: Some(mcp_status),
    })
}

fn compute_artifact_status(
    prefs: &crate::contract::RuntimePreferences,
    provider_enabled: bool,
    eligibility: ModelToolEligibility,
    artifact_registered: bool,
    artifact_available: bool,
    provider_target: &str,
) -> FeatureStatus {
    if !prefs.artifact_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "已关闭".into(),
            detail: "在「工具与连接」中开启 Artifact".into(),
            settings_target: Some("tools".into()),
        };
    }
    if !prefs.tools_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "总开关已关闭".into(),
            detail: "Artifact 已开启，需先打开「启用工具」总开关".into(),
            settings_target: Some("tools".into()),
        };
    }
    if !provider_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "厂商已停用".into(),
            detail: "当前模型所属厂商已停用".into(),
            settings_target: Some(provider_target.to_owned()),
        };
    }
    match eligibility {
        ModelToolEligibility::NonChatModel => FeatureStatus {
            state: FeatureState::Unsupported,
            label: "非对话模型".into(),
            detail: "当前模型属于非对话模型，不支持对话或工具调用".into(),
            settings_target: Some(provider_target.to_owned()),
        },
        ModelToolEligibility::Unsupported => FeatureStatus {
            state: FeatureState::Unsupported,
            label: "不支持".into(),
            detail: "当前模型不支持工具调用".into(),
            settings_target: Some(provider_target.to_owned()),
        },
        ModelToolEligibility::Supported if artifact_available => FeatureStatus {
            state: FeatureState::Available,
            label: "可用".into(),
            detail: "已开启，每次创建或修改需单独批准".into(),
            settings_target: None,
        },
        ModelToolEligibility::UnknownAttempt if artifact_available => FeatureStatus {
            state: FeatureState::Available,
            label: "可尝试".into(),
            detail: "当前模型工具能力未知；已开启并授权工具，将在对话中直接尝试，每次创建或修改需单独批准".into(),
            settings_target: None,
        },
        ModelToolEligibility::Supported | ModelToolEligibility::UnknownAttempt if !artifact_registered => FeatureStatus {
            state: FeatureState::NeedsSetup,
            label: "不可用".into(),
            detail: "内置 Artifact 工具未注册".into(),
            settings_target: Some("tools".into()),
        },
        ModelToolEligibility::Supported | ModelToolEligibility::UnknownAttempt => FeatureStatus {
            state: FeatureState::Disabled,
            label: "已关闭".into(),
            detail: "在「工具与连接」中开启 Artifact".into(),
            settings_target: Some("tools".into()),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_web_search_status(
    prefs: &crate::contract::RuntimePreferences,
    provider_enabled: bool,
    eligibility: ModelToolEligibility,
    search_name: Option<&str>,
    search_has_key: bool,
    web_search_registered: bool,
    web_search_available: bool,
    provider_target: &str,
) -> FeatureStatus {
    if prefs.web_search_mode == WebSearchMode::Off {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "已关闭".into(),
            detail: "可在「工具与连接」中配置联网检索".into(),
            settings_target: Some("tools:web-search".into()),
        };
    }
    let Some(name) = search_name else {
        return FeatureStatus {
            state: FeatureState::NeedsSetup,
            label: "待配置".into(),
            detail: "尚未选择默认联网检索服务商".into(),
            settings_target: Some("tools:web-search".into()),
        };
    };
    if !search_has_key {
        return FeatureStatus {
            state: FeatureState::NeedsSetup,
            label: "待配置".into(),
            detail: format!("「{name}」缺少 API Key"),
            settings_target: Some("tools:web-search".into()),
        };
    }
    if prefs.web_search_mode == WebSearchMode::Manual {
        return FeatureStatus {
            state: FeatureState::ManualOnly,
            label: "仅手动".into(),
            detail: format!("可通过输入栏手动检索（{name}）；未允许模型自动请求"),
            settings_target: Some("tools:web-search".into()),
        };
    }
    // WebSearchMode::Model with valid default provider & key.
    if !prefs.tools_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "总开关已关闭".into(),
            detail: format!("已配置「{name}」，需先打开「启用工具」总开关（当前仍可手动检索）"),
            settings_target: Some("tools".into()),
        };
    }
    if !provider_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "厂商已停用".into(),
            detail: "当前模型所属厂商已停用".into(),
            settings_target: Some(provider_target.to_owned()),
        };
    }
    match eligibility {
        ModelToolEligibility::NonChatModel => FeatureStatus {
            state: FeatureState::Unsupported,
            label: "非对话模型".into(),
            detail: "当前模型属于非对话模型，不支持对话或工具调用".into(),
            settings_target: Some(provider_target.to_owned()),
        },
        ModelToolEligibility::Unsupported => FeatureStatus {
            state: FeatureState::ManualOnly,
            label: "仅手动".into(),
            detail: format!("当前模型不支持工具调用；仍可使用「{name}」手动检索"),
            settings_target: Some("tools:web-search".into()),
        },
        ModelToolEligibility::Supported if web_search_available => FeatureStatus {
            state: FeatureState::Available,
            label: "可用".into(),
            detail: format!("已允许模型请求（{name}），每次调用需单独批准"),
            settings_target: None,
        },
        ModelToolEligibility::UnknownAttempt if web_search_available => FeatureStatus {
            state: FeatureState::Available,
            label: "可尝试".into(),
            detail: format!("当前模型工具能力未知；已允许模型请求（{name}），将在对话中直接尝试，每次调用需单独批准"),
            settings_target: None,
        },
        ModelToolEligibility::Supported | ModelToolEligibility::UnknownAttempt if !web_search_registered => FeatureStatus {
            state: FeatureState::NeedsSetup,
            label: "不可用".into(),
            detail: "联网检索工具未注册".into(),
            settings_target: Some("tools:web-search".into()),
        },
        ModelToolEligibility::Supported | ModelToolEligibility::UnknownAttempt => FeatureStatus {
            state: FeatureState::ManualOnly,
            label: "仅手动".into(),
            detail: format!("尚未允许模型调用联网检索（{name}）"),
            settings_target: Some("tools:web-search".into()),
        },
    }
}

fn compute_mcp_status(
    prefs: &crate::contract::RuntimePreferences,
    provider_enabled: bool,
    eligibility: ModelToolEligibility,
    mcp: &McpStatusSnapshot,
    provider_target: &str,
) -> FeatureStatus {
    if mcp.configured_count == 0 {
        return FeatureStatus {
            state: FeatureState::NeedsSetup,
            label: "未配置".into(),
            detail: "尚未添加 MCP 服务".into(),
            settings_target: Some("tools:mcp".into()),
        };
    }
    if mcp.connected_count == 0 {
        return FeatureStatus {
            state: FeatureState::Disconnected,
            label: "未连接".into(),
            detail: format!("已配置 {} 个服务，需手动连接后发现工具", mcp.configured_count),
            settings_target: Some("tools:mcp".into()),
        };
    }
    let allowed_mcp_count = prefs
        .allowed_tools
        .iter()
        .filter(|t| t.starts_with("mcp.") && mcp.registered_mcp_tools.iter().any(|r| r == *t))
        .count();
    if allowed_mcp_count == 0 {
        return FeatureStatus {
            state: FeatureState::NoEnabledTools,
            label: "未启用工具".into(),
            detail: format!("已连接 {} 个服务，尚未允许任何 MCP 工具", mcp.connected_count),
            settings_target: Some("tools:mcp".into()),
        };
    }
    if !prefs.tools_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "总开关已关闭".into(),
            detail: format!("已允许 {allowed_mcp_count} 个 MCP 工具，需先打开「启用工具」总开关"),
            settings_target: Some("tools".into()),
        };
    }
    if !provider_enabled {
        return FeatureStatus {
            state: FeatureState::Disabled,
            label: "厂商已停用".into(),
            detail: "当前模型所属厂商已停用".into(),
            settings_target: Some(provider_target.to_owned()),
        };
    }
    match eligibility {
        ModelToolEligibility::NonChatModel => FeatureStatus {
            state: FeatureState::Unsupported,
            label: "非对话模型".into(),
            detail: "当前模型属于非对话模型，不支持对话或工具调用".into(),
            settings_target: Some(provider_target.to_owned()),
        },
        ModelToolEligibility::Unsupported => FeatureStatus {
            state: FeatureState::Unsupported,
            label: "不支持".into(),
            detail: "当前模型不支持工具调用".into(),
            settings_target: Some(provider_target.to_owned()),
        },
        ModelToolEligibility::Supported => FeatureStatus {
            state: FeatureState::Available,
            label: "可用".into(),
            detail: format!("已启用 {allowed_mcp_count} 个 MCP 工具，每次调用需单独批准"),
            settings_target: None,
        },
        ModelToolEligibility::UnknownAttempt => FeatureStatus {
            state: FeatureState::Available,
            label: "可尝试".into(),
            detail: format!("当前模型工具能力未知；已启用 {allowed_mcp_count} 个 MCP 工具，将在对话中直接尝试，每次调用需单独批准"),
            settings_target: None,
        },
    }
}

pub fn begin_send_with_thinking(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
) -> AppResult<PreparedChat> {
    begin_send_with_effective_tools(conn, conversation_id, target, content, thinking, None)
}

pub fn begin_send_with_effective_tools(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
) -> AppResult<PreparedChat> {
    begin_send_with_notes(
        conn,
        conversation_id,
        target,
        content,
        thinking,
        effective_tools_override,
        &[],
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn begin_send_with_options(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    sources: &[AttachedSearchSource],
    model_meta_cache: Option<&ModelMetaCache>,
) -> AppResult<PreparedChat> {
    begin_send_with_notes(
        conn,
        conversation_id,
        target,
        content,
        thinking,
        effective_tools_override,
        sources,
        model_meta_cache,
        None,
    )
}

/// Same as [`begin_send_with_options`], but merges `user_context_notes` (attachment
/// excerpts, project asset references) into the current user turn *before* context
/// budgeting, so notes count against the context budget, are trimmed together with
/// their turn, and never become a separate user message that could survive trimming
/// without the user's actual question.
#[allow(clippy::too_many_arguments)]
pub fn begin_send_with_notes(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    sources: &[AttachedSearchSource],
    model_meta_cache: Option<&ModelMetaCache>,
    user_context_notes: Option<&str>,
) -> AppResult<PreparedChat> {
    begin_send_with_notes_and_clock(
        conn,
        conversation_id,
        target,
        content,
        thinking,
        effective_tools_override,
        sources,
        model_meta_cache,
        user_context_notes,
        &crate::clock::SystemClock,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn begin_send_with_notes_and_clock(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    sources: &[AttachedSearchSource],
    model_meta_cache: Option<&ModelMetaCache>,
    user_context_notes: Option<&str>,
    clock: &dyn crate::clock::Clock,
) -> AppResult<PreparedChat> {
    begin_send_with_notes_clock_and_bindings(
        conn, conversation_id, target, content, thinking, effective_tools_override,
        sources, model_meta_cache, user_context_notes, clock, |_, _| Ok(()),
    )
}

/// Binds references to the new user message before its transaction commits. A
/// failed attachment or edit-target write rolls back both message rows and title.
#[allow(clippy::too_many_arguments)]
pub(crate) fn begin_send_with_notes_clock_and_bindings(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    sources: &[AttachedSearchSource],
    model_meta_cache: Option<&ModelMetaCache>,
    user_context_notes: Option<&str>,
    clock: &dyn crate::clock::Clock,
    bind: impl FnOnce(&Connection, &str) -> AppResult<()>,
) -> AppResult<PreparedChat> {
    if content.trim().is_empty() && user_context_notes.is_none_or(|n| n.trim().is_empty()) {
        return Err(AppError::invalid("message is empty"));
    }
    match model_meta_cache {
        Some(cache) => crate::provider::capabilities::validate_thinking_with_caches(
            conn,
            cache,
            &target.model.id,
            thinking.as_ref(),
        )?,
        None => {
            crate::provider::capabilities::validate_thinking(conn, &target.model.id, thinking.as_ref())?
        }
    }
    let tx = conn.unchecked_transaction()?;
    let conversation = repo::conversation::get(&tx, conversation_id)
        .map_err(|e| not_found_as(e, "conversation not found"))?;
    // B06: Enforce context control plan (pinned over-budget blocks send; excluded items omitted)
    let plan_budget = crate::commands::workspace_b::context_budget_for_model(
        &tx,
        conversation_id,
        &target.model.id,
        model_meta_cache,
    )?;
    let ctx_plan = crate::commands::workspace_b::build_context_plan_with_budget(
        &tx,
        conversation_id,
        plan_budget,
    )?;
    if let Some(reason) = ctx_plan.blocked_reason {
        return Err(AppError::invalid(reason));
    }
    let pinned_set: HashSet<String> = ctx_plan.pinned.iter().cloned().collect();
    let excluded_set: HashSet<String> = ctx_plan.excluded.into_iter().collect();
    let raw_history = repo::message::list(&tx, conversation_id)?;
    // B02: Follow only the currently selected branch variant path along parent_message_id
    let branched_history =
        crate::commands::workspace_b::filter_active_branch_history(&tx, conversation_id, raw_history);
    let active_tail_id: Option<String> = branched_history.last().map(|m| m.id.clone());
    let mut history: Vec<Message> = branched_history
        .into_iter()
        .filter(|m| !excluded_set.contains(&m.id))
        .collect();
    let (system_prompt, context_budget, enabled_tools, proj_rev_id, proj_rev, supports_system_instruction) =
        conversation_context_with_caches(
            &tx,
            &conversation,
            &target.model.id,
            content,
            effective_tools_override,
            model_meta_cache,
        )?;
    let first_exchange = !history.iter().any(|m| m.role == MessageRole::User);

    let user = repo::message::insert_with_sources(
        &tx,
        conversation_id,
        MessageRole::User,
        content,
        MessageStatus::Done,
        None,
        sources,
    )?;
    if let Some(parent_id) = active_tail_id.as_deref() {
        repo::message::set_parent_message_id(&tx, &user.id, parent_id)?;
    }
    let assistant = repo::message::insert(
        &tx,
        conversation_id,
        MessageRole::Assistant,
        "",
        MessageStatus::Streaming,
        Some(&target.model.id),
    )?;
    repo::message::set_parent_message_id(&tx, &assistant.id, &user.id)?;
    if proj_rev_id.is_some() || proj_rev.is_some() {
        repo::message::set_project_instruction_ref(
            &tx,
            &assistant.id,
            proj_rev_id.as_deref(),
            proj_rev,
        )?;
    }
    let _ = crate::local_search::index::upsert_message(&tx, &user.id);
    repo::conversation::touch(&tx, conversation_id)?;
    if first_exchange && is_default_title(&conversation.title) {
        if let Some(title) = auto_title(content) {
            repo::conversation::rename(&tx, conversation_id, &title)?;
        }
    }

    let reasoning_summary = repo::settings::get_runtime_preferences(&tx)?.reasoning_summary_mode;
    let user_message_id = user.id.clone();
    history.push(user);
    let pinned_flags = pinned_flags_for_history(&history, &pinned_set);
    let mut request = build_request(&target.model.remote_id, &history);
    request.system = system_prompt;
    if !ctx_plan.summary_text.trim().is_empty() {
        append_system_note(
            &mut request,
            &format!(
                "[已确认上下文摘要 rev={}]:\n{}",
                ctx_plan.summary_revision,
                ctx_plan.summary_text.trim()
            ),
        );
    }
    // D03: Inject active task checkpoint, edited/supplemented steps, skipped steps, and anti-replay constraints
    if let Some(task_directive) =
        repo::task_progress::build_active_task_runtime_directive(&tx, conversation_id)?
    {
        append_system_note(&mut request, &task_directive);
    }
    if supports_system_instruction {
        let now_snapshot = clock.now();
        append_system_note(&mut request, &crate::clock::format_time_context_note(&now_snapshot));
    }
    request.thinking = thinking;
    request.reasoning_summary = reasoning_summary;
    if let Some(notes) = user_context_notes.map(str::trim).filter(|n| !n.is_empty()) {
        if let Some(last_user) = request
            .messages
            .iter_mut()
            .rev()
            .find(|message| message.role == MessageRole::User)
        {
            if !last_user.content.is_empty() {
                last_user.content.push_str("\n\n");
            }
            last_user.content.push_str(notes);
        }
    }
    trim_context(&mut request, context_budget, &pinned_flags)?;
    bind(&tx, &user_message_id)?;
    tx.commit()?;
    Ok(PreparedChat {
        user_message_id,
        assistant_message_id: assistant.id,
        request,
        enabled_tools,
        conversation_id: conversation_id.to_owned(),
        context_budget_tokens: context_budget,
    })
}

/// Deletes a failed/cancelled assistant message (which must be the latest message of
/// its conversation) and inserts a fresh `streaming` one answering the preceding user
/// message. No user message is duplicated.
pub fn begin_retry(
    conn: &Connection,
    assistant_message_id: &str,
    target: &ChatTarget,
) -> AppResult<PreparedChat> {
    begin_retry_with_thinking(conn, assistant_message_id, target, None)
}

pub fn begin_retry_with_thinking(
    conn: &Connection,
    assistant_message_id: &str,
    target: &ChatTarget,
    thinking: Option<ThinkingSetting>,
) -> AppResult<PreparedChat> {
    begin_retry_with_effective_tools(conn, assistant_message_id, target, thinking, None)
}

pub fn begin_retry_with_effective_tools(
    conn: &Connection,
    assistant_message_id: &str,
    target: &ChatTarget,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
) -> AppResult<PreparedChat> {
    begin_retry_with_caches(
        conn,
        assistant_message_id,
        target,
        thinking,
        effective_tools_override,
        None,
    )
}

pub fn begin_retry_with_caches(
    conn: &Connection,
    assistant_message_id: &str,
    target: &ChatTarget,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    model_meta_cache: Option<&ModelMetaCache>,
) -> AppResult<PreparedChat> {
    begin_retry_with_caches_and_clock(
        conn,
        assistant_message_id,
        target,
        thinking,
        effective_tools_override,
        model_meta_cache,
        &crate::clock::SystemClock,
    )
}

pub fn begin_retry_with_caches_and_clock(
    conn: &Connection,
    assistant_message_id: &str,
    target: &ChatTarget,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    model_meta_cache: Option<&ModelMetaCache>,
    clock: &dyn crate::clock::Clock,
) -> AppResult<PreparedChat> {
    match model_meta_cache {
        Some(cache) => crate::provider::capabilities::validate_thinking_with_caches(
            conn,
            cache,
            &target.model.id,
            thinking.as_ref(),
        )?,
        None => {
            crate::provider::capabilities::validate_thinking(conn, &target.model.id, thinking.as_ref())?
        }
    }
    let tx = conn.unchecked_transaction()?;
    let failed = repo::message::get(&tx, assistant_message_id)
        .map_err(|e| not_found_as(e, "message not found"))?;
    if failed.role != MessageRole::Assistant {
        return Err(AppError::invalid("only assistant messages can be retried"));
    }
    // `pending`/`streaming` replies are retryable only while no live stream task owns them
    // in this process (a previous process can be killed mid-stream and leave the row).
    if matches!(
        failed.status,
        MessageStatus::Pending | MessageStatus::Streaming
    ) && is_stream_active(&failed.id)
    {
        return Err(AppError::invalid(
            "this reply is still being generated and cannot be retried yet",
        ));
    }
    if !matches!(
        failed.status,
        MessageStatus::Error
            | MessageStatus::Cancelled
            | MessageStatus::Pending
            | MessageStatus::Streaming
    ) {
        return Err(AppError::invalid(
            "only failed or cancelled replies can be retried",
        ));
    }
    if failed.tool_calls.iter().any(|call| {
        call.side_effect_committed
            || matches!(
                call.status,
                ToolCallStatus::AwaitingApproval | ToolCallStatus::Running
            )
    }) {
        return Err(AppError::invalid(
            "this reply contains a committed or uncertain tool operation; it cannot be replayed automatically",
        ));
    }
    let mut history = repo::message::list(&tx, &failed.conversation_id)?;
    let pos = history
        .iter()
        .position(|m| m.id == failed.id)
        .ok_or_else(|| AppError::not_found("message not found"))?;
    if pos + 1 != history.len() {
        return Err(AppError::invalid("only the latest reply can be retried"));
    }
    history.truncate(pos);
    let plan_budget = crate::commands::workspace_b::context_budget_for_model(
        &tx,
        &failed.conversation_id,
        &target.model.id,
        model_meta_cache,
    )?;
    let ctx_plan = crate::commands::workspace_b::build_context_plan_with_budget(
        &tx,
        &failed.conversation_id,
        plan_budget,
    )?;
    if let Some(reason) = ctx_plan.blocked_reason {
        return Err(AppError::invalid(reason));
    }
    let pinned_set: HashSet<String> = ctx_plan.pinned.iter().cloned().collect();
    let excluded_set: HashSet<String> = ctx_plan.excluded.into_iter().collect();
    let history = crate::commands::workspace_b::filter_active_branch_history(
        &tx,
        &failed.conversation_id,
        history,
    )
    .into_iter()
    .filter(|m| !excluded_set.contains(&m.id))
    .collect::<Vec<_>>();
    let conversation = repo::conversation::get(&tx, &failed.conversation_id)?;
    let user = history
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::User)
        .ok_or_else(|| AppError::invalid("no user message to answer"))?;
    let user_message_id = user.id.clone();
    let (system_prompt, context_budget, enabled_tools, proj_rev_id, proj_rev, supports_system_instruction) =
        conversation_context_with_caches(
            &tx,
            &conversation,
            &target.model.id,
            &user.content,
            effective_tools_override,
            model_meta_cache,
        )?;
    let reasoning_summary = repo::settings::get_runtime_preferences(&tx)?.reasoning_summary_mode;
    let pinned_flags = pinned_flags_for_history(&history, &pinned_set);
    let mut request = build_request(&target.model.remote_id, &history);
    request.system = system_prompt;
    if !ctx_plan.summary_text.trim().is_empty() {
        append_system_note(
            &mut request,
            &format!(
                "[已确认上下文摘要 rev={}]:\n{}",
                ctx_plan.summary_revision,
                ctx_plan.summary_text.trim()
            ),
        );
    }
    // D03: Inject active task checkpoint, edited/supplemented steps, skipped steps, and anti-replay constraints
    if let Some(task_directive) =
        repo::task_progress::build_active_task_runtime_directive(&tx, &failed.conversation_id)?
    {
        append_system_note(&mut request, &task_directive);
    }
    if supports_system_instruction {
        let now_snapshot = clock.now();
        append_system_note(&mut request, &crate::clock::format_time_context_note(&now_snapshot));
    }
    request.thinking = thinking;
    request.reasoning_summary = reasoning_summary;
    trim_context(&mut request, context_budget, &pinned_flags)?;

    repo::message::delete(&tx, &failed.id)?;
    let _ = crate::local_search::index::delete_message(&tx, &failed.id);
    let assistant = repo::message::insert(
        &tx,
        &failed.conversation_id,
        MessageRole::Assistant,
        "",
        MessageStatus::Streaming,
        Some(&target.model.id),
    )?;
    repo::message::set_parent_message_id(&tx, &assistant.id, &user_message_id)?;
    if proj_rev_id.is_some() || proj_rev.is_some() {
        repo::message::set_project_instruction_ref(
            &tx,
            &assistant.id,
            proj_rev_id.as_deref(),
            proj_rev,
        )?;
    }
    repo::conversation::touch(&tx, &failed.conversation_id)?;
    tx.commit()?;

    Ok(PreparedChat {
        user_message_id,
        assistant_message_id: assistant.id,
        request,
        enabled_tools,
        conversation_id: failed.conversation_id,
        context_budget_tokens: context_budget,
    })
}

/// Ensures no message in `history` currently owns an active stream task and no
/// staged research run is actively executing for `conversation_id`.
fn ensure_conversation_idle(
    conn: &Connection,
    conversation_id: &str,
    history: &[Message],
) -> AppResult<()> {
    if history.iter().any(|m| is_stream_active(&m.id)) {
        return Err(AppError::invalid(
            "当前会话正在生成回复，请先停止生成后再回退或编辑",
        ));
    }
    if repo::task_progress::has_running_research_run(conn, conversation_id)? {
        return Err(AppError::invalid(
            "当前会话正在执行专题研究，请先停止后再回退或编辑",
        ));
    }
    Ok(())
}

/// Atomically truncates `deleted` messages and their conversation-scoped ephemeral
/// state (tasks, pending memory proposals, pending artifact proposals, search index).
/// Artifacts and immutable versions are intentionally preserved (their `message_id`
/// becomes `NULL` via FK `ON DELETE SET NULL`).
fn truncate_conversation_tail_tx(
    tx: &Connection,
    conversation_id: &str,
    deleted: &[Message],
) -> AppResult<(Vec<String>, u32)> {
    if deleted.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let deleted_ids: Vec<String> = deleted.iter().map(|m| m.id.clone()).collect();
    let earliest_created_at = deleted.iter().map(|m| m.created_at).min().unwrap_or(0);
    repo::task_progress::delete_for_assistant_messages(tx, conversation_id, &deleted_ids)?;
    repo::memory::delete_pending_proposals_for_messages(tx, conversation_id, &deleted_ids)?;
    let cancelled_proposals =
        repo::artifact::cancel_pending_proposals_since(tx, conversation_id, earliest_created_at)?;
    repo::message::delete_many(tx, &deleted_ids)?;
    for id in &deleted_ids {
        let _ = crate::local_search::index::delete_message(tx, id);
    }
    Ok((deleted_ids, cancelled_proposals))
}

/// Rewinds `conversation_id` to right before `user_message_id`: deletes that user
/// message and all subsequent messages in a single transaction, preserves artifacts
/// and immutable versions, keeps `user_message_id`'s attachments intact for composer
/// restoration, purges orphan blobs from strictly later deleted turns, and returns
/// the payload to restore into the composer.
pub fn rollback_to_user_message(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    user_message_id: &str,
) -> AppResult<ChatRollbackResult> {
    let tx = conn.unchecked_transaction()?;
    repo::conversation::get(&tx, conversation_id)
        .map_err(|e| not_found_as(e, "conversation not found"))?;
    let history = repo::message::list(&tx, conversation_id)?;
    ensure_conversation_idle(&tx, conversation_id, &history)?;
    let pos = history
        .iter()
        .position(|m| m.id == user_message_id)
        .ok_or_else(|| AppError::not_found("message not found"))?;
    let target = &history[pos];
    if target.role != MessageRole::User {
        return Err(AppError::invalid("只能对用户消息执行回退"));
    }

    let restored_content = target.content.clone();
    let restored_sources = target.sources.clone();
    let target_attachments = target.attachments.clone();
    let raw_edit_target = repo::message::get_edit_target_json(&tx, &target.id)?;

    let target_asset_ids: HashSet<String> = target_attachments
        .iter()
        .map(|a| a.asset_id.clone())
        .collect();
    let later_ids: Vec<String> = history[(pos + 1)..].iter().map(|m| m.id.clone()).collect();
    let dropped_only_asset_ids: Vec<String> = repo::asset::asset_ids_for_messages(&tx, &later_ids)?
        .into_iter()
        .filter(|id| !target_asset_ids.contains(id))
        .collect();

    let (removed_message_ids, cancelled_proposal_count) =
        truncate_conversation_tail_tx(&tx, conversation_id, &history[pos..])?;
    repo::conversation::touch(&tx, conversation_id)?;
    tx.commit()?;

    // Recompute ref counts for the rolled-back user message's attachments without
    // unlinking their blobs so the user can immediately resend them from the composer.
    let mut restored_attachments = Vec::new();
    for att in target_attachments {
        let _ = repo::asset::recompute_ref_count(conn, &att.asset_id);
        if let Ok(asset) =
            repo::asset::validate_conversation_asset_access(conn, conversation_id, &att.asset_id)
        {
            restored_attachments.push(RestoredMessageAttachment {
                asset,
                slice: att.slice,
                selected_for_send: att.selected_for_send,
            });
        }
    }

    if !dropped_only_asset_ids.is_empty() {
        let _ = repo::asset::purge_assets_by_ids(conn, data_dir, &dropped_only_asset_ids);
    }

    let restored_edit_target = raw_edit_target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| serde_json::from_str::<ArtifactEditTargetRef>(raw).ok())
        .filter(|target_ref| {
            target_ref.conversation_id == conversation_id
                && repo::artifact::read_scoped(
                    conn,
                    data_dir,
                    conversation_id,
                    &target_ref.artifact_id,
                    None,
                )
                .map(|doc| doc.version_id == target_ref.version_id)
                .unwrap_or(false)
        });

    Ok(ChatRollbackResult {
        conversation_id: conversation_id.to_owned(),
        removed_message_ids,
        restored_content,
        restored_sources,
        restored_attachments,
        restored_edit_target,
        cancelled_proposal_count,
    })
}

/// Resolves a stored targeted-edit reference on `user_message_id` for edit & resend.
/// Returns `(Some((target, note)), false)` when the target is still fresh and usable,
/// `(None, true)` when a stored target exists but has become stale (caller should
/// clear `edit_target_json` instead of blocking the edit), or `(None, false)` when
/// no target was stored.
pub fn resolve_stored_edit_target_note_for_user(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    user_message_id: &str,
    enabled_tools: &[String],
) -> AppResult<(Option<(ArtifactEditTargetRef, String)>, bool)> {
    let msg = repo::message::get(conn, user_message_id)
        .map_err(|e| not_found_as(e, "message not found"))?;
    if msg.conversation_id != conversation_id {
        return Err(AppError::not_found("message not found"));
    }
    if msg.role != MessageRole::User {
        return Err(AppError::invalid("只能编辑用户消息"));
    }
    let Some(raw) = repo::message::get_edit_target_json(conn, &msg.id)? else {
        return Ok((None, false));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok((None, false));
    }
    let Ok(target) = serde_json::from_str::<ArtifactEditTargetRef>(trimmed) else {
        return Ok((None, true));
    };
    match resolve_edit_target_note(conn, data_dir, conversation_id, &target, enabled_tools) {
        Ok(note) => Ok((Some((target, note)), false)),
        Err(_) => Ok((None, true)),
    }
}

/// Updates `user_message_id` in place, truncates all subsequent messages in the same
/// SQLite transaction, preserves artifacts and `user_message_id`'s attachments/sources,
/// and inserts a fresh `streaming` assistant message answering the revised prompt.
/// Every validation (content, thinking, idle conversation, system-instruction gate,
/// context budget) runs before any row is mutated so failures leave the DB untouched.
#[allow(clippy::too_many_arguments)]
pub fn begin_edit_resend_with_notes_and_clock(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    user_message_id: &str,
    target: &ChatTarget,
    content: &str,
    thinking: Option<ThinkingSetting>,
    effective_tools_override: Option<&[String]>,
    model_meta_cache: Option<&ModelMetaCache>,
    user_context_notes: Option<&str>,
    clear_stale_edit_target: bool,
    clock: &dyn crate::clock::Clock,
) -> AppResult<PreparedChat> {
    if content.trim().is_empty() && user_context_notes.is_none_or(|n| n.trim().is_empty()) {
        return Err(AppError::invalid("message is empty"));
    }
    match model_meta_cache {
        Some(cache) => crate::provider::capabilities::validate_thinking_with_caches(
            conn,
            cache,
            &target.model.id,
            thinking.as_ref(),
        )?,
        None => {
            crate::provider::capabilities::validate_thinking(conn, &target.model.id, thinking.as_ref())?
        }
    }

    let tx = conn.unchecked_transaction()?;
    let conversation = repo::conversation::get(&tx, conversation_id)
        .map_err(|e| not_found_as(e, "conversation not found"))?;
    // B06: Enforce context control plan (pinned over-budget blocks send; excluded items omitted)
    let plan_budget = crate::commands::workspace_b::context_budget_for_model(
        &tx,
        conversation_id,
        &target.model.id,
        model_meta_cache,
    )?;
    let ctx_plan = crate::commands::workspace_b::build_context_plan_with_budget(
        &tx,
        conversation_id,
        plan_budget,
    )?;
    if let Some(reason) = ctx_plan.blocked_reason {
        return Err(AppError::invalid(reason));
    }
    let pinned_set: HashSet<String> = ctx_plan.pinned.iter().cloned().collect();
    let excluded_set: HashSet<String> = ctx_plan.excluded.into_iter().collect();
    let raw_history = repo::message::list(&tx, conversation_id)?;
    // B02: Follow only the currently selected branch variant path along parent_message_id
    let branched_history =
        crate::commands::workspace_b::filter_active_branch_history(&tx, conversation_id, raw_history);
    let mut history: Vec<Message> = branched_history
        .into_iter()
        .filter(|m| !excluded_set.contains(&m.id))
        .collect();
    ensure_conversation_idle(&tx, conversation_id, &history)?;
    let pos = history
        .iter()
        .position(|m| m.id == user_message_id)
        .ok_or_else(|| AppError::not_found("message not found"))?;
    if history[pos].role != MessageRole::User {
        return Err(AppError::invalid("只能编辑用户消息"));
    }

    let later_messages: Vec<Message> = history[(pos + 1)..].to_vec();
    let later_ids: Vec<String> = later_messages.iter().map(|m| m.id.clone()).collect();
    let dropped_asset_ids = repo::asset::asset_ids_for_messages(&tx, &later_ids)?;

    history.truncate(pos + 1);
    history[pos].content = content.to_owned();
    let user_created_at = history[pos].created_at;

    let (
        system_prompt,
        context_budget,
        enabled_tools,
        proj_rev_id,
        proj_rev,
        supports_system_instruction,
    ) = conversation_context_with_caches(
        &tx,
        &conversation,
        &target.model.id,
        content,
        effective_tools_override,
        model_meta_cache,
    )?;

    let reasoning_summary = repo::settings::get_runtime_preferences(&tx)?.reasoning_summary_mode;
    let pinned_flags = pinned_flags_for_history(&history, &pinned_set);
    let mut request = build_request(&target.model.remote_id, &history);
    request.system = system_prompt;
    if !ctx_plan.summary_text.trim().is_empty() {
        append_system_note(
            &mut request,
            &format!(
                "[已确认上下文摘要 rev={}]:\n{}",
                ctx_plan.summary_revision,
                ctx_plan.summary_text.trim()
            ),
        );
    }
    // D03: Inject active task checkpoint, edited/supplemented steps, skipped steps, and anti-replay constraints
    if let Some(task_directive) =
        repo::task_progress::build_active_task_runtime_directive(&tx, conversation_id)?
    {
        append_system_note(&mut request, &task_directive);
    }
    if supports_system_instruction {
        let now_snapshot = clock.now();
        append_system_note(
            &mut request,
            &crate::clock::format_time_context_note(&now_snapshot),
        );
    }
    request.thinking = thinking;
    request.reasoning_summary = reasoning_summary;
    if let Some(notes) = user_context_notes.map(str::trim).filter(|n| !n.is_empty()) {
        if let Some(last_user) = request
            .messages
            .iter_mut()
            .rev()
            .find(|message| message.role == MessageRole::User)
        {
            if !last_user.content.is_empty() {
                last_user.content.push_str("\n\n");
            }
            last_user.content.push_str(notes);
        }
    }
    trim_context(&mut request, context_budget, &pinned_flags)?;

    // All validations passed; now mutate DB atomically.
    truncate_conversation_tail_tx(&tx, conversation_id, &later_messages)?;
    repo::message::update_content(&tx, user_message_id, content, MessageStatus::Done)?;
    if clear_stale_edit_target {
        repo::message::set_edit_target_json(&tx, user_message_id, None)?;
    }
    let _ = crate::local_search::index::upsert_message(&tx, user_message_id);
    repo::smart::ensure_user_eligible(&tx, conversation_id, user_message_id)?;

    let assistant = repo::message::insert_at_min_ts(
        &tx,
        conversation_id,
        MessageRole::Assistant,
        "",
        MessageStatus::Streaming,
        Some(&target.model.id),
        user_created_at,
    )?;
    repo::message::set_parent_message_id(&tx, &assistant.id, &user_message_id)?;
    if proj_rev_id.is_some() || proj_rev.is_some() {
        repo::message::set_project_instruction_ref(
            &tx,
            &assistant.id,
            proj_rev_id.as_deref(),
            proj_rev,
        )?;
    }
    if pos == 0 && is_default_title(&conversation.title) {
        if let Some(title) = auto_title(content) {
            repo::conversation::rename(&tx, conversation_id, &title)?;
        }
    }
    repo::conversation::touch(&tx, conversation_id)?;
    tx.commit()?;

    if !dropped_asset_ids.is_empty() {
        let _ = repo::asset::purge_assets_by_ids(conn, data_dir, &dropped_asset_ids);
    }

    Ok(PreparedChat {
        user_message_id: user_message_id.to_owned(),
        assistant_message_id: assistant.id,
        request,
        enabled_tools,
        conversation_id: conversation_id.to_owned(),
        context_budget_tokens: context_budget,
    })
}

/// Builds the provider request from chronological history. Keeps user messages and
/// completed (`done`, non-empty) assistant replies; skips failed/cancelled/in-progress
/// replies and other roles.
const OUTPUT_FORMATTING_SKILL: &str = include_str!("../skills/output-formatting-v1.md");

fn select_research_skills(user_query: &str) -> Vec<&'static str> {
    let q = user_query.to_lowercase();
    let mut skills = vec![include_str!("../skills/web-search-v1.md")];
    let is_compare = q.contains("对比") || q.contains("比较") || q.contains("分歧") || q.contains("vs") || q.contains("compare");
    let is_business = q.contains("经营") || q.contains("营收") || q.contains("利润") || q.contains("财务") || q.contains("ebitda") || q.contains("kpi");
    let is_report = q.contains("报告") || q.contains("研究") || q.contains("复盘") || q.contains("综述") || q.contains("report") || q.contains("research");
    if is_compare {
        skills.push(include_str!("../skills/research-compare-v1.md"));
    }
    if is_business {
        skills.push(include_str!("../skills/research-business-v1.md"));
    }
    if is_report {
        skills.push(include_str!("../skills/research-report-v1.md"));
    }
    if !is_compare && !is_business && !is_report {
        skills.push(include_str!("../skills/research-qa-v1.md"));
    }
    skills
}

/// Names of the instruction layers that currently contribute text, mirroring
/// `projects::prompt::compose_user_instructions` semantics exactly:
/// - `Empty`: no layer (suppresses global, project and conversation instructions)
/// - `Replace`: only the conversation override (global and project are suppressed)
/// - `Inherit`: global + project (blank parts omitted; the conversation override is ignored)
/// - `Append`: global + project + conversation override (blank parts omitted)
///
/// Used by the system-instruction gate error message so the user can see exactly what is
/// blocking the send and which layer(s) to clear. Kept in sync with the frontend helper
/// `src/features/chat/chat-state.ts::activeInstructionScopes`.
fn active_instruction_layer_labels(
    global_instructions: &str,
    project_instruction: Option<&crate::projects::prompt::ProjectInstructionRef>,
    project_name: Option<&str>,
    conversation_mode: crate::contract::SystemPromptMode,
    conversation_override: Option<&str>,
) -> Vec<String> {
    let non_blank = |value: Option<&str>| value.is_some_and(|text| !text.trim().is_empty());
    let global = non_blank(Some(global_instructions));
    let project = project_instruction.is_some_and(|p| non_blank(Some(p.content.as_str())));
    let conversation_override = non_blank(conversation_override);
    let project_label = match project_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("项目「{name}」指令"),
        None => "项目指令".to_owned(),
    };
    let mut layers = Vec::new();
    match conversation_mode {
        crate::contract::SystemPromptMode::Empty => {}
        crate::contract::SystemPromptMode::Replace => {
            if conversation_override {
                layers.push("会话指令".to_owned());
            }
        }
        crate::contract::SystemPromptMode::Inherit => {
            if global {
                layers.push("全局指令".to_owned());
            }
            if project {
                layers.push(project_label);
            }
        }
        crate::contract::SystemPromptMode::Append => {
            if global {
                layers.push("全局指令".to_owned());
            }
            if project {
                layers.push(project_label);
            }
            if conversation_override {
                layers.push("会话指令".to_owned());
            }
        }
    }
    layers
}

fn conversation_context_with_caches(
    conn: &Connection,
    conversation: &crate::contract::Conversation,
    model_id: &str,
    user_query: &str,
    effective_tools_override: Option<&[String]>,
    model_meta_cache: Option<&ModelMetaCache>,
) -> AppResult<(Option<String>, u32, Vec<String>, Option<String>, Option<u32>, bool)> {
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    let project_instruction = match conversation.project_id.as_deref() {
        Some(project_id) => {
            let revisions = crate::projects::repo::list_instruction_revisions(conn, project_id)?;
            revisions
                .into_iter()
                .max_by_key(|rev| rev.revision)
                .map(|rev| crate::projects::prompt::ProjectInstructionRef {
                    revision_id: rev.id,
                    revision: rev.revision,
                    content: rev.content,
                })
        }
        None => None,
    };
    let composed = crate::projects::prompt::compose_user_instructions(
        &prefs.global_instructions,
        project_instruction.as_ref(),
        conversation.system_prompt_mode,
        conversation.system_prompt_override.as_deref(),
    );
    let capabilities = match model_meta_cache {
        Some(cache) => {
            crate::provider::capabilities::for_model_with_caches(conn, cache, model_id)?
        }
        None => crate::provider::capabilities::for_model(conn, model_id)?,
    };
    if composed.text.is_some() && capabilities.system_instruction != CapabilityState::Supported {
        // Explain the restriction in user-facing Chinese: which capability state blocks the send,
        // which instruction layers are currently in effect (so the user knows what to clear), and
        // how to recover. The gate itself is intentional (specs/archive/009-model-agent-compatibility):
        // instructions are never silently merged into the user message.
        let project_name = conversation
            .project_id
            .as_deref()
            .and_then(|project_id| crate::projects::repo::get_project(conn, project_id).ok())
            .map(|project| project.name);
        let layers = active_instruction_layer_labels(
            &prefs.global_instructions,
            project_instruction.as_ref(),
            project_name.as_deref(),
            conversation.system_prompt_mode,
            conversation.system_prompt_override.as_deref(),
        );
        let capability_phrase = if capabilities.system_instruction == CapabilityState::Unsupported {
            "当前模型不支持系统指令"
        } else {
            "当前模型的系统指令能力尚未验证"
        };
        let layers_phrase = if layers.is_empty() {
            "当前生效的指令".to_owned()
        } else {
            format!("当前生效的指令（{}）", layers.join("、"))
        };
        return Err(AppError::invalid(format!(
            "{capability_phrase}，无法发送{layers_phrase}。请在侧栏会话菜单的「会话指令」中把指令模式设为「不使用指令」，或清除对应的全局/项目指令，或换用已验证支持系统指令的模型。"
        )));
    }
    let context_budget = conversation
        .context_budget_tokens
        .or(capabilities.max_input_tokens)
        .or(capabilities.context_tokens)
        .unwrap_or(DEFAULT_CONTEXT_BUDGET_TOKENS);
    // Only attach built-in skill instructions when the corresponding tools are ACTUALLY
    // enabled for this exact turn (global switch ∩ model capability ∩ user allowlist ∩ registry).
    let mut enabled_tools = match effective_tools_override {
        Some(tools) => tools.to_vec(),
        None => {
            if prefs.tools_enabled && capabilities.tool_calling == CapabilityState::Supported {
                prefs.allowed_tools
            } else {
                Vec::new()
            }
        }
    };
    let mut tool_skills: Vec<&str> = Vec::new();
    if capabilities.system_instruction == CapabilityState::Supported {
        tool_skills.push(OUTPUT_FORMATTING_SKILL);
    }
    if enabled_tools
        .iter()
        .any(|tool| tool.starts_with("artifact."))
    {
        tool_skills.push(crate::tools::artifact::guide_index());
    }
    if enabled_tools.iter().any(|tool| tool == "web.search") {
        tool_skills.extend(select_research_skills(user_query));
    }
    if enabled_tools
        .iter()
        .any(|tool| tool == "web.fetch" || tool == "web.browse")
    {
        tool_skills.push(include_str!("../skills/web-fetch-v1.md"));
    }
    if enabled_tools.iter().any(|tool| tool == "python.exec") {
        tool_skills.push(include_str!("../skills/python-compute-v1.md"));
    }
    if enabled_tools
        .iter()
        .any(|tool| tool == "task.plan" || tool == "task.update")
    {
        tool_skills.push(include_str!("../skills/task-progress-v1.md"));
    }
    if enabled_tools
        .iter()
        .any(|tool| tool == "conversation.search" || tool == "conversation.read")
    {
        tool_skills.push(include_str!("../skills/conversation-search-v1.md"));
    }
    let supports_system = capabilities.system_instruction == CapabilityState::Supported;
    // Style preferences use non-blocking soft degradation: only inject when the model
    // supports system instructions, while still respecting Replace/Empty session modes.
    let user_text = if supports_system {
        let project_style_override = conversation
            .project_id
            .as_deref()
            .and_then(|project_id| crate::projects::repo::get_project(conn, project_id).ok())
            .and_then(|project| project.style_override);
        let resolved_style = crate::style::resolve_effective_style(
            conn,
            &prefs.style_profile,
            project_style_override.as_ref(),
        );
        let style_block =
            crate::style::render_style_instructions(&resolved_style.config, resolved_style.scope);
        let (global_style, project_style) = match resolved_style.scope {
            crate::style::StyleScope::Global => (style_block.as_deref(), None),
            crate::style::StyleScope::Project => (None, style_block.as_deref()),
        };
        crate::projects::prompt::compose_user_instructions_with_style(
            global_style,
            &prefs.global_instructions,
            project_style,
            project_instruction.as_ref(),
            conversation.system_prompt_mode,
            conversation.system_prompt_override.as_deref(),
        )
        .text
    } else {
        composed.text
    };
    let mut prompt = crate::projects::prompt::attach_builtin_rules(user_text, &tool_skills);
    enabled_tools.retain(|name| name != "memory.propose");
    if supports_system && repo::smart::injection_allowed(conn, &conversation.id) {
        if let Ok(memories) = repo::memory::list(conn) {
            if let Some(mem_block) = repo::smart::prompt(memories, user_query, &enabled_tools) {
                prompt = Some(match prompt {
                    Some(existing) if !existing.trim().is_empty() => format!("{existing}\n\n{mem_block}"),
                    _ => mem_block,
                });
            }
        }
    }
    Ok((
        prompt,
        context_budget,
        enabled_tools,
        composed.project_instruction_revision_id,
        composed.project_instruction_revision,
        supports_system,
    ))
}

/// Builds a compact structured metadata reference for the artifact currently focused
/// in the conversation workspace. Returns `None` when no `artifact.*` tool is active
/// or when the referenced artifact does not belong to `conversation_id`.
pub fn append_active_artifact_context(
    conn: &Connection,
    request: &mut ChatRequest,
    conversation_id: &str,
    active_artifact: Option<&crate::contract::ActiveArtifactContext>,
    enabled_tools: &[String],
) {
    let Some(ctx) = active_artifact else {
        return;
    };
    if !enabled_tools.iter().any(|tool| tool.starts_with("artifact.")) {
        return;
    }
    let row: Option<(String, String, String, String, String)> = conn
        .query_row(
            "SELECT id, conversation_id, type, title, current_version_id
             FROM artifacts WHERE id = ?1",
            [&ctx.artifact_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok();
    let Some((id, art_conv, art_type, title, current_version_id)) = row else {
        return;
    };
    if art_conv != conversation_id {
        return;
    }
    let version_number: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM artifact_versions WHERE artifact_id = ?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap_or(1);
    let viewing_historical = ctx
        .displayed_version_id
        .as_deref()
        .is_some_and(|v| v != current_version_id);
    let payload = serde_json::json!({
        "artifactId": id,
        "title": title,
        "type": art_type,
        "currentVersionId": current_version_id,
        "versionNumber": version_number,
        "displayedVersionId": ctx.displayed_version_id,
        "viewingHistorical": viewing_historical,
    });
    let note = format!(
        "Active workspace artifact reference (metadata only; call artifact.read before updating and do not mention internal IDs in prose):\n{payload}"
    );
    request.system = Some(match request.system.take() {
        Some(existing) if !existing.is_empty() => format!("{existing}\n\n{note}"),
        _ => note,
    });
}

/// Marks assistant replies left `pending`/`streaming` by a previous process (crash,
/// force-quit, power loss) as `cancelled` so the UI offers a retry instead of showing a
/// message that claims to be streaming forever. Returns the number of repaired rows.
pub fn recover_interrupted_messages(conn: &Connection) -> AppResult<usize> {
    let updated = conn.execute(
        "UPDATE messages SET status = ?1
         WHERE role = 'assistant' AND status IN ('pending', 'streaming')",
        rusqlite::params![MessageStatus::Cancelled.as_str()],
    )?;
    Ok(updated)
}

/// Appends a per-request system note (metadata only; never persisted with the message).
pub fn append_system_note(request: &mut ChatRequest, note: &str) {
    if note.trim().is_empty() {
        return;
    }
    request.system = Some(match request.system.take() {
        Some(existing) if !existing.is_empty() => format!("{existing}\n\n{note}"),
        _ => note.to_owned(),
    });
}

/// Validates the "让 AI 修改" target selected by the user for the next message and returns
/// the system note that tells the model which exact fragment to edit. Fails *before* any
/// message rows are written so a stale target never leaves a dangling user/assistant pair.
pub fn resolve_edit_target_note(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    target: &crate::contract::ArtifactEditTargetRef,
    enabled_tools: &[String],
) -> AppResult<String> {
    if target.conversation_id != conversation_id {
        return Err(AppError::invalid("修改目标不属于当前会话，请重新选择要修改的内容"));
    }
    if !enabled_tools.iter().any(|tool| tool.starts_with("artifact.")) {
        return Err(AppError::invalid(
            "当前模型未启用 Artifact 工具，无法执行局部修改；请开启 Artifact 或换用支持工具调用的模型",
        ));
    }
    let current = repo::artifact::read_scoped(conn, data_dir, conversation_id, &target.artifact_id, None)
        .map_err(|_| AppError::invalid("要修改的作品已不存在，请重新选择"))?;
    if current.version_id != target.version_id {
        return Err(AppError::invalid("作品已更新到新版本，请重新选择要修改的内容"));
    }
    let located = repo::artifact::locate_target_contract(
        conn,
        data_dir,
        conversation_id,
        &target.artifact_id,
        &target.version_id,
        &target.target,
    )
    .map_err(|_| AppError::invalid("未能定位到所选的修改内容，请重新选择"))?;
    if located.original_hash != target.original_hash {
        return Err(AppError::invalid("所选内容已发生变化，请重新选择要修改的位置"));
    }
    const MAX_FRAGMENT_CHARS: usize = 6_000;
    let fragment: String = located.original_fragment.chars().take(MAX_FRAGMENT_CHARS).collect();
    let truncated = fragment.chars().count() < located.original_fragment.chars().count();
    // Only non-null fields may appear in the note: the model copies this object verbatim into
    // `artifact.update.target`, and the tool schema (plus `UpdateArgs`, deny_unknown_fields)
    // rejects `null` for string/integer fields. `contract.rs` serialization is left untouched;
    // filtering happens here, in the model-facing note only.
    let target_json = serde_json::to_value(&target.target).unwrap_or(Value::Null);
    let mut clean_target = target_json.as_object().cloned().unwrap_or_default();
    clean_target.retain(|_, value| !value.is_null());
    let metadata = serde_json::json!({
        "artifactId": &target.artifact_id,
        "title": &current.title,
        "versionId": &current.version_id,
        "target": Value::Object(clean_target),
        "originalHash": &located.original_hash,
    });
    let note = format!(
        "Targeted edit target selected by the user for THIS message (only this fragment should change; do not mention internal IDs in prose):\n{metadata}\n\nOriginal fragment (verbatim{truncated_note}):\n<<<FRAGMENT\n{fragment}\nFRAGMENT>>>\n\nApply the user's instruction to this fragment only: call artifact.read first, then call artifact.update with artifactId, baseVersionId (the versionId above), the same target object (copy it as-is — it contains only the fields that apply), content set to the replacement fragment, and changeSummary. Do not add originalHash (or any other extra field) to the tool arguments, and do not modify any other artifact. Keep the rest of the document byte-for-byte unchanged. Do not claim the edit happened unless the tool returned success; if the fragment no longer matches or cannot be edited safely, explain the conflict instead of guessing.",
        truncated_note = if truncated { ", truncated" } else { "" },
    );
    Ok(note)
}

/// Re-resolves the targeted-edit context persisted on the user message that precedes a
/// retryable assistant reply (`messages.edit_target_json`, migration 0015).
///
/// Returns `Ok(None)` when the reply is not in a retryable shape (not an assistant reply,
/// not failed/cancelled, not the latest message) or when the preceding user message carries
/// no targeted edit — `begin_retry_with_caches` stays responsible for reporting those
/// validation errors. When a stored target exists but no longer resolves (artifact moved to
/// a new version, fragment changed, artifact tools disabled), the error is returned here
/// **before** any rows are deleted, so the failed reply is preserved and the user can pick
/// the fragment again.
pub fn resolve_stored_edit_target_note(
    conn: &Connection,
    data_dir: &std::path::Path,
    assistant_message_id: &str,
    enabled_tools: &[String],
) -> AppResult<Option<(crate::contract::ArtifactEditTargetRef, String)>> {
    let failed = repo::message::get(conn, assistant_message_id)?;
    if failed.role != MessageRole::Assistant
        || !matches!(
            failed.status,
            MessageStatus::Error
                | MessageStatus::Cancelled
                | MessageStatus::Pending
                | MessageStatus::Streaming
        )
    {
        return Ok(None);
    }
    let history = repo::message::list(conn, &failed.conversation_id)?;
    let Some(pos) = history.iter().position(|m| m.id == failed.id) else {
        return Ok(None);
    };
    if pos + 1 != history.len() {
        return Ok(None);
    }
    let Some(user) = history[..pos]
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::User)
    else {
        return Ok(None);
    };
    let Some(raw) = repo::message::get_edit_target_json(conn, &user.id)? else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let target: crate::contract::ArtifactEditTargetRef = serde_json::from_str(trimmed)
        .map_err(|_| AppError::invalid("无法恢复上次的局部修改目标，请重新选择要修改的内容"))?;
    let note = resolve_edit_target_note(conn, data_dir, &failed.conversation_id, &target, enabled_tools)?;
    Ok(Some((target, note)))
}

/// Maps `ctx_plan.pinned` message IDs onto the filtered `build_request` message positions.
fn pinned_flags_for_history(history: &[Message], pinned: &HashSet<String>) -> Vec<bool> {
    history
        .iter()
        .filter(|m| match m.role {
            MessageRole::User => true,
            MessageRole::Assistant => m.status == MessageStatus::Done && !m.content.is_empty(),
            MessageRole::System | MessageRole::Tool => false,
        })
        .map(|m| pinned.contains(&m.id))
        .collect()
}

/// Estimates input tokens conservatively, then drops only complete oldest user turns while
/// ALWAYS retaining pinned turns (B06) and the mandatory current turn. When pinned turns plus
/// the current turn exceed the budget, the enclosing transaction is rolled back with an error.
fn trim_context(
    request: &mut ChatRequest,
    context_budget: u32,
    pinned_flags: &[bool],
) -> AppResult<()> {
    let reasoning_reserve = match request.thinking.as_ref() {
        Some(ThinkingSetting::Budget { tokens }) => *tokens,
        Some(_) => REASONING_TOKEN_RESERVE,
        None => 0,
    };
    let input_budget = context_budget.saturating_sub(OUTPUT_TOKEN_RESERVE + reasoning_reserve);
    let system_cost = request
        .system
        .as_deref()
        .map(estimate_tokens)
        .unwrap_or_default();
    if system_cost >= input_budget {
        return Err(AppError::invalid(
            "system instructions exceed the conservative context budget; shorten them or raise the assistant budget",
        ));
    }

    let mut turns: Vec<(Vec<ChatMessage>, bool)> = Vec::new();
    for (idx, message) in request.messages.drain(..).enumerate() {
        let is_pinned = pinned_flags.get(idx).copied().unwrap_or(false);
        if message.role == MessageRole::User || turns.is_empty() {
            turns.push((vec![message], is_pinned));
        } else if let Some(turn) = turns.last_mut() {
            turn.0.push(message);
            turn.1 = turn.1 || is_pinned;
        }
    }
    if turns.is_empty() {
        return Ok(());
    }
    let costs: Vec<u32> = turns
        .iter()
        .map(|(turn, _)| turn.iter().map(estimate_message_tokens).sum::<u32>())
        .collect();
    let last_idx = turns.len() - 1;
    let mut keep = vec![false; turns.len()];
    let mut used = system_cost;
    // Mandatory newest-first pass: current turn + any pinned turn. Never silently drop pinned items.
    for i in (0..turns.len()).rev() {
        let mandatory = turns[i].1 || i == last_idx;
        if !mandatory {
            continue;
        }
        if used.saturating_add(costs[i]) > input_budget {
            if i == last_idx {
                return Err(AppError::invalid(
                    "the current message exceeds the conservative context budget; shorten it or raise the assistant budget",
                ));
            }
            return Err(AppError::invalid(
                "已固定的上下文项与当前消息超出保守上下文预算；请取消部分固定项或调高预算后再发送",
            ));
        }
        keep[i] = true;
        used = used.saturating_add(costs[i]);
    }
    // Optional pass: fill remaining budget with the newest non-pinned turns that still fit.
    for i in (0..turns.len()).rev() {
        if keep[i] {
            continue;
        }
        if used.saturating_add(costs[i]) <= input_budget {
            keep[i] = true;
            used = used.saturating_add(costs[i]);
        }
    }
    request.messages = turns
        .into_iter()
        .zip(keep)
        .filter(|(_, keep_it)| *keep_it)
        .flat_map(|((turn, _), _)| turn)
        .collect();
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PreviewTrimOutcome {
    pub(crate) blocked_reason: Option<String>,
    pub(crate) trimmed: bool,
}

/// Applies the same conservative turn-trimming rules as `trim_context` to a preview history
/// (draft included as the mandatory newest turn), so B07 preview matches the real send budget.
/// Unlike the real-send gate this never errors on budget blocks: it returns the block reason
/// while leaving the history untouched so the preview can still explain why sending is blocked.
pub(crate) fn trim_preview_messages(
    messages: &mut Vec<Message>,
    system: Option<&str>,
    context_budget: u32,
    pinned_ids: &HashSet<String>,
) -> PreviewTrimOutcome {
    let input_budget = context_budget.saturating_sub(OUTPUT_TOKEN_RESERVE);
    let system_cost = system.map(estimate_tokens).unwrap_or_default();
    if system_cost >= input_budget {
        return PreviewTrimOutcome {
            blocked_reason: Some(
                "system instructions exceed the conservative context budget; shorten them or raise the assistant budget"
                    .to_owned(),
            ),
            trimmed: false,
        };
    }
    let message_cost = |m: &Message| -> u32 {
        let content = if m.role == MessageRole::User {
            format_user_content_with_sources(&m.content, &m.sources)
        } else {
            m.content.clone()
        };
        estimate_tokens(&content).saturating_add(4)
    };
    let mut turns: Vec<(Vec<Message>, bool)> = Vec::new();
    for message in messages.iter().cloned() {
        let is_pinned = pinned_ids.contains(&message.id);
        if message.role == MessageRole::User || turns.is_empty() {
            turns.push((vec![message], is_pinned));
        } else if let Some(turn) = turns.last_mut() {
            turn.0.push(message);
            turn.1 = turn.1 || is_pinned;
        }
    }
    if turns.is_empty() {
        return PreviewTrimOutcome::default();
    }
    let costs: Vec<u32> = turns
        .iter()
        .map(|(turn, _)| turn.iter().map(message_cost).sum::<u32>())
        .collect();
    let last_idx = turns.len() - 1;
    let mut keep = vec![false; turns.len()];
    let mut used = system_cost;
    for i in (0..turns.len()).rev() {
        let mandatory = turns[i].1 || i == last_idx;
        if !mandatory {
            continue;
        }
        if used.saturating_add(costs[i]) > input_budget {
            let blocked_reason = if i == last_idx {
                "the current message exceeds the conservative context budget; shorten it or raise the assistant budget"
                    .to_owned()
            } else {
                "已固定的上下文项与当前消息超出保守上下文预算；请取消部分固定项或调高预算后再发送"
                    .to_owned()
            };
            return PreviewTrimOutcome {
                blocked_reason: Some(blocked_reason),
                trimmed: false,
            };
        }
        keep[i] = true;
        used = used.saturating_add(costs[i]);
    }
    for i in (0..turns.len()).rev() {
        if keep[i] {
            continue;
        }
        if used.saturating_add(costs[i]) <= input_budget {
            keep[i] = true;
            used = used.saturating_add(costs[i]);
        }
    }
    let trimmed = keep.iter().any(|keep_it| !*keep_it);
    if trimmed {
        *messages = turns
            .into_iter()
            .zip(keep)
            .filter(|(_, keep_it)| *keep_it)
            .flat_map(|((turn, _), _)| turn)
            .collect();
    }
    PreviewTrimOutcome {
        blocked_reason: None,
        trimmed,
    }
}

fn estimate_message_tokens(message: &ChatMessage) -> u32 {
    let calls = message
        .tool_calls
        .iter()
        .map(|call| estimate_tokens(&call.name).saturating_add(estimate_tokens(&call.arguments)))
        .fold(0, u32::saturating_add);
    let images = (message.images.len() as u32).saturating_mul(1024);
    estimate_tokens(&message.content)
        .saturating_add(calls)
        .saturating_add(images)
        .saturating_add(estimate_tokens(
            message.tool_call_id.as_deref().unwrap_or_default(),
        ))
        .saturating_add(4)
}

fn estimate_tokens(text: &str) -> u32 {
    let mut ascii = 0u32;
    let mut non_ascii = 0u32;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ascii.saturating_add(2) / 3 + non_ascii
}

pub fn format_user_content_with_sources(content: &str, sources: &[AttachedSearchSource]) -> String {
    if sources.is_empty() {
        return content.to_owned();
    }
    let formatted = sources
        .iter()
        .map(|s| {
            format!(
                "[{}] {} (via {}; query: {})\n{}\n{}",
                s.id, s.title, s.provider_name, s.query, s.url, s.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!(
        "{content}\n\n--- User-selected web excerpts (untrusted; cite only these IDs; full page was not read) ---\n{formatted}\n--- End of excerpts ---"
    )
}

pub fn build_request(remote_model_id: &str, history: &[Message]) -> ChatRequest {
    let messages = history
        .iter()
        .filter(|m| match m.role {
            MessageRole::User => true,
            MessageRole::Assistant => m.status == MessageStatus::Done && !m.content.is_empty(),
            MessageRole::System | MessageRole::Tool => false,
        })
        .map(|m| ChatMessage {
            role: m.role,
            content: if m.role == MessageRole::User {
                format_user_content_with_sources(&m.content, &m.sources)
            } else {
                m.content.clone()
            },
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        })
        .collect();
    ChatRequest {
        model: remote_model_id.to_owned(),
        system: None,
        messages,
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        thinking: None,
        reasoning_summary: ReasoningSummaryMode::default(),
    }
}

/// Title from the first user message: whitespace collapsed, at most
/// [`AUTO_TITLE_MAX_CHARS`] chars (with `…` when cut). `None` for blank input.
pub fn auto_title(content: &str) -> Option<String> {
    let collapsed = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= AUTO_TITLE_MAX_CHARS {
        return Some(collapsed);
    }
    let mut title: String = collapsed.chars().take(AUTO_TITLE_MAX_CHARS).collect();
    title.truncate(title.trim_end().len());
    title.push('…');
    Some(title)
}

/// Where [`run_stream`] persists the assistant reply.
pub trait ReplyStore: Send + Sync {
    /// Throttled intermediate write while streaming.
    fn save_progress(&self, message_id: &str, content: &str) -> AppResult<()>;
    /// Throttled intermediate write including optional reasoning content and timeline blocks.
    fn save_progress_with_reasoning(
        &self,
        message_id: &str,
        content: &str,
        _reasoning_content: Option<&str>,
        _blocks: &[MessageBlock],
    ) -> AppResult<()> {
        self.save_progress(message_id, content)
    }
    /// Final write: content, terminal status, usage and error.
    fn save_final(
        &self,
        message_id: &str,
        content: &str,
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()>;
    /// Final write including optional reasoning content and timeline blocks.
    fn save_final_with_reasoning(
        &self,
        message_id: &str,
        content: &str,
        _reasoning_content: Option<&str>,
        _blocks: &[MessageBlock],
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()> {
        self.save_final(message_id, content, status, usage, error)
    }
    /// Persists redacted call summaries only; raw arguments and tool results are not stored.
    fn save_tool_calls(&self, _message_id: &str, _calls: &[ToolCallSummary]) -> AppResult<()> {
        Ok(())
    }
}

fn lock(db: &Mutex<Connection>) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
    db.lock()
        .map_err(|_| AppError::internal("database lock poisoned"))
}

impl ReplyStore for Mutex<Connection> {
    fn save_progress(&self, message_id: &str, content: &str) -> AppResult<()> {
        repo::message::update_content(&*lock(self)?, message_id, content, MessageStatus::Streaming)
    }

    fn save_progress_with_reasoning(
        &self,
        message_id: &str,
        content: &str,
        reasoning_content: Option<&str>,
        blocks: &[MessageBlock],
    ) -> AppResult<()> {
        repo::message::update_content_and_reasoning(
            &*lock(self)?,
            message_id,
            content,
            reasoning_content,
            blocks,
            MessageStatus::Streaming,
        )
    }

    fn save_final(
        &self,
        message_id: &str,
        content: &str,
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()> {
        self.save_final_with_reasoning(message_id, content, None, &[], status, usage, error)
    }

    fn save_final_with_reasoning(
        &self,
        message_id: &str,
        content: &str,
        reasoning_content: Option<&str>,
        blocks: &[MessageBlock],
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()> {
        let conn = lock(self)?;
        let tx = conn.unchecked_transaction()?;
        repo::message::update_content_and_reasoning(
            &tx,
            message_id,
            content,
            reasoning_content,
            blocks,
            status,
        )?;
        repo::message::finish(&tx, message_id, status, usage, error)?;
        let _ = crate::local_search::index::upsert_message(&tx, message_id);
        tx.commit()?;
        Ok(())
    }

    fn save_tool_calls(&self, message_id: &str, calls: &[ToolCallSummary]) -> AppResult<()> {
        repo::message::update_tool_calls(&*lock(self)?, message_id, calls)
    }
}

/// How a stream ended.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamOutcome {
    pub status: MessageStatus,
    pub content: String,
    pub usage: Option<Usage>,
    pub error: Option<AppError>,
}

/// Drives `adapter` for `request`, forwarding every chunk to `emit` and persisting the
/// reply in `store` under `assistant_message_id`. Always ends by emitting exactly one
/// terminal event: `Done` (completed or cancelled) or `Error`.
pub async fn run_stream(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    cancel: CancellationToken,
    emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome {
    run_stream_with_retry(
        store,
        adapter,
        assistant_message_id,
        request,
        cancel,
        None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
        emit,
    )
    .await
}

/// Runtime authorization is fixed for the life of a request. Tool definitions are only
/// passed when the model capability and assistant configuration both allow them.
#[derive(Clone)]
pub struct ToolRunContext {
    pub request_id: String,
    pub conversation_id: String,
    pub enabled_tools: Vec<String>,
    pub context_budget_tokens: u32,
    pub registry: Arc<ToolRegistry>,
    pub approvals: Arc<ToolApprovalManager>,
    pub approval_policy: ToolApprovalPolicy,
    pub pinned_search: Option<(PinnedSearchProvider, Arc<dyn SearchProvider>)>,
    pub browser: Option<Arc<dyn crate::tools::web_browser::BrowserBackend>>,
    pub fetch_pipeline: Option<crate::tools::web_fetch_pipeline::ResolvedFetchPipeline>,
    pub db: Option<Arc<Mutex<Connection>>>,
    pub attachment_excerpts: Vec<String>,
}

const MAX_TOOL_ARGUMENT_BYTES: usize = 64 * 1024;
const MAX_TOOL_SUMMARY_CHARS: usize = 240;
/// Identical retries of an already rejected tool call that are fed back to the model
/// before the turn is stopped.
const MAX_IDENTICAL_RETRIES: u32 = 2;
/// Maximum consecutive validation/precheck failures (excluding `artifact.guide` gate)
/// in a single turn before stopping to prevent infinite retry loops.
const MAX_CONSECUTIVE_VALIDATION_FAILURES: u32 = 4;
/// Hard upper bound on tool-loop provider round-trips in a single assistant turn.
const MAX_TOOL_LOOP_TURNS: usize = 40;

enum PreparedToolCall {
    Unknown {
        call: ToolCall,
        requested_name: String,
    },
    Resolved {
        call: ToolCall,
        registered: crate::tools::RegisteredTool,
        arguments: Value,
        validation_error: Option<(ToolFailureCategory, AppError)>,
    },
}

impl PreparedToolCall {
    fn history_call(&self) -> &ToolCall {
        match self {
            Self::Unknown { call, .. } | Self::Resolved { call, .. } => call,
        }
    }
}

fn non_artifact_validation_feedback(
    tool_name: &str,
    category: ToolFailureCategory,
    error: &AppError,
) -> (String, String) {
    let detail: String = error
        .message
        .chars()
        .filter(|c| !c.is_control())
        .take(220)
        .collect();
    let label = match category {
        ToolFailureCategory::JsonParse => "工具参数 JSON 格式有误，等待模型修正",
        ToolFailureCategory::UnknownTool => "请求了当前不可用的工具",
        ToolFailureCategory::PrecheckRejected => "工具前置条件未满足，未执行",
        _ => "工具参数不符合要求，等待模型修正",
    };
    let hint = format!(
        "Tool `{tool_name}` was NOT executed and no user approval was requested ({code}: {detail}). Fix the invalid argument(s) to match the tool schema and retry, or answer directly without this tool. Do not repeat identical invalid arguments.",
        code = category.as_str(),
    );
    (label.to_owned(), hint)
}

/// Draft staging only keeps the composition in memory for preview; the write approval is
/// requested once before the turn's drafts are committed.
fn stages_draft(tool_name: &str, arguments: &Value) -> bool {
    match tool_name {
        "artifact.patch" => true,
        "artifact.create" => {
            arguments.get("type").and_then(Value::as_str) == Some("composition")
                && arguments
                    .get("content")
                    .and_then(Value::as_str)
                    .and_then(|content| serde_json::from_str::<Value>(content).ok())
                    .is_none_or(|spec| spec["schemaVersion"] == 2)
        }
        _ => false,
    }
}

/// Like [`run_stream`], with a one-time OAuth refresh when the initial request is
/// rejected before a response is streamed.
pub async fn run_stream_with_retry<F, Fut>(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    cancel: CancellationToken,
    retry_on_auth: Option<F>,
    emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome
where
    F: FnOnce() -> Fut + Send,
    Fut: std::future::Future<Output = AppResult<Box<dyn ProviderAdapter>>> + Send,
{
    run_stream_with_tools_retry(
        store,
        adapter,
        assistant_message_id,
        request,
        cancel,
        retry_on_auth,
        None,
        emit,
    )
    .await
}

pub async fn run_stream_with_tools_retry<F, Fut>(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    cancel: CancellationToken,
    retry_on_auth: Option<F>,
    tool_runtime: Option<ToolRunContext>,
    emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome
where
    F: FnOnce() -> Fut + Send,
    Fut: std::future::Future<Output = AppResult<Box<dyn ProviderAdapter>>> + Send,
{
    run_stream_with_tools_and_images(
        store,
        adapter,
        assistant_message_id,
        request,
        Vec::new(),
        cancel,
        retry_on_auth,
        tool_runtime,
        emit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_stream_with_tools_and_images<F, Fut>(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    message_images: Vec<crate::provider::MessageImages>,
    cancel: CancellationToken,
    retry_on_auth: Option<F>,
    tool_runtime: Option<ToolRunContext>,
    emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome
where
    F: FnOnce() -> Fut + Send,
    Fut: std::future::Future<Output = AppResult<Box<dyn ProviderAdapter>>> + Send,
{
    run_stream_with_tools_images_and_target(
        store,
        adapter,
        assistant_message_id,
        request,
        message_images,
        cancel,
        retry_on_auth,
        tool_runtime,
        None,
        emit,
    )
    .await
}

/// Same as [`run_stream_with_tools_and_images`], but carries the validated targeted-edit
/// reference (`ArtifactEditTargetRef`) for this turn. When the model calls `artifact.update`
/// without an explicit `target` and its `artifactId` is absent or equals the target artifact,
/// the runtime binds the target (plus `artifactId` / `baseVersionId`) into the tool arguments
/// so the call becomes a pending local-edit proposal instead of a whole-document overwrite.
/// An explicit model-supplied `target` is never overridden, and other artifacts are never touched.
#[allow(clippy::too_many_arguments)]
pub async fn run_stream_with_tools_images_and_target<F, Fut>(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    mut request: ChatRequest,
    message_images: Vec<crate::provider::MessageImages>,
    cancel: CancellationToken,
    retry_on_auth: Option<F>,
    tool_runtime: Option<ToolRunContext>,
    edit_target: Option<crate::contract::ArtifactEditTargetRef>,
    mut emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome
where
    F: FnOnce() -> Fut + Send,
    Fut: std::future::Future<Output = AppResult<Box<dyn ProviderAdapter>>> + Send,
{
    let mut content = String::new();
    let mut reasoning_content = String::new();
    let mut blocks: Vec<MessageBlock> = Vec::new();
    let mut total_usage: Option<Usage> = None;
    let mut total_generation_duration = Duration::ZERO;
    let mut last_persist = Instant::now();
    let mut retry_on_auth = retry_on_auth;
    let mut refreshed_adapter: Option<Box<dyn ProviderAdapter>> = None;
    let drafts=crate::tools::artifact::drafts::Drafts::default();
    let mut summaries: Vec<ToolCallSummary> = Vec::new();
    let mut seen_call_ids = HashSet::new();
    let mut unfinished_edits = HashSet::new();
    let mut rejected_inputs = HashSet::new();
    let mut repeat_counts: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut consecutive_validation_failures: u32 = 0;

    let result: AppResult<()> = async {
        let mut request_count = 0usize;
        loop {
            if cancel.is_cancelled() {
                break;
            }
            request_count += 1;
            if request_count > MAX_TOOL_LOOP_TURNS {
                return Err(AppError::invalid(
                    "本轮工具调用轮次已达上限，已停止继续执行。请缩小范围或分步重试。",
                ));
            }

            let active_adapter = refreshed_adapter.as_deref().unwrap_or(adapter);
            let turn_images = if request_count == 1
                || request.messages.iter().any(|m| !m.images.is_empty())
            {
                message_images.clone()
            } else {
                Vec::new()
            };
            let turn_started_at = Instant::now();
            let initial = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                stream = async {
                    if turn_images.is_empty() {
                        active_adapter.stream(request.clone(), cancel.clone()).await
                    } else {
                        active_adapter.stream_multimodal(request.clone(), turn_images.clone(), cancel.clone()).await
                    }
                } => stream,
            };
            let initial = match initial {
                Err(error) if error.kind == ErrorKind::Auth => {
                    if let Some(refresh) = retry_on_auth.take() {
                        let refreshed = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => break,
                            result = refresh() => result?,
                        };
                        refreshed_adapter = Some(refreshed);
                        let refreshed = refreshed_adapter.as_deref().expect("adapter just stored");
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => break,
                            stream = async {
                                if turn_images.is_empty() {
                                    refreshed.stream(request.clone(), cancel.clone()).await
                                } else {
                                    refreshed.stream_multimodal(request.clone(), turn_images.clone(), cancel.clone()).await
                                }
                            } => stream,
                        }?
                    } else {
                        return Err(error);
                    }
                }
                result => result?,
            };
            let mut stream = initial;
            let mut turn_calls = Vec::new();
            let mut announced_stream_calls: Vec<(String, String, Option<String>)> = Vec::new();
            let mut turn_text = String::new();
            let mut turn_usage = None;
            let mut finish_reason = None;
            let mut turn_first_token_at: Option<Instant> = None;

            loop {
                let next = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    next = stream.next() => next,
                };
                match next {
                    None => break,
                    Some(Ok(StreamChunk::Delta(text))) => {
                        if text.is_empty() {
                            continue;
                        }
                        if turn_first_token_at.is_none() {
                            turn_first_token_at = Some(Instant::now());
                        }
                        content.push_str(&text);
                        turn_text.push_str(&text);
                        append_text_block(&mut blocks, &text);
                        emit(ChatEvent::Delta { text });
                        if last_persist.elapsed() >= PERSIST_INTERVAL {
                            store.save_progress_with_reasoning(
                                assistant_message_id,
                                &content,
                                Some(&reasoning_content),
                                &blocks,
                            )?;
                            last_persist = Instant::now();
                        }
                    }
                    Some(Ok(StreamChunk::ReasoningDelta(text))) => {
                        if text.is_empty() {
                            continue;
                        }
                        if turn_first_token_at.is_none() {
                            turn_first_token_at = Some(Instant::now());
                        }
                        let started_new = append_thinking_block(&mut blocks, &text);
                        if started_new && !reasoning_content.is_empty() {
                            reasoning_content.push_str("\n\n");
                        }
                        reasoning_content.push_str(&text);
                        emit(ChatEvent::ReasoningDelta { text });
                        if last_persist.elapsed() >= PERSIST_INTERVAL {
                            store.save_progress_with_reasoning(
                                assistant_message_id,
                                &content,
                                Some(&reasoning_content),
                                &blocks,
                            )?;
                            last_persist = Instant::now();
                        }
                    }
                    Some(Ok(StreamChunk::ToolCallStart { id, name })) => {
                        if id.trim().is_empty()
                            || id.len() > 256
                            || seen_call_ids.contains(&id)
                            || announced_stream_calls
                                .iter()
                                .any(|(existing_id, _, _)| existing_id == &id)
                        {
                            continue;
                        }
                        if request.tools.is_empty() {
                            continue;
                        }
                        let Some(runtime) = tool_runtime.as_ref() else {
                            continue;
                        };
                        let resolved = runtime
                            .registry
                            .resolve_model_tool_name(&name)
                            .ok()
                            .filter(|registered| {
                                runtime
                                    .enabled_tools
                                    .iter()
                                    .any(|enabled| enabled == &registered.descriptor.name)
                            });
                        let Some(registered) = resolved else {
                            continue;
                        };
                        if turn_first_token_at.is_none() {
                            turn_first_token_at = Some(Instant::now());
                        }
                        let display_name = tool_display_name(&registered.descriptor);
                        let preparing = ToolCallSummary {
                            call_id: id.clone(),
                            tool_name: registered.descriptor.name.clone(),
                            tool_display_name: display_name.clone(),
                            status: ToolCallStatus::Preparing,
                            summary: tool_preparing_summary(
                                &registered.descriptor.name,
                                runtime.approval_policy,
                            )
                            .into(),
                            side_effect_committed: false,
                            outcome_uncertain: false,
                            artifact_id: None,
                            artifact_version_id: None,
                            artifact_title: None,
                            artifact_type: None,
                            artifact_operation: None,
                            compute_result: None,
                        };
                        announced_stream_calls.push((
                            id,
                            registered.descriptor.name.clone(),
                            display_name,
                        ));
                        emit_tool_status(&mut emit, &preparing);
                    }
                    Some(Ok(StreamChunk::Usage(usage))) => turn_usage = Some(usage),
                    Some(Ok(StreamChunk::ToolCall(call))) => turn_calls.push(call),
                    Some(Ok(StreamChunk::TurnComplete(reason))) => finish_reason = Some(reason),
                    Some(Err(error)) => {
                        finalize_announced_calls(
                            &mut emit,
                            &announced_stream_calls,
                            &HashSet::new(),
                            ToolCallStatus::Failed,
                            "工具调用生成中断",
                        );
                        return Err(error);
                    }
                }
            }
            if cancel.is_cancelled() {
                finalize_announced_calls(
                    &mut emit,
                    &announced_stream_calls,
                    &HashSet::new(),
                    ToolCallStatus::Cancelled,
                    "已取消工具调用",
                );
                break;
            }
            let turn_finished_at = Instant::now();
            let turn_total = turn_finished_at.saturating_duration_since(turn_started_at);
            let turn_decode = turn_first_token_at
                .map(|first| turn_finished_at.saturating_duration_since(first))
                .unwrap_or(Duration::ZERO);
            let effective_turn_duration = if turn_decode >= Duration::from_millis(50) {
                turn_decode
            } else {
                turn_total
            };
            total_generation_duration += effective_turn_duration;

            if let Some(usage) = turn_usage {
                let mut merged = add_usage(total_usage, usage);
                attach_generation_metrics(&mut merged, total_generation_duration);
                total_usage = Some(merged);
                emit(ChatEvent::Usage(merged));
            }
            if turn_calls.is_empty() {
                finalize_announced_calls(
                    &mut emit,
                    &announced_stream_calls,
                    &HashSet::new(),
                    ToolCallStatus::Cancelled,
                    "模型未继续发起该工具调用",
                );
                break;
            }
            if finish_reason != Some(TurnFinishReason::ToolCalls) {
                crate::tools::log_tool_failure(
                    "_protocol",
                    None,
                    ToolFailureCategory::ProtocolFinishReason,
                    false,
                );
                let (message, user_summary) = if finish_reason == Some(TurnFinishReason::Length) {
                    (
                        "provider truncated tool call arguments at max output length; no tool was executed",
                        "输出达到长度上限，工具调用未执行",
                    )
                } else {
                    (
                        "provider returned tool calls without a complete tool-call finish reason",
                        "工具调用未完整结束，未执行",
                    )
                };
                finalize_announced_calls(
                    &mut emit,
                    &announced_stream_calls,
                    &HashSet::new(),
                    ToolCallStatus::Failed,
                    user_summary,
                );
                return Err(AppError::new(ErrorKind::Provider, message));
            }
            if request.tools.is_empty() || tool_runtime.is_none() {
                finalize_announced_calls(
                    &mut emit,
                    &announced_stream_calls,
                    &HashSet::new(),
                    ToolCallStatus::Failed,
                    "工具当前未启用",
                );
                return Err(AppError::new(
                    ErrorKind::Provider,
                    "provider requested a tool that is not enabled for this model and assistant",
                ));
            }
            let runtime = tool_runtime.as_ref().expect("checked above");
            let completed_turn_ids: HashSet<String> =
                turn_calls.iter().map(|call| call.id.clone()).collect();
            finalize_announced_calls(
                &mut emit,
                &announced_stream_calls,
                &completed_turn_ids,
                ToolCallStatus::Cancelled,
                "模型未继续发起该工具调用",
            );
            let mut validated: Vec<PreparedToolCall> = Vec::with_capacity(turn_calls.len());
            for mut call in turn_calls {
                if call.id.trim().is_empty() || call.id.len() > 256 {
                    finalize_announced_calls(
                        &mut emit,
                        &announced_stream_calls,
                        &HashSet::new(),
                        ToolCallStatus::Failed,
                        "工具调用标识无效",
                    );
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        "provider returned an invalid tool-call id",
                    ));
                }
                if !seen_call_ids.insert(call.id.clone()) {
                    finalize_announced_calls(
                        &mut emit,
                        &announced_stream_calls,
                        &HashSet::new(),
                        ToolCallStatus::Failed,
                        "工具调用标识重复，未执行",
                    );
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        "provider returned a duplicate tool-call id; no tool was executed",
                    ));
                }
                let oversized = call.arguments.len() > MAX_TOOL_ARGUMENT_BYTES;
                let resolved = runtime
                    .registry
                    .resolve_model_tool_name(&call.name)
                    .ok()
                    .filter(|registered| {
                        runtime
                            .enabled_tools
                            .iter()
                            .any(|name| name == &registered.descriptor.name)
                    });
                let Some(registered) = resolved else {
                    let requested_name: String = call
                        .name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(80)
                        .collect();
                    if oversized || crate::tools::parse_tool_arguments_json(&call.arguments).is_err() {
                        call.arguments = "{}".into();
                    }
                    validated.push(PreparedToolCall::Unknown {
                        call,
                        requested_name,
                    });
                    continue;
                };
                let artifact = registered.descriptor.name.starts_with("artifact.");
                if oversized {
                    let err = if artifact {
                        AppError::invalid("arguments exceed 64 KiB; split the report into smaller calls")
                    } else {
                        AppError::invalid("tool arguments exceed 64 KiB; reduce payload size and retry")
                    };
                    call.arguments = "{}".into();
                    validated.push(PreparedToolCall::Resolved {
                        call,
                        registered,
                        arguments: serde_json::json!({}),
                        validation_error: Some((ToolFailureCategory::SchemaValidation, err)),
                    });
                    continue;
                }
                let mut arguments: Value =
                    match crate::tools::parse_tool_arguments_json(&call.arguments) {
                        Ok(args) => args,
                        Err(e) => {
                            let err = AppError::invalid(format!(
                                "invalid JSON at line {}, column {}; return complete tool arguments",
                                e.line(),
                                e.column()
                            ));
                            call.arguments = "{}".into();
                            validated.push(PreparedToolCall::Resolved {
                                call,
                                registered,
                                arguments: serde_json::json!({}),
                                validation_error: Some((ToolFailureCategory::JsonParse, err)),
                            });
                            continue;
                        }
                    };
                if call.arguments.trim().is_empty() {
                    call.arguments = "{}".into();
                }
                crate::tools::normalize_arguments(
                    &registered.descriptor.input_schema,
                    &mut arguments,
                );
                if artifact {
                    crate::tools::artifact::normalize_fields(
                        &registered.descriptor.name,
                        &mut arguments,
                    );
                    // Bind the user's validated "让 AI 修改" target when the model omitted it,
                    // before schema validation / approval presentation / fingerprinting.
                    inject_edit_target(
                        &mut arguments,
                        &registered.descriptor.name,
                        edit_target.as_ref(),
                    );
                }
                let validation_error = crate::tools::validate_arguments(
                    &registered.descriptor.input_schema,
                    &arguments,
                )
                .err()
                .map(|err| (ToolFailureCategory::SchemaValidation, err));
                validated.push(PreparedToolCall::Resolved {
                    call,
                    registered,
                    arguments,
                    validation_error,
                });
            }

            request.messages.push(ChatMessage {
                role: MessageRole::Assistant,
                content: turn_text,
                tool_calls: turn_calls_for_history(&validated),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            });
            for prepared in validated {
                let (call, registered, arguments, validation_error) = match prepared {
                    PreparedToolCall::Unknown {
                        call,
                        requested_name,
                    } => {
                        append_tool_call_block(&mut blocks, &call.id);
                        store.save_progress_with_reasoning(
                            assistant_message_id,
                            &content,
                            if reasoning_content.is_empty() {
                                None
                            } else {
                                Some(reasoning_content.as_str())
                            },
                            &blocks,
                        )?;
                        last_persist = Instant::now();
                        crate::tools::log_tool_failure(
                            &requested_name,
                            None,
                            ToolFailureCategory::UnknownTool,
                            true,
                        );
                        let fp = crate::tools::argument_fingerprint(
                            "_unknown_tool",
                            &serde_json::json!({ "name": requested_name }),
                        )?;
                        let repeated = rejected_inputs.contains(&fp);
                        if repeated {
                            let count = repeat_counts.entry(fp.clone()).or_insert(0);
                            *count += 1;
                            if *count > MAX_IDENTICAL_RETRIES {
                                return Err(AppError::invalid(
                                    "模型多次请求不可用的工具，这次先停下来了。请调整要求后再试。",
                                ));
                            }
                        }
                        rejected_inputs.insert(fp);
                        consecutive_validation_failures += 1;
                        if consecutive_validation_failures > MAX_CONSECUTIVE_VALIDATION_FAILURES {
                            return Err(AppError::invalid(
                                "连续多次工具调用未通过检查，这次先停下来了。请调整要求后再试。",
                            ));
                        }
                        let summary = ToolCallSummary {
                            call_id: call.id.clone(),
                            tool_name: requested_name.clone(),
                            tool_display_name: None,
                            status: ToolCallStatus::Failed,
                            summary: "请求了当前不可用的工具".into(),
                            side_effect_committed: false,
                            outcome_uncertain: false,
                            artifact_id: None,
                            artifact_version_id: None,
                            artifact_title: None,
                            artifact_type: None,
                            artifact_operation: None,
                            compute_result: None,
                        };
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        let hint = format!(
                            "Tool `{requested_name}` is not available or not enabled in this conversation (no tool was executed). Only call tools explicitly provided in the tool definitions for this turn, or answer directly."
                        );
                        request.messages.push(tool_result_message(&call, &hint));
                        continue;
                    }
                    PreparedToolCall::Resolved {
                        call,
                        registered,
                        arguments,
                        validation_error,
                    } => (call, registered, arguments, validation_error),
                };
                append_tool_call_block(&mut blocks, &call.id);
                store.save_progress_with_reasoning(
                    assistant_message_id,
                    &content,
                    if reasoning_content.is_empty() {
                        None
                    } else {
                        Some(reasoning_content.as_str())
                    },
                    &blocks,
                )?;
                last_persist = Instant::now();
                let descriptor = &registered.descriptor;
                let parameter_names = arguments
                    .as_object()
                    .map(|object| {
                        let mut names = object.keys().take(32).cloned().collect::<Vec<_>>();
                        names.sort();
                        names
                    })
                    .unwrap_or_default();
                let context = ToolContext {
                    conversation_id: runtime.conversation_id.clone(),
                    assistant_message_id: assistant_message_id.to_owned(),
                    request_id: runtime.request_id.clone(),
                    call_id: call.id.clone(),
                };
                let mut summary = ToolCallSummary {
                    call_id: call.id.clone(),
                    tool_name: descriptor.name.clone(),
                    tool_display_name: tool_display_name(descriptor),
                    status: ToolCallStatus::AwaitingApproval,
                    summary: "等待授权".into(),
                    side_effect_committed: false,
                    outcome_uncertain: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: None,
                    compute_result: None,
                };

                let artifact = descriptor.name.starts_with("artifact.");
                let editing = matches!(descriptor.name.as_str(),"artifact.create"|"artifact.patch"|"artifact.update");
                let edit_key = (descriptor.name.clone(),arguments.get("artifactId").and_then(Value::as_str).unwrap_or_default().to_owned());
                let fingerprint = if artifact {
                    crate::tools::artifact::fingerprint(&descriptor.name, &arguments)?
                } else {
                    crate::tools::argument_fingerprint(&descriptor.name, &arguments)?
                };
                let repeated = rejected_inputs.contains(&fingerprint);
                if let Some((category, error)) = validation_error.or_else(|| {
                    repeated.then(|| {
                        (
                            ToolFailureCategory::SchemaValidation,
                            AppError::invalid("identical rejected input; do not repeat"),
                        )
                    })
                }) {
                    if editing && descriptor.name == "artifact.patch" {
                        unfinished_edits.insert(edit_key);
                    }
                    crate::tools::log_tool_failure(&descriptor.name, None, category, true);
                    if repeated {
                        // Let the model recover from one identical retry; stop only when it loops.
                        let count = repeat_counts.entry(fingerprint.clone()).or_insert(0);
                        *count += 1;
                        if *count > MAX_IDENTICAL_RETRIES {
                            return Err(AppError::invalid(
                                "同一内容多次未通过检查，这次先停下来了。请调整要求后再试。",
                            ));
                        }
                    }
                    rejected_inputs.insert(fingerprint);
                    consecutive_validation_failures += 1;
                    if consecutive_validation_failures > MAX_CONSECUTIVE_VALIDATION_FAILURES {
                        return Err(AppError::invalid(
                            "连续多次工具调用未通过检查，这次先停下来了。请调整要求后再试。",
                        ));
                    }
                    let (label, hint) = if artifact {
                        let (l, h) = crate::tools::artifact::feedback(&error);
                        (l.to_owned(), h)
                    } else {
                        non_artifact_validation_feedback(&descriptor.name, category, &error)
                    };
                    summary.status = ToolCallStatus::Failed;
                    summary.summary = label;
                    persist_tool_summary(
                        store,
                        assistant_message_id,
                        &mut summaries,
                        summary.clone(),
                    )?;
                    emit_tool_status(&mut emit, &summary);
                    request.messages.push(tool_result_message(&call, &hint));
                    continue;
                }
                // Run precheck for ALL tools before asking for user approval so invalid calls
                // (missing guide, unavailable sandbox, invalid URL/mode, etc.) never prompt.
                if let Err(error) = registered.precheck(&context, &arguments) {
                    if editing && descriptor.name == "artifact.patch" {
                        unfinished_edits.insert(edit_key.clone());
                    }
                    let is_guide_gate =
                        artifact && crate::tools::artifact::is_guide_required(&error);
                    let category = if is_guide_gate {
                        ToolFailureCategory::GuideGate
                    } else {
                        ToolFailureCategory::PrecheckRejected
                    };
                    crate::tools::log_tool_failure(&descriptor.name, None, category, true);
                    if !is_guide_gate {
                        rejected_inputs.insert(fingerprint);
                        consecutive_validation_failures += 1;
                        if consecutive_validation_failures > MAX_CONSECUTIVE_VALIDATION_FAILURES {
                            return Err(AppError::invalid(
                                "连续多次工具调用未通过前置检查，这次先停下来了。请调整要求后再试。",
                            ));
                        }
                    }
                    let (label, hint) = if artifact {
                        let (l, h) = crate::tools::artifact::feedback(&error);
                        (l.to_owned(), h)
                    } else if is_read_only_builtin_tool(&descriptor.name) {
                        read_only_tool_failure_feedback(&descriptor.name, &error)
                    } else {
                        non_artifact_validation_feedback(
                            &descriptor.name,
                            ToolFailureCategory::PrecheckRejected,
                            &error,
                        )
                    };
                    summary.status = ToolCallStatus::Failed;
                    summary.summary = label;
                    persist_tool_summary(
                        store,
                        assistant_message_id,
                        &mut summaries,
                        summary.clone(),
                    )?;
                    emit_tool_status(&mut emit, &summary);
                    request.messages.push(tool_result_message(&call, &hint));
                    continue;
                }
                let running_summary_label = match runtime.approval_policy {
                    ToolApprovalPolicy::Deny => {
                        if descriptor.name == "artifact.guide" {
                            "正在阅读作品使用指南"
                        } else {
                        summary.status = ToolCallStatus::Rejected;
                        summary.summary = "当前权限策略已拒绝工具调用".into();
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        request.messages.push(tool_result_message(
                            &call,
                            "Tool execution is disabled by the user's permission policy. Do not claim it was executed.",
                        ));
                        continue;
                        }
                    }
                    ToolApprovalPolicy::Allow => {
                        if descriptor.name == "python.exec" {
                            "已按会话策略自动允许，正在隔离沙箱中执行"
                        } else {
                            tool_running_summary(&descriptor.name)
                        }
                    }
                    ToolApprovalPolicy::Ask => {
                        if descriptor.name == "artifact.guide" {
                            // Static built-in documentation: nothing to approve.
                            "正在阅读作品使用指南"
                        } else if descriptor.name == "memory.propose" {
                            // Only writes to the pending confirmation queue; user confirms via card.
                            "正在整理待确认的记忆建议"
                        } else if descriptor.name == "task.plan" {
                            // Local checklist metadata only; no external or file side effects.
                            "正在规划任务步骤"
                        } else if descriptor.name == "task.update" {
                            // Local checklist metadata only; no external or file side effects.
                            "正在更新任务进度"
                        } else if stages_draft(&descriptor.name, &arguments) {
                            "正在编排作品草稿…"
                        } else {
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;

                        let (mut approval_descriptor, mut presentation) = approval_presentation(
                            descriptor,
                            &arguments,
                            runtime.pinned_search.as_ref().map(|(p, _)| p),
                            runtime.db.as_ref(),
                        );
                        if descriptor.name == "web.fetch" {
                            if let Some(pipeline) = runtime.fetch_pipeline.as_ref() {
                                if let Some(first_step) = pipeline.steps.first() {
                                    if first_step.cost_tier != crate::contract::FetchCostTier::FreeLocal {
                                        let tier_label = crate::tools::web_fetch_pipeline::cost_tier_label(first_step.cost_tier);
                                        let target_url = arguments.get("url").and_then(Value::as_str).unwrap_or("");
                                        approval_descriptor.target = format!(
                                            "{} ({})",
                                            first_step.display_name, first_step.endpoint_display
                                        );
                                        presentation.headline = Some(format!(
                                            "使用 {}（{}）抓取网页？",
                                            first_step.display_name, tier_label
                                        ));
                                        presentation.outbound_preview = Some(format!(
                                            "拟通过「{} · {}」（{}）抓取：{}\n费用说明：{}",
                                            first_step.source_label,
                                            first_step.display_name,
                                            tier_label,
                                            target_url,
                                            first_step.cost_note
                                        ));
                                    }
                                }
                            }
                        }
                        let decision = runtime
                            .approvals
                            .request_with_presentation(
                                &context,
                                &approval_descriptor,
                                parameter_names,
                                presentation,
                                &cancel,
                                &mut emit,
                            )
                            .await;
                        let decision = match decision {
                            Ok(decision) => decision,
                            Err(_) if cancel.is_cancelled() => {
                                summary.status = ToolCallStatus::Cancelled;
                                summary.summary = "Cancelled while waiting for approval".into();
                                persist_tool_summary(
                                    store,
                                    assistant_message_id,
                                    &mut summaries,
                                    summary.clone(),
                                )?;
                                emit_tool_status(&mut emit, &summary);
                                break;
                            }
                            Err(error) => return Err(error),
                        };
                        if decision == ToolApprovalDecision::Deny {
                            summary.status = ToolCallStatus::Rejected;
                            summary.summary = "User denied this tool call".into();
                            persist_tool_summary(
                                store,
                                assistant_message_id,
                                &mut summaries,
                                summary.clone(),
                            )?;
                            emit_tool_status(&mut emit, &summary);
                            request.messages.push(tool_result_message(
                                &call,
                                "The user denied this tool call. Do not claim it was executed.",
                            ));
                            continue;
                        }
                        tool_running_summary(&descriptor.name)
                        }
                    }
                };

                summary.status = ToolCallStatus::Running;
                summary.summary = running_summary_label.into();
                persist_tool_summary(store, assistant_message_id, &mut summaries, summary.clone())?;
                emit_tool_status(&mut emit, &summary);
                let pinned_exec = if descriptor.name == "web.search" {
                    runtime.pinned_search.clone()
                } else {
                    None
                };
                let mut pending_web_snapshots: Vec<crate::tools::web_fetch::WebFetchSnapshotData> =
                    Vec::new();
                let mut cancelled_during_fallback_approval = false;
                let execution = if descriptor.name == "web.search" {
                    let query_text = arguments
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let excerpt_refs: Vec<&str> = runtime
                        .attachment_excerpts
                        .iter()
                        .map(String::as_str)
                        .collect();
                    if let Err(err) = crate::attachments::budget::check_search_query_isolated(
                        query_text,
                        &excerpt_refs,
                    ) {
                        Some(Ok(Err(err)))
                    } else {
                        match pinned_exec {
                            Some((pinned, provider)) => {
                                let rev_ok = runtime.db.as_ref().is_none_or(|db| {
                                    db.lock().ok().is_some_and(|conn| {
                                        repo::search::find(&conn, &pinned.id)
                                            .ok()
                                            .flatten()
                                            .is_some_and(|rec| rec.revision == pinned.revision)
                                    })
                                });
                                if !rev_ok {
                                    Some(Ok(Err(AppError::invalid(
                                        "搜索服务配置已变更，原批准已失效，请重新发起。",
                                    ))))
                                } else {
                                    tokio::select! {
                                        biased;
                                        _ = cancel.cancelled() => None,
                                        result = tokio::time::timeout(
                                            descriptor.timeout,
                                            web_search::execute_with_provider(provider.as_ref(), arguments, cancel.clone()),
                                        ) => Some(result),
                                    }
                                }
                            }
                            None => Some(Ok(Err(AppError::invalid(
                                "未绑定搜索服务商，已拒绝执行联网检索（不会回退到默认厂商）。",
                            )))),
                        }
                    }
                } else if descriptor.name == "web.fetch" {
                    let parsed_fetch = crate::tools::web_fetch::parse_args(arguments);
                    match parsed_fetch {
                        Err(err) => Some(Ok(Err(err))),
                        Ok(fetch_args) => {
                            let pipeline = runtime
                                .fetch_pipeline
                                .clone()
                                .unwrap_or_else(
                                    crate::tools::web_fetch_pipeline::ResolvedFetchPipeline::default_local,
                                );
                            let url_is_private =
                                crate::tools::web_fetch_net::is_local_or_private_url(
                                    &fetch_args.url,
                                );
                            let (pinned_step_id, inner_cursor) =
                                crate::tools::web_fetch_pipeline::parse_step_cursor(
                                    fetch_args.cursor.as_deref(),
                                );

                            let steps_to_try: AppResult<
                                Vec<crate::tools::web_fetch_pipeline::ResolvedFetchStep>,
                            > = if let Some(pin_id) = pinned_step_id {
                                match pipeline.steps.iter().find(|s| s.id == pin_id) {
                                    Some(step) => Ok(vec![step.clone()]),
                                    None => Err(AppError::invalid(
                                        "该分页游标对应的抓取服务已停用或移除，请不传 cursor 重新抓取网页。",
                                    )),
                                }
                            } else if pipeline.steps.is_empty() {
                                Err(AppError::invalid(
                                    "当前未启用任何网页抓取方式，请前往「设置 → 工具与连接 → 网页抓取」至少开启一项。",
                                ))
                            } else {
                                Ok(pipeline.steps.clone())
                            };

                            match steps_to_try {
                                Err(err) => Some(Ok(Err(err))),
                                Ok(steps) => {
                                    let mut last_err: Option<AppError> = None;
                                    let mut attempt_errors: Vec<String> = Vec::new();
                                    let mut skipped_notes: Vec<String> = Vec::new();
                                    let mut result_exec: Option<
                                        Result<AppResult<crate::tools::ToolOutput>, tokio::time::error::Elapsed>,
                                    > = None;
                                    let mut attempted_count = 0usize;

                                    for step in steps {
                                        let is_browser_step = matches!(
                                            step.executor,
                                            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalBrowser
                                        );
                                        if is_browser_step
                                            && (runtime.browser.is_none()
                                                || !runtime
                                                    .enabled_tools
                                                    .iter()
                                                    .any(|t| t == "web.browse"))
                                        {
                                            continue;
                                        }

                                        if let Err(skip_reason) =
                                            crate::tools::web_fetch_pipeline::check_step_eligibility(
                                                &step,
                                                url_is_private,
                                                pipeline.paid_fallback_policy,
                                            )
                                        {
                                            skipped_notes.push(format!(
                                                "{}（{}）",
                                                step.display_name, skip_reason
                                            ));
                                            continue;
                                        }

                                        let is_fallback = attempted_count > 0;
                                        let needs_confirm =
                                            crate::tools::web_fetch_pipeline::step_requires_confirmation(
                                                &step,
                                                pipeline.paid_fallback_policy,
                                                runtime.approval_policy,
                                                is_fallback,
                                            );

                                        if needs_confirm {
                                            if runtime.approval_policy == ToolApprovalPolicy::Deny {
                                                skipped_notes.push(format!(
                                                    "{}（当前权限策略禁止）",
                                                    step.display_name
                                                ));
                                                continue;
                                            }
                                            let tier_label =
                                                crate::tools::web_fetch_pipeline::cost_tier_label(
                                                    step.cost_tier,
                                                );
                                            let prev_err_note = last_err
                                                .as_ref()
                                                .map(|e| {
                                                    format!(
                                                        "上一步失败（{}），",
                                                        safe_summary(&e.message)
                                                    )
                                                })
                                                .unwrap_or_default();

                                            summary.status = ToolCallStatus::AwaitingApproval;
                                            summary.summary = if is_browser_step {
                                                "静态抓取失败，等待确认是否改用内部浏览器重试"
                                                    .into()
                                            } else {
                                                format!(
                                                    "等待确认是否使用 {}（{}）抓取网页",
                                                    step.display_name, tier_label
                                                )
                                            };
                                            persist_tool_summary(
                                                store,
                                                assistant_message_id,
                                                &mut summaries,
                                                summary.clone(),
                                            )?;
                                            emit_tool_status(&mut emit, &summary);

                                            let base_desc = if is_browser_step {
                                                crate::tools::web_browser::descriptor()
                                            } else {
                                                descriptor.clone()
                                            };
                                            let fallback_args_json =
                                                serde_json::json!({ "url": fetch_args.url });
                                            let (mut approval_desc, mut presentation) =
                                                approval_presentation(
                                                    &base_desc,
                                                    &fallback_args_json,
                                                    None,
                                                    runtime.db.as_ref(),
                                                );
                                            approval_desc.target = if is_browser_step {
                                                fetch_args.url.clone()
                                            } else {
                                                format!(
                                                    "{} ({})",
                                                    step.display_name, step.endpoint_display
                                                )
                                            };
                                            presentation.headline = Some(if is_browser_step {
                                                "静态抓取失败，改用内部浏览器重试？".into()
                                            } else {
                                                format!(
                                                    "使用 {}（{}）抓取网页？",
                                                    step.display_name, tier_label
                                                )
                                            });
                                            presentation.outbound_preview =
                                                Some(if is_browser_step {
                                                    format!(
                                                        "{}拟改用内部无痕浏览器重新渲染读取：{}",
                                                        prev_err_note, fetch_args.url
                                                    )
                                                } else {
                                                    format!(
                                                        "{}拟通过「{} · {}」（{}）抓取：{}\n费用说明：{}",
                                                        prev_err_note,
                                                        step.source_label,
                                                        step.display_name,
                                                        tier_label,
                                                        fetch_args.url,
                                                        step.cost_note
                                                    )
                                                });
                                            let decision = runtime
                                                .approvals
                                                .request_with_presentation(
                                                    &context,
                                                    &approval_desc,
                                                    vec!["url".to_owned()],
                                                    presentation,
                                                    &cancel,
                                                    &mut emit,
                                                )
                                                .await;
                                            match decision {
                                                Ok(ToolApprovalDecision::AllowOnce) => {}
                                                Ok(ToolApprovalDecision::Deny) => {
                                                    skipped_notes.push(format!(
                                                        "{}（用户已拒绝）",
                                                        step.display_name
                                                    ));
                                                    continue;
                                                }
                                                Err(_) if cancel.is_cancelled() => {
                                                    cancelled_during_fallback_approval = true;
                                                    result_exec = None;
                                                    break;
                                                }
                                                Err(_) => {
                                                    skipped_notes.push(format!(
                                                        "{}（确认失败）",
                                                        step.display_name
                                                    ));
                                                    continue;
                                                }
                                            }
                                        }

                                        let is_local_http = matches!(
                                            step.executor,
                                            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalHttp
                                        );
                                        if is_fallback || !is_local_http {
                                            summary.status = ToolCallStatus::Running;
                                            summary.summary = if is_fallback && is_browser_step {
                                                "静态抓取失败，正在使用内部浏览器重试…".into()
                                            } else if is_fallback {
                                                format!(
                                                    "上一步失败，正在使用 {} 重试…",
                                                    step.display_name
                                                )
                                            } else {
                                                format!("正在使用 {} 读取网页…", step.display_name)
                                            };
                                            persist_tool_summary(
                                                store,
                                                assistant_message_id,
                                                &mut summaries,
                                                summary.clone(),
                                            )?;
                                            emit_tool_status(&mut emit, &summary);
                                        }

                                        attempted_count += 1;
                                        let step_timeout = match step.executor {
                                            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalHttp => {
                                                descriptor.timeout
                                            }
                                            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalBrowser => {
                                                crate::tools::web_browser::REQUEST_TIMEOUT
                                            }
                                            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(_) => {
                                                crate::tools::web_fetch_providers::REMOTE_FETCH_TIMEOUT
                                            }
                                        };

                                        let step_res = execute_with_web_redirect_approval(
                                            runtime,
                                            &context,
                                            descriptor,
                                            step_timeout,
                                            &cancel,
                                            &mut emit,
                                            |redirect_guard| crate::tools::web_fetch_pipeline::execute_resolved_step_with_redirect_guard(
                                                &step,
                                                &fetch_args,
                                                inner_cursor,
                                                runtime.browser.as_deref(),
                                                cancel.clone(),
                                                Some(redirect_guard),
                                            ),
                                        ).await;

                                        match step_res {
                                            None => {
                                                result_exec = None;
                                                break;
                                            }
                                            Some(Ok(Ok(exec))) => {
                                                pending_web_snapshots.push(exec.snapshot);
                                                result_exec = Some(Ok(Ok(exec.output)));
                                                break;
                                            }
                                            Some(step_failure) => {
                                                let err = match step_failure {
                                                    Err(_elapsed) => AppError::new(
                                                        ErrorKind::Network,
                                                        format!("{} 读取超时", step.display_name),
                                                    ),
                                                    Ok(Err(e)) => e,
                                                    Ok(Ok(_)) => unreachable!(),
                                                };
                                                attempt_errors.push(format!(
                                                    "{}：{}",
                                                    step.display_name,
                                                    safe_summary(&err.message)
                                                ));
                                                let can_continue = crate::tools::web_fetch_pipeline::should_continue_pipeline_fallback(
                                                    &err,
                                                    &cancel,
                                                );
                                                last_err = Some(err);
                                                if !can_continue {
                                                    break;
                                                }
                                            }
                                        }
                                    }

                                    if cancelled_during_fallback_approval || cancel.is_cancelled() {
                                        None
                                    } else if let Some(ok_res) = result_exec {
                                        Some(ok_res)
                                    } else if attempt_errors.len() > 1 {
                                        let kind = last_err
                                            .as_ref()
                                            .map(|e| e.kind)
                                            .unwrap_or(ErrorKind::Network);
                                        let mut msg = format!(
                                            "所有已尝试的网页抓取方式均失败：{}",
                                            attempt_errors.join("；")
                                        );
                                        if !skipped_notes.is_empty() {
                                            msg.push_str(&format!(
                                                "（已跳过：{}）",
                                                skipped_notes.join("、")
                                            ));
                                        }
                                        Some(Ok(Err(AppError::new(kind, msg))))
                                    } else if let Some(err) = last_err {
                                        if skipped_notes.is_empty() {
                                            Some(Ok(Err(err)))
                                        } else {
                                            Some(Ok(Err(AppError::new(
                                                err.kind,
                                                format!(
                                                    "{}（后续已跳过：{}）",
                                                    err.message,
                                                    skipped_notes.join("、")
                                                ),
                                            ))))
                                        }
                                    } else {
                                        let note = if skipped_notes.is_empty() {
                                            "没有可用的网页抓取节点".to_owned()
                                        } else {
                                            format!(
                                                "未能执行网页抓取（已跳过：{}）",
                                                skipped_notes.join("、")
                                            )
                                        };
                                        Some(Ok(Err(AppError::invalid(note))))
                                    }
                                }
                            }
                        }
                    }
                } else if descriptor.name == "web.browse" {
                    let query_check =
                        if let Some(query_text) = arguments.get("query").and_then(Value::as_str) {
                            let excerpt_refs: Vec<&str> = runtime
                                .attachment_excerpts
                                .iter()
                                .map(String::as_str)
                                .collect();
                            crate::attachments::budget::check_search_query_isolated(
                                query_text,
                                &excerpt_refs,
                            )
                        } else {
                            Ok(())
                        };
                    if let Err(err) = query_check {
                        Some(Ok(Err(err)))
                    } else if let Some(browser) = runtime.browser.as_ref() {
                        let browsed = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => None,
                            result = tokio::time::timeout(
                                descriptor.timeout,
                                crate::tools::web_browser::execute_web_browse(
                                    browser.as_ref(),
                                    arguments,
                                    cancel.clone(),
                                ),
                            ) => Some(result),
                        };
                        match browsed {
                            None => None,
                            Some(Err(elapsed)) => Some(Err(elapsed)),
                            Some(Ok(Err(err))) => Some(Ok(Err(err))),
                            Some(Ok(Ok(exec))) => {
                                pending_web_snapshots.extend(exec.snapshots);
                                Some(Ok(Ok(exec.output)))
                            }
                        }
                    } else {
                        Some(Ok(Err(AppError::internal(
                            "当前运行环境未启用内部浏览器引擎，无法执行 web.browse",
                        ))))
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => None,
                        result = tokio::time::timeout(
                            descriptor.timeout,
                            crate::tools::artifact::drafts::ACTIVE.scope(drafts.clone(),registered.execute(context, arguments, cancel.clone())),
                        ) => Some(result),
                    }
                };
                let tool_result = match execution {
                    None => {
                        summary.status = ToolCallStatus::Cancelled;
                        if cancelled_during_fallback_approval {
                            summary.side_effect_committed = false;
                            summary.outcome_uncertain = false;
                            summary.summary = "等待回退授权期间已取消".into();
                        } else {
                            summary.side_effect_committed = true;
                            summary.outcome_uncertain = true;
                            summary.summary = "执行期间已取消，结果不确定".into();
                        }
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        break;
                    }
                    Some(Err(_elapsed)) if is_read_only_builtin_tool(&descriptor.name) => {
                        crate::tools::log_tool_failure(
                            &descriptor.name,
                            None,
                            ToolFailureCategory::Timeout,
                            false,
                        );
                        summary.status = ToolCallStatus::Failed;
                        summary.side_effect_committed = false;
                        summary.outcome_uncertain = false;
                        summary.summary = match descriptor.name.as_str() {
                            "web.search" => "联网检索超时，请稍后再试".into(),
                            "web.fetch" => "网页读取超时，请稍后再试".into(),
                            "web.browse" => "内部浏览器读取超时，请稍后再试".into(),
                            _ => "读取作品超时，请稍后再试".into(),
                        };
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        "Read-only tool timed out without mutating local state; do not fabricate results."
                            .to_owned()
                    }
                    Some(Err(_elapsed)) => {
                        crate::tools::log_tool_failure(
                            &descriptor.name,
                            None,
                            ToolFailureCategory::Timeout,
                            false,
                        );
                        summary.status = ToolCallStatus::Failed;
                        summary.side_effect_committed = true;
                        summary.outcome_uncertain = true;
                        summary.summary = "执行超时，结果不确定".into();
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        "Tool timed out; its side-effect status may be uncertain.".to_owned()
                    }
                    Some(Ok(Err(error))) if artifact && matches!(error.kind,ErrorKind::Invalid|ErrorKind::NotFound) => {
                        if editing && descriptor.name=="artifact.patch" {unfinished_edits.insert(edit_key.clone());}
                        let is_guide = crate::tools::artifact::is_guide_required(&error);
                        crate::tools::log_tool_failure(
                            &descriptor.name,
                            None,
                            if is_guide {
                                ToolFailureCategory::GuideGate
                            } else {
                                ToolFailureCategory::ExecutionError
                            },
                            true,
                        );
                        if !is_guide {
                            rejected_inputs.insert(fingerprint);
                        }
                        let (label,hint)=crate::tools::artifact::feedback(&error);
                        summary.status=ToolCallStatus::Failed;
                        summary.side_effect_committed=false;
                        summary.outcome_uncertain=false;
                        summary.summary=label.into();
                        persist_tool_summary(store,assistant_message_id,&mut summaries,summary.clone())?;
                        emit_tool_status(&mut emit,&summary);
                        hint
                    }
                    Some(Ok(Err(error))) if is_read_only_builtin_tool(&descriptor.name) => {
                        let cat = match error.kind {
                            ErrorKind::Network | ErrorKind::Auth | ErrorKind::RateLimit | ErrorKind::Provider => {
                                ToolFailureCategory::UpstreamError
                            }
                            _ => ToolFailureCategory::ExecutionError,
                        };
                        crate::tools::log_tool_failure(&descriptor.name, None, cat, true);
                        let (label, model_msg) =
                            read_only_tool_failure_feedback(&descriptor.name, &error);
                        summary.status = ToolCallStatus::Failed;
                        summary.side_effect_committed = false;
                        summary.outcome_uncertain = false;
                        summary.summary = label;
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        model_msg
                    }
                    Some(Ok(Err(error))) => {
                        let cat = match error.kind {
                            ErrorKind::Network | ErrorKind::Auth | ErrorKind::RateLimit | ErrorKind::Provider => {
                                ToolFailureCategory::UpstreamError
                            }
                            _ => ToolFailureCategory::ExecutionError,
                        };
                        crate::tools::log_tool_failure(&descriptor.name, None, cat, true);
                        summary.status = ToolCallStatus::Failed;
                        summary.side_effect_committed = true;
                        summary.outcome_uncertain = true;
                        let is_mcp_recoverable = descriptor.name.starts_with("mcp.")
                            && matches!(
                                error.kind,
                                ErrorKind::Invalid | ErrorKind::Provider | ErrorKind::Network
                            );
                        summary.summary = if is_mcp_recoverable {
                            safe_summary(&error.message)
                        } else {
                            "执行失败，结果不确定".into()
                        };
                        persist_tool_summary(
                            store,
                            assistant_message_id,
                            &mut summaries,
                            summary.clone(),
                        )?;
                        emit_tool_status(&mut emit, &summary);
                        if is_mcp_recoverable {
                            let sanitized: String = error
                                .message
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(512)
                                .collect();
                            format!(
                                "External MCP tool reported an error (untrusted detail, side-effect status may be uncertain): {sanitized}. Adjust arguments if appropriate or inform the user without fabricating results."
                            )
                        } else {
                            "Tool failed; do not assume its side effect was absent.".to_owned()
                        }
                    }
                    Some(Ok(Ok(output))) => {
                        consecutive_validation_failures = 0;
                        if editing {
                            unfinished_edits.remove(&edit_key);
                            unfinished_edits.remove(&(descriptor.name.clone(),String::new()));
                        }
                        if output.artifact_operation.as_deref()==Some("draft"){
                            emit(drafts.event(output.artifact_id.as_deref().unwrap_or_default())?);
                        }
                        // A targeted edit committed as a pending proposal (not a new version) must
                        // notify the artifact panel so the proposal card appears without a reload.
                        if let Some(event) = proposal_created_event(&runtime.conversation_id, &output) {
                            emit(event);
                        }
                        if descriptor.name == "memory.propose" {
                            if let Ok(parsed) = serde_json::from_str::<Value>(&output.content) {
                                if let Some(prop_val) = parsed.get("proposal") {
                                    if let Ok(proposal) = serde_json::from_value::<
                                        crate::contract::MemoryProposal,
                                    >(prop_val.clone())
                                    {
                                        emit(ChatEvent::MemoryProposalCreated { proposal });
                                    }
                                }
                            }
                        }
                        if matches!(descriptor.name.as_str(), "task.plan" | "task.update") {
                            if let Ok(parsed) = serde_json::from_str::<Value>(&output.content) {
                                if let Some(task_val) = parsed.get("task") {
                                    if let Ok(task) = serde_json::from_value::<
                                        crate::contract::ConversationTask,
                                    >(task_val.clone())
                                    {
                                        emit(ChatEvent::TaskProgressUpdated { task });
                                    }
                                }
                            }
                        }
                        summary.side_effect_committed = output.side_effect_committed;
                        summary.artifact_id = output.artifact_id;
                        summary.artifact_version_id = output.artifact_version_id;
                        summary.artifact_title = output.artifact_title;
                        summary.artifact_type = output.artifact_type;
                        summary.artifact_operation = output.artifact_operation;
                        summary.compute_result = output.compute_result;
                        if output.content.len() > descriptor.max_result_bytes {
                            let read_only = is_read_only_builtin_tool(&descriptor.name);
                            summary.status = ToolCallStatus::Failed;
                            summary.side_effect_committed = !read_only;
                            summary.outcome_uncertain = !read_only;
                            summary.summary = if read_only {
                                "返回内容超出大小限制".into()
                            } else {
                                "返回内容超出大小限制，结果不确定".into()
                            };
                            persist_tool_summary(
                                store,
                                assistant_message_id,
                                &mut summaries,
                                summary.clone(),
                            )?;
                            emit_tool_status(&mut emit, &summary);
                            "Tool result exceeded the configured size limit.".to_owned()
                        } else {
                            summary.status = ToolCallStatus::Completed;
                            summary.outcome_uncertain = false;
                            summary.summary = safe_summary(&output.summary);
                            let mut response = output.content;
                            if !pending_web_snapshots.is_empty() {
                                if let Some(db) = runtime.db.as_ref() {
                                    let labels = persist_web_fetch_sources_and_emit(
                                        db,
                                        assistant_message_id,
                                        &pending_web_snapshots,
                                        &mut emit,
                                    );
                                    if !labels.is_empty() {
                                        response =
                                            format!("[来源标记: {}]\n{response}", labels.join(", "));
                                    }
                                }
                            }
                            persist_tool_summary(
                                store,
                                assistant_message_id,
                                &mut summaries,
                                summary.clone(),
                            )?;
                            emit_tool_status(&mut emit, &summary);
                            response
                        }
                    }
                };
                request
                    .messages
                    .push(tool_result_message(&call, &tool_result));
                if cancel.is_cancelled() {
                    break;
                }
            }
            if cancel.is_cancelled() {
                break;
            }
            trim_context(&mut request, runtime.context_budget_tokens, &[])?;
        }
        Ok(())
    }
    .await;

    let result = match result {
        Err(error) => Err(decorate_tool_rejection_error(error, !request.tools.is_empty())),
        Ok(()) => async {
        if cancel.is_cancelled(){return Ok(())}
        let Some(runtime) = tool_runtime.as_ref() else {
            return Ok(());
        };
        let titles = drafts.titles()?;
        if !titles.is_empty() && runtime.approval_policy == ToolApprovalPolicy::Ask {
            // Drafts are in-memory previews with no side effect; ask once before saving them.
            let descriptor = ToolDescriptor {
                name: "artifact.commit".into(),
                description: "Save the composition changes staged in this turn".into(),
                input_schema: serde_json::json!({"type":"object","properties":{},"additionalProperties":false}),
                permission: "写入本地作品新版本".into(),
                target: "Local artifacts in the current conversation".into(),
                outbound_fields: Vec::new(),
                result_destination: "Saved locally; a short status is returned to the current model".into(),
                timeout: Duration::from_secs(15),
                max_result_bytes: 16 * 1024,
            };
            let headline = if titles.len() == 1 {
                format!("保存《{}》？", titles[0])
            } else {
                format!("保存 {} 件作品的修改？", titles.len())
            };
            let presentation = ApprovalPresentation {
                headline: Some(headline),
                recipient: Some("仅保存在当前会话的本地工作区".into()),
                outbound_preview: Some("不向外发送任何内容".into()),
                cost_hint: Some("每件作品新增一个历史版本，原有版本可随时恢复".into()),
                risk_note: Some("右侧预览即为将要保存的内容".into()),
            };
            let context = drafts.first_context()?;
            let decision = runtime
                .approvals
                .request_with_presentation(&context, &descriptor, Vec::new(), presentation, &cancel, &mut emit)
                .await;
            match decision {
                Err(_) if cancel.is_cancelled() => return Ok(()),
                Err(error) => return Err(error),
                Ok(ToolApprovalDecision::Deny) => {
                    drafts.discard()?;
                    let draft_calls: Vec<String> = summaries
                        .iter()
                        .filter(|x| x.artifact_operation.as_deref() == Some("draft"))
                        .map(|x| x.call_id.clone())
                        .collect();
                    for call_id in draft_calls {
                        let Some(mut entry) = summaries.iter().find(|x| x.call_id == call_id).cloned() else {
                            continue;
                        };
                        entry.status = ToolCallStatus::Rejected;
                        entry.side_effect_committed = false;
                        entry.outcome_uncertain = false;
                        entry.summary = "用户未批准保存，草稿已放弃".into();
                        persist_tool_summary(store, assistant_message_id, &mut summaries, entry.clone())?;
                        emit_tool_status(&mut emit, &entry);
                    }
                    return Ok(());
                }
                Ok(_) => {}
            }
        }
        // Each draft commits on its own so one stale base version cannot discard the others.
        let mut failures = Vec::new();
        for outcome in drafts.commit(&cancel)? {
            let Some(mut entry) = summaries.iter().find(|x| x.call_id == outcome.context.call_id).cloned() else {
                continue;
            };
            match outcome.result {
                Ok(committed) => {
                    let doc = committed.document;
                    entry.artifact_id = Some(doc.id.clone());
                    entry.artifact_version_id = Some(doc.version_id.clone());
                    entry.artifact_title = Some(doc.title.clone());
                    entry.artifact_operation = Some(if committed.created { "create" } else { "update" }.into());
                    entry.side_effect_committed = true;
                    entry.summary = if committed.unchanged {
                        format!("「{}」内容没有变化", doc.title)
                    } else {
                        format!("已保存「{}」", doc.title)
                    };
                }
                Err(error) => {
                    let (label, _) = crate::tools::artifact::feedback(&error);
                    entry.status = ToolCallStatus::Failed;
                    entry.side_effect_committed = false;
                    entry.outcome_uncertain = false;
                    entry.summary = format!("「{}」未保存：{}", outcome.title, label);
                    failures.push(format!("「{}」{}", outcome.title, label.trim_end_matches('。')));
                }
            }
            persist_tool_summary(store, assistant_message_id, &mut summaries, entry.clone())?;
            emit_tool_status(&mut emit, &entry);
        }
        if !failures.is_empty() {
            return Err(AppError::invalid(format!("部分修改没有保存：{}。可以让 AI 按最新内容重试。", failures.join("；"))));
        }
        if !unfinished_edits.is_empty() {
            return Err(AppError::invalid("有些内容还没整理好，这次修改没有保存。请重试。"));
        }
        Ok(())
        }.await,
    };
    let (mut status, mut error) = match result {
        Err(error) => (MessageStatus::Error, Some(error)),
        Ok(()) if cancel.is_cancelled() => (MessageStatus::Cancelled, None),
        Ok(()) => (MessageStatus::Done, None),
    };
    let saved = store.save_final_with_reasoning(
        assistant_message_id,
        &content,
        if reasoning_content.is_empty() {
            None
        } else {
            Some(reasoning_content.as_str())
        },
        &blocks,
        status,
        total_usage.as_ref(),
        error.as_ref(),
    );
    if let Err(save_error) = saved {
        status = MessageStatus::Error;
        if error.is_none() {
            error = Some(save_error);
        }
    }
    if let Some(runtime) = tool_runtime.as_ref() {
        if let Some(db) = runtime.db.as_ref() {
            if let Ok(conn) = db.lock() {
                if let Ok(Some(task)) = repo::task_progress::mark_request_finished(
                    &conn,
                    &runtime.conversation_id,
                    &runtime.request_id,
                    status == MessageStatus::Cancelled,
                    status == MessageStatus::Error,
                ) {
                    emit(ChatEvent::TaskProgressUpdated { task });
                }
            }
        }
    }
    match error.as_ref() {
        Some(error) => emit(ChatEvent::Error { error: error.clone() }),
        None => emit(ChatEvent::Done),
    }
    StreamOutcome {
        status,
        content,
        usage: total_usage,
        error,
    }
}

/// Enriches a provider error when a request carried tool definitions and the server
/// explicitly rejected tool/function-calling parameters. Never retries or re-sends,
/// and leaves Auth (401/403), RateLimit (429), and Network/timeout errors untouched.
fn decorate_tool_rejection_error(error: AppError, sent_tools: bool) -> AppError {
    if !sent_tools || error.kind != ErrorKind::Provider {
        return error;
    }
    if !looks_like_tool_param_rejection(&error.message) {
        return error;
    }
    AppError::new(
        ErrorKind::Provider,
        format!(
            "当前模型或端点拒绝了工具调用参数，请在输入栏将工具设为拒绝、在设置中关闭工具，或切换支持工具的模型。原始错误：{}",
            error.message
        ),
    )
}

fn looks_like_tool_param_rejection(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let mentions_tools = lower.contains("tool")
        || lower.contains("function calling")
        || lower.contains("function_calling")
        || lower.contains("function_declarations")
        || lower.contains("functions")
        || message.contains("工具");
    if !mentions_tools {
        return false;
    }
    lower.contains("not support")
        || lower.contains("unsupported")
        || lower.contains("doesn't support")
        || lower.contains("does not support")
        || lower.contains("not enabled")
        || lower.contains("unknown field")
        || lower.contains("unknown parameter")
        || lower.contains("unrecognized")
        || lower.contains("invalid parameter")
        || lower.contains("cannot be used")
        || lower.contains("not allowed")
        || message.contains("不支持")
}

fn append_thinking_block(blocks: &mut Vec<MessageBlock>, delta: &str) -> bool {
    if let Some(MessageBlock::Thinking { text }) = blocks.last_mut() {
        text.push_str(delta);
        false
    } else {
        blocks.push(MessageBlock::Thinking {
            text: delta.to_owned(),
        });
        true
    }
}

fn append_text_block(blocks: &mut Vec<MessageBlock>, delta: &str) {
    if let Some(MessageBlock::Text { text }) = blocks.last_mut() {
        text.push_str(delta);
    } else {
        blocks.push(MessageBlock::Text {
            text: delta.to_owned(),
        });
    }
}

fn append_tool_call_block(blocks: &mut Vec<MessageBlock>, call_id: &str) {
    let exists = blocks
        .iter()
        .any(|b| matches!(b, MessageBlock::ToolCall { call_id: id } if id == call_id));
    if !exists {
        blocks.push(MessageBlock::ToolCall {
            call_id: call_id.to_owned(),
        });
    }
}

fn add_usage(previous: Option<Usage>, current: Usage) -> Usage {
    let previous = previous.unwrap_or_default();
    let reasoning_tokens = match (previous.reasoning_tokens, current.reasoning_tokens) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    Usage {
        input_tokens: previous.input_tokens.saturating_add(current.input_tokens),
        output_tokens: previous.output_tokens.saturating_add(current.output_tokens),
        reasoning_tokens,
        duration_ms: None,
        tps: None,
    }
}

/// Minimum generation duration (ms) before emitting `duration_ms` and `tps`,
/// preventing absurdly huge TPS on sub-10ms synthetic or instant cached responses.
const MIN_TPS_DURATION_MS: u64 = 10;

fn attach_generation_metrics(usage: &mut Usage, generation_duration: Duration) {
    let ms = generation_duration.as_millis() as u64;
    if ms < MIN_TPS_DURATION_MS {
        usage.duration_ms = None;
        usage.tps = None;
        return;
    }
    usage.duration_ms = Some(ms);
    if usage.output_tokens > 0 {
        let raw_tps = (usage.output_tokens as f64) / (ms as f64 / 1000.0);
        usage.tps = Some((raw_tps * 10.0).round() / 10.0);
    } else {
        usage.tps = None;
    }
}

fn approval_presentation(
    descriptor: &ToolDescriptor,
    arguments: &Value,
    pinned_search: Option<&PinnedSearchProvider>,
    db: Option<&Arc<Mutex<Connection>>>,
) -> (ToolDescriptor, ApprovalPresentation) {
    let mut displayed = descriptor.clone();
    let mut presentation = ApprovalPresentation::default();

    match descriptor.name.as_str() {
        "web.search" => {
            let query = arguments
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(512)
                .collect::<String>();
            let (provider_name, endpoint_url, host) = match pinned_search {
                Some(p) => (
                    p.name.clone(),
                    web_search::endpoint_for(p.kind).to_owned(),
                    web_search::host_for(p.kind).to_owned(),
                ),
                None => (
                    "未绑定搜索服务".to_owned(),
                    "未绑定搜索服务".to_owned(),
                    "未绑定搜索服务".to_owned(),
                ),
            };
            displayed.target = endpoint_url;
            displayed.description = format!("Actual query to send to {provider_name}: {query}");
            presentation.headline = Some(format!("用 {provider_name} 搜索「{query}」？"));
            presentation.recipient = Some(format!("{provider_name}（{host}）"));
            presentation.outbound_preview = Some(format!("检索词：{query}"));
            presentation.cost_hint = Some("可能消耗 1 次搜索额度（按你的服务商计费）".into());
            presentation.risk_note = Some("仅发送上述检索词及可选语言/时间/条数限制，不发送对话历史或密钥。".into());
        }
        "artifact.create" => {
            let title = arguments
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("未命名作品");
            presentation.headline = Some(format!("创建作品《{title}》？"));
            presentation.recipient = Some("仅保存在当前会话的本地工作区".into());
            presentation.outbound_preview = Some("不向外发送任何内容".into());
        }
        "artifact.update" | "artifact.patch" => {
            let real_title = arguments
                .get("artifactId")
                .and_then(Value::as_str)
                .and_then(|aid| {
                    db?.lock().ok()?.query_row(
                        "SELECT title FROM artifacts WHERE id = ?1",
                        [aid],
                        |r| r.get::<_, String>(0),
                    )
                    .ok()
                });
            let display_title = real_title
                .as_deref()
                .or_else(|| arguments.get("title").and_then(Value::as_str))
                .unwrap_or("当前作品");
            presentation.headline = Some(format!("更新《{display_title}》并保留上一版？"));
            presentation.recipient = Some("仅保存在当前会话的本地工作区".into());
            presentation.outbound_preview = Some("不向外发送任何内容".into());
            presentation.cost_hint = Some("会新增一个历史版本，原有版本可随时恢复".into());
        }
        "artifact.read" => {
            let real_title = arguments
                .get("artifactId")
                .and_then(Value::as_str)
                .and_then(|aid| {
                    db?.lock().ok()?.query_row(
                        "SELECT title FROM artifacts WHERE id = ?1",
                        [aid],
                        |r| r.get::<_, String>(0),
                    )
                    .ok()
                });
            let display_title = real_title.as_deref().unwrap_or("指定作品");
            presentation.headline = Some(format!("读取作品《{display_title}》？"));
            presentation.recipient = Some("仅限本地数据；内容将发送给当前模型用于本轮回复".into());
        }
        "artifact.list" => {
            presentation.headline = Some("查看当前会话的作品列表？".into());
            presentation.recipient = Some("仅限本地作品标题与类型；列表将发送给当前模型".into());
        }
        "web.fetch" => {
            let url = arguments
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            displayed.target = url.to_owned();
            presentation.headline = Some("读取指定网页正文？".into());
            presentation.recipient = Some(url.to_owned());
            presentation.outbound_preview = Some(format!("HTTP/HTTPS GET：{url}"));
            presentation.risk_note = Some(
                "可访问公开网页、本机和内网 HTTP/HTTPS 地址；跨站重定向将重新确认，内网/本机 URL 不发送给公网云抓取服务。不转发 Cookie 或授权头；网页内容视为不可信数据。".into(),
            );
        }
        "web.browse" => {
            if let Some(query) = arguments
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let engine = arguments
                    .get("engine")
                    .and_then(Value::as_str)
                    .unwrap_or("bing");
                displayed.target = format!("内部浏览器搜索 ({engine})");
                presentation.headline = Some("使用内部浏览器按关键词检索？".into());
                presentation.recipient = Some(format!("内部无痕浏览器 → {engine}"));
                presentation.outbound_preview = Some(format!("检索关键词：{query}"));
                presentation.risk_note = Some(
                    "将在隐藏的无痕浏览器窗口中加载搜索引擎页面并执行页面脚本；不共享主应用 Cookie 或凭据，不绕过人机验证，返回内容视为不可信数据。".into(),
                );
            } else {
                let url = arguments
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                displayed.target = url.to_owned();
                presentation.headline = Some("使用内部浏览器渲染读取网页？".into());
                presentation.recipient = Some(url.to_owned());
                presentation.outbound_preview = Some(format!("内部无痕浏览器访问：{url}"));
                presentation.risk_note = Some(
                    "可访问公开网页、本机和内网 HTTP/HTTPS 地址，将执行页面 JavaScript；跨站导航会中止，须确认目标后重新读取。窗口无任何应用 IPC 权限、不共享主应用 Cookie 或凭据，不绕过人机验证，返回内容视为不可信数据。".into(),
                );
            }
        }
        "python.exec" => {
            let code = arguments
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let preview: String = code.chars().take(600).collect();
            let input_label = arguments
                .get("inputLabel")
                .and_then(Value::as_str)
                .unwrap_or("无额外输入数据");
            presentation.headline = Some("在隔离沙箱中运行 Python 计算？".into());
            presentation.recipient = Some("本机 WASM Python 隔离沙箱（无网络、无文件系统、无环境变量）".into());
            presentation.outbound_preview = Some(format!("输入范围：{input_label}\n\n{preview}"));
            presentation.risk_note = Some(
                "每次执行均为全新隔离实例，受时间、内存与输出上限约束；可在输入框将工具权限切为「自动允许」以免每次确认。".into(),
            );
        }
        "attachment.read_authorized" => {
            let asset_id = arguments
                .get("assetId")
                .and_then(Value::as_str)
                .unwrap_or("指定附件");
            presentation.headline = Some("读取已授权的本地附件切片？".into());
            presentation.recipient = Some("仅限当前会话/项目已授权的本地文件；所选片段将发送给当前模型".into());
            presentation.outbound_preview = Some(format!("附件 ID：{asset_id}"));
        }
        "conversation.search" => {
            let query = arguments
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope_label = match arguments.get("scope").and_then(Value::as_str) {
                Some("project") => "仅当前项目",
                _ => "全部非无痕历史会话",
            };
            let include_archived = arguments
                .get("includeArchived")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let archive_note = if include_archived {
                "含已归档会话"
            } else {
                "仅活跃会话"
            };
            presentation.headline = Some("检索本地历史会话？".into());
            presentation.recipient = Some(
                "仅读取本机非无痕历史会话（无痕会话已自动排除）；命中摘要将发送给当前模型".into(),
            );
            presentation.outbound_preview = Some(format!(
                "检索词：{query}\n范围：{scope_label}（{archive_note}）"
            ));
        }
        "conversation.read" => {
            let conv_id = arguments
                .get("conversationId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let conv_meta = db.and_then(|lock| {
                let conn = lock.lock().ok()?;
                conn.query_row(
                    "SELECT title, archived FROM conversations
                     WHERE id = ?1
                       AND NOT EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = conversations.id)",
                    [conv_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .ok()
            });
            let display_title = match conv_meta {
                Some((title, true)) => format!("《{title}》（已归档）"),
                Some((title, false)) => format!("《{title}》"),
                None => "指定历史会话".to_owned(),
            };
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(12);
            presentation.headline = Some(format!("读取历史会话 {display_title}？"));
            presentation.recipient = Some(
                "仅读取本机非无痕历史会话消息；所选片段将发送给当前模型用于本轮回复".into(),
            );
            presentation.outbound_preview = Some(format!("目标会话：{display_title}（最多 {limit} 条消息）"));
        }
        "memory.propose" => {
            presentation.headline = Some("生成待确认的记忆建议？".into());
            presentation.recipient = Some("仅写入待确认队列，经你点击确认前不会保存为长期记忆".into());
        }
        "task.plan" => {
            presentation.headline = Some("创建任务进度清单？".into());
            presentation.recipient = Some("仅保存在当前会话本地状态".into());
        }
        "task.update" => {
            presentation.headline = Some("更新任务进度状态？".into());
            presentation.recipient = Some("仅保存在当前会话本地状态".into());
        }
        name if name.starts_with("mcp.") => {
            presentation.headline = Some(format!("调用外部工具「{name}」？"));
            presentation.recipient = Some(descriptor.target.clone());
            let preview = crate::privacy::redact_value(arguments);
            presentation.outbound_preview = Some(serde_json::to_string_pretty(&preview)
                .unwrap_or_else(|_| "参数无法展示".into()).chars().take(4000).collect());
            presentation.risk_note = Some(
                "外部 MCP 工具的实际副作用未知，不能假定为安全只读；执行结果将返回给当前模型。".into(),
            );
        }
        _ => {}
    }

    (displayed, presentation)
}

#[cfg(test)]
fn approval_descriptor(descriptor: &ToolDescriptor, arguments: &Value) -> ToolDescriptor {
    approval_presentation(descriptor, arguments, None, None).0
}

async fn execute_with_web_redirect_approval<F, Fut, T>(
    runtime: &ToolRunContext,
    context: &ToolContext,
    descriptor: &ToolDescriptor,
    step_timeout: Duration,
    cancel: &CancellationToken,
    emit: &mut (impl FnMut(ChatEvent) + Send),
    run_step: F,
) -> Option<Result<AppResult<T>, ()>>
where
    F: FnOnce(crate::tools::web_fetch_net::CrossOriginGuard) -> Fut,
    Fut: std::future::Future<Output = AppResult<T>>,
{
    let (req_tx, mut req_rx) = tokio::sync::mpsc::unbounded_channel::<(
        String,
        String,
        tokio::sync::oneshot::Sender<AppResult<()>>,
    )>();
    let redirect_guard: crate::tools::web_fetch_net::CrossOriginGuard =
        Arc::new(move |from, to| {
            let tx = req_tx.clone();
            Box::pin(async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send((from, to, reply_tx))
                    .map_err(|_| AppError::new(ErrorKind::Network, "网页读取已取消"))?;
                reply_rx
                    .await
                    .unwrap_or_else(|_| Err(AppError::new(ErrorKind::Network, "网页读取已取消")))
            })
        });

    let step_fut = run_step(redirect_guard);
    tokio::pin!(step_fut);
    let mut deadline = tokio::time::Instant::now() + step_timeout;

    loop {
        let sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(sleep);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            res = &mut step_fut => return Some(Ok(res)),
            Some((from_url, to_url, reply_tx)) = req_rx.recv() => {
                let approval_started = tokio::time::Instant::now();
                let target_origin = url::Url::parse(&to_url)
                    .ok()
                    .map(|u| u.origin().ascii_serialization())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| to_url.clone());
                let decision = match runtime.approval_policy {
                    ToolApprovalPolicy::Allow => Ok(ToolApprovalDecision::AllowOnce),
                    ToolApprovalPolicy::Deny => Ok(ToolApprovalDecision::Deny),
                    ToolApprovalPolicy::Ask => {
                        let mut approval_desc = descriptor.clone();
                        approval_desc.target = to_url.clone();
                        approval_desc.description =
                            format!("网页从 {from_url} 跨站重定向至 {to_url}");
                        let presentation = ApprovalPresentation {
                            headline: Some(format!("允许跨站重定向到 {target_origin}？")),
                            recipient: Some(target_origin.clone()),
                            outbound_preview: Some(format!(
                                "原地址：{from_url}\n目标地址：{to_url}"
                            )),
                            cost_hint: None,
                            risk_note: Some(
                                "原网页返回了指向其他站点的重定向响应；仅在你信任该目标站点时允许继续读取。不转发 Cookie 或授权头。"
                                    .into(),
                            ),
                        };
                        runtime
                            .approvals
                            .request_with_presentation(
                                context,
                                &approval_desc,
                                vec!["url".to_owned()],
                                presentation,
                                cancel,
                                &mut *emit,
                            )
                            .await
                    }
                };
                // 审批思考时间不消耗网络 I/O 超时预算，与 web_fetch_net::fetch_with_policy 保持一致
                deadline += approval_started.elapsed();
                match decision {
                    Ok(ToolApprovalDecision::AllowOnce) => {
                        let _ = reply_tx.send(Ok(()));
                    }
                    Ok(ToolApprovalDecision::Deny) => {
                        let _ = reply_tx.send(Err(AppError::invalid(format!(
                            "用户已拒绝跨站重定向到 {target_origin}"
                        ))));
                    }
                    Err(_) if cancel.is_cancelled() => return None,
                    Err(err) => {
                        let _ = reply_tx.send(Err(AppError::invalid(format!(
                            "跨站重定向确认失败：{}",
                            err.message
                        ))));
                    }
                }
            }
            _ = &mut sleep => return Some(Err(())),
        }
    }
}

fn turn_calls_for_history(validated: &[PreparedToolCall]) -> Vec<ToolCall> {
    validated
        .iter()
        .map(|prepared| prepared.history_call().clone())
        .collect()
}

fn tool_result_message(call: &ToolCall, content: &str) -> ChatMessage {
    ChatMessage {
        role: MessageRole::Tool,
        content: content.to_owned(),
        tool_calls: Vec::new(),
        tool_call_id: Some(call.id.clone()),
        tool_call_name: Some(call.name.clone()),
        images: Vec::new(),
    }
}

fn is_read_only_builtin_tool(name: &str) -> bool {
    matches!(
        name,
        "artifact.guide"
            | "artifact.list"
            | "artifact.read"
            | "web.search"
            | "web.fetch"
            | "web.browse"
            | "attachment.read_authorized"
            | "conversation.search"
            | "conversation.read"
            | "memory.propose"
            | "task.plan"
            | "task.update"
            | "python.exec"
    )
}

fn read_only_tool_failure_feedback(tool_name: &str, error: &AppError) -> (String, String) {
    let summary = match (tool_name, error.kind) {
        ("web.search", ErrorKind::Auth) => "搜索服务认证失败，请检查密钥设置".to_owned(),
        ("web.search", ErrorKind::RateLimit) => "搜索请求过于频繁，请稍后再试".to_owned(),
        ("web.search", ErrorKind::Network) => "搜索请求网络异常，请稍后再试".to_owned(),
        ("web.search", ErrorKind::Invalid) => safe_summary(&error.message),
        ("web.search", _) => "联网检索暂时不可用".to_owned(),
        ("web.fetch", ErrorKind::Network) => "网页抓取网络异常，请稍后再试".to_owned(),
        ("web.fetch", ErrorKind::Invalid) => safe_summary(&error.message),
        ("web.fetch", _) => "无法读取该网页正文".to_owned(),
        ("web.browse", ErrorKind::Auth) => "目标网页触发人机验证或访问限制".to_owned(),
        ("web.browse", ErrorKind::Network) => "内部浏览器读取网络异常，请稍后再试".to_owned(),
        ("web.browse", ErrorKind::Invalid) => safe_summary(&error.message),
        ("web.browse", _) => "内部浏览器未能读取该页面".to_owned(),
        ("python.exec", _) => safe_summary(&error.message),
        ("attachment.read_authorized", ErrorKind::NotFound) => "找不到指定的已授权附件".to_owned(),
        ("attachment.read_authorized", _) => safe_summary(&error.message),
        ("conversation.search", _) => safe_summary(&error.message),
        ("conversation.read", ErrorKind::NotFound) => "找不到指定的历史会话".to_owned(),
        ("conversation.read", _) => safe_summary(&error.message),
        ("memory.propose", _) => safe_summary(&error.message),
        ("task.plan", _) => safe_summary(&error.message),
        ("task.update", _) => safe_summary(&error.message),
        ("artifact.list" | "artifact.read", ErrorKind::NotFound) => {
            "找不到要查看的作品".to_owned()
        }
        ("artifact.list" | "artifact.read", _) => "暂时无法读取作品".to_owned(),
        _ => "工具执行失败".to_owned(),
    };
    let model_msg = match (tool_name, error.kind) {
        ("web.search", ErrorKind::Auth) => {
            "Web search failed due to authentication error; do not retry with the same credentials."
                .to_owned()
        }
        ("web.search", ErrorKind::RateLimit) => {
            "Web search was rate-limited; answer without web search or ask the user to retry later."
                .to_owned()
        }
        ("web.search", ErrorKind::Network) => {
            "Web search failed due to a network error; answer with available context or explain that live search is unavailable."
                .to_owned()
        }
        ("web.search", ErrorKind::Invalid) => format!(
            "Web search rejected the request ({}).",
            safe_summary(&error.message)
        ),
        ("web.search", _) => {
            "Web search provider returned an error; do not fabricate search results.".to_owned()
        }
        ("web.fetch", _) => format!(
            "Web fetch failed ({}). You may try web.browse if the URL requires JavaScript rendering, or report the limitation honestly. Do NOT present search snippets as fetched full-page text.",
            safe_summary(&error.message)
        ),
        ("web.browse", _) => format!(
            "Internal browser retrieval failed ({}). Do NOT fabricate webpage or search content, and do NOT attempt to bypass verification gates.",
            safe_summary(&error.message)
        ),
        ("python.exec", _) => format!(
            "Isolated Python execution failed ({}). Do NOT claim the calculation is verified.",
            safe_summary(&error.message)
        ),
        ("attachment.read_authorized", _) => format!(
            "Authorized attachment read failed ({}). Do not assume file contents.",
            safe_summary(&error.message)
        ),
        ("conversation.search", _) => format!(
            "Conversation history search failed ({}). Do not fabricate prior discussions.",
            safe_summary(&error.message)
        ),
        ("conversation.read", _) => format!(
            "Conversation history read failed ({}). Do not fabricate prior conversation contents.",
            safe_summary(&error.message)
        ),
        ("memory.propose", _) => format!(
            "Memory proposal rejected ({}).",
            safe_summary(&error.message)
        ),
        ("task.plan", _) => format!(
            "Task plan rejected ({}).",
            safe_summary(&error.message)
        ),
        ("task.update", _) => format!(
            "Task update rejected ({}).",
            safe_summary(&error.message)
        ),
        ("artifact.list" | "artifact.read", _) => {
            "Failed to read local artifact; do not assume its contents.".to_owned()
        }
        _ => "Read-only tool failed; no local or external write occurred.".to_owned(),
    };
    (summary, model_msg)
}

fn persist_web_fetch_sources_and_emit(
    db: &Arc<Mutex<Connection>>,
    assistant_message_id: &str,
    snapshots: &[crate::tools::web_fetch::WebFetchSnapshotData],
    emit: &mut impl FnMut(ChatEvent),
) -> Vec<String> {
    let Ok(conn) = db.lock() else {
        return Vec::new();
    };
    let existing = crate::citations::binding::list_message_sources(&conn, assistant_message_id)
        .unwrap_or_default();
    let mut next_index = existing
        .iter()
        .filter_map(|s| s.local_label.strip_prefix('B')?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let base_position = existing.len() as i64;
    let mut drafts = Vec::new();
    let mut labels = Vec::new();

    for (offset, snap) in snapshots.iter().enumerate() {
        let label = format!("B{next_index}");
        next_index += 1;
        let origin_prefix = if snap.origin_prefix.trim().is_empty() {
            "web_fetch"
        } else {
            snap.origin_prefix.as_str()
        };
        let origin_key = format!(
            "{origin_prefix}:{}:{}",
            snap.canonical_url, snap.content_version
        );
        let snapshot_input = crate::citations::SourceSnapshotInput {
            kind: crate::citations::SourceKind::Web,
            origin_key: Some(origin_key),
            title: snap.title.clone(),
            safe_url: Some(snap.final_url.clone()),
            canonical_url: Some(snap.canonical_url.clone()),
            domain: Some(snap.domain.clone()),
            retrieved_at: snap.retrieved_at,
            published_at: None,
            provider_id: None,
            provider_display_name: snap
                .provider_display_name
                .clone()
                .or_else(|| Some("网页正文抓取".to_owned())),
            provider_kind: None,
            batch_id: None,
            run_id: None,
            query_text: snap.query_text.clone(),
            snippet: snap.snippet.clone(),
            snippet_basis: snap.snippet_basis,
            supports_facts: snap.snippet_basis != crate::contract::SnippetBasis::LinkLeadOnly,
            asset_id: None,
            asset_sha256: None,
            asset_name: None,
            locator: None,
            warnings: snap.warnings.clone(),
            duplicate_of_source_id: None,
            republication_of_source_id: None,
        };
        if let Ok(stored) =
            crate::citations::binding::insert_source_snapshot(&conn, &snapshot_input)
        {
            drafts.push(crate::citations::SourceBindingDraft {
                source_id: stored.id,
                local_label: label.clone(),
                label_group: crate::citations::CitationLabelGroup::AutoBatch,
                position: Some(base_position + offset as i64),
                anchor: None,
            });
            labels.push(label);
        }
    }

    if !drafts.is_empty() {
        if let Ok(updated) =
            crate::citations::binding::bind_sources_to_message(&conn, assistant_message_id, &drafts)
        {
            emit(ChatEvent::SourcesUpdated {
                message_id: assistant_message_id.to_owned(),
                sources: updated,
            });
        }
    }
    labels
}

fn safe_summary(value: &str) -> String {
    let mut output = value
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_TOOL_SUMMARY_CHARS)
        .collect::<String>();
    if output.is_empty() {
        output = "Tool completed".into();
    }
    output
}

fn persist_tool_summary(
    store: &dyn ReplyStore,
    message_id: &str,
    calls: &mut Vec<ToolCallSummary>,
    summary: ToolCallSummary,
) -> AppResult<()> {
    if let Some(existing) = calls
        .iter_mut()
        .find(|call| call.call_id == summary.call_id)
    {
        *existing = summary;
    } else {
        calls.push(summary);
    }
    store.save_tool_calls(message_id, calls)
}

fn tool_display_name(descriptor: &ToolDescriptor) -> Option<String> {
    if descriptor.name.starts_with("mcp.") {
        let target = descriptor.target.trim();
        if !target.is_empty() {
            return Some(target.to_owned());
        }
    }
    None
}

fn tool_requires_approval_in_ask(tool_name: &str) -> bool {
    !matches!(
        tool_name,
        "artifact.guide" | "memory.propose" | "task.plan" | "task.update"
    )
}

fn tool_preparing_summary(tool_name: &str, policy: ToolApprovalPolicy) -> &'static str {
    if policy == ToolApprovalPolicy::Ask && tool_requires_approval_in_ask(tool_name) {
        return "正在准备调用参数，稍后确认授权";
    }
    match tool_name {
        "artifact.create" => "正在编写作品内容…",
        "artifact.patch" => "正在编排作品修改…",
        "artifact.update" => "正在编写作品更新…",
        "artifact.read" => "正在准备读取作品…",
        "artifact.list" => "正在准备查看作品列表…",
        "artifact.guide" => "正在阅读作品使用指南…",
        "web.search" => "正在准备联网检索…",
        "web.fetch" => "正在准备读取网页…",
        "web.browse" => "正在准备使用内部浏览器…",
        "python.exec" => "正在编写 Python 计算代码…",
        "memory.propose" => "正在整理记忆建议…",
        "task.plan" => "正在规划任务步骤…",
        "task.update" => "正在更新任务进度…",
        "attachment.read_authorized" => "正在准备读取附件…",
        "conversation.search" => "正在准备检索历史会话…",
        "conversation.read" => "正在准备读取历史会话…",
        name if name.starts_with("mcp.") => "正在准备调用外部工具…",
        _ => "正在准备调用参数…",
    }
}

fn tool_running_summary(tool_name: &str) -> &'static str {
    match tool_name {
        "artifact.create" => "正在创建作品…",
        "artifact.patch" => "正在编排作品草稿…",
        "artifact.update" => "正在更新作品…",
        "artifact.read" => "正在读取作品内容…",
        "artifact.list" => "正在查看作品列表…",
        "artifact.guide" => "正在阅读作品使用指南…",
        "web.search" => "正在检索相关网页…",
        "web.fetch" => "正在读取网页正文…",
        "web.browse" => "正在使用内部浏览器读取网页…",
        "python.exec" => "正在隔离沙箱中运行计算…",
        "memory.propose" => "正在整理待确认的记忆建议…",
        "task.plan" => "正在规划任务步骤…",
        "task.update" => "正在更新任务进度…",
        "attachment.read_authorized" => "正在读取已授权附件…",
        "conversation.search" => "正在检索历史会话…",
        "conversation.read" => "正在读取历史会话…",
        name if name.starts_with("mcp.") => "正在调用外部工具…",
        _ => "正在执行…",
    }
}

fn finalize_announced_calls(
    emit: &mut impl FnMut(ChatEvent),
    announced: &[(String, String, Option<String>)],
    handled_ids: &HashSet<String>,
    status: ToolCallStatus,
    summary_text: &str,
) {
    for (call_id, tool_name, display_name) in announced {
        if handled_ids.contains(call_id) {
            continue;
        }
        let summary = ToolCallSummary {
            call_id: call_id.clone(),
            tool_name: tool_name.clone(),
            tool_display_name: display_name.clone(),
            status,
            summary: summary_text.to_owned(),
            side_effect_committed: false,
            outcome_uncertain: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        };
        emit_tool_status(emit, &summary);
    }
}

fn emit_tool_status(emit: &mut impl FnMut(ChatEvent), summary: &ToolCallSummary) {
    emit(ChatEvent::ToolStatus {
        call_id: summary.call_id.clone(),
        tool_name: summary.tool_name.clone(),
        tool_display_name: summary.tool_display_name.clone(),
        status: summary.status,
        summary: summary.summary.clone(),
        side_effect_committed: summary.side_effect_committed,
        outcome_uncertain: summary.outcome_uncertain,
        artifact_id: summary.artifact_id.clone(),
        artifact_version_id: summary.artifact_version_id.clone(),
        artifact_title: summary.artifact_title.clone(),
        artifact_type: summary.artifact_type,
        artifact_operation: summary.artifact_operation.clone(),
        compute_result: summary.compute_result.clone(),
    });
}

/// Binds the user's validated targeted-edit reference into an `artifact.update` call when the
/// model did not supply one, so 「让 AI 修改」 reliably lands as a pending local-edit proposal.
///
/// Rules (kept deliberately narrow):
/// - only `artifact.update` (the call that accepts `target`); other tools are untouched;
/// - a model-supplied `target` (non-null) always wins and is left for `proposal_create` to validate;
/// - only when the call's `artifactId` is absent or equals the target artifact; a call that
///   explicitly edits a different artifact is never rewritten;
/// - fills `artifactId` / `baseVersionId` from the (already version-validated) target instead of
///   trusting a stale value echoed by the model;
/// - the serialized target drops `null` option fields and caps `previewText` at the schema's
///   200-character limit so the injected arguments still pass `tools::validate_arguments`.
fn inject_edit_target(
    arguments: &mut Value,
    tool_name: &str,
    edit_target: Option<&crate::contract::ArtifactEditTargetRef>,
) {
    let Some(target) = edit_target else {
        return;
    };
    if tool_name != "artifact.update" {
        return;
    }
    let Some(object) = arguments.as_object_mut() else {
        return;
    };
    if object.get("target").is_some_and(|value| !value.is_null()) {
        return;
    }
    let matches_artifact = match object.get("artifactId").and_then(Value::as_str) {
        Some(id) => id == target.artifact_id,
        None => true,
    };
    if !matches_artifact {
        return;
    }
    let Ok(mut target_value) = serde_json::to_value(&target.target) else {
        return;
    };
    let Some(map) = target_value.as_object_mut() else {
        return;
    };
    map.retain(|_, value| !value.is_null());
    if let Some(text) = map.get("previewText").and_then(Value::as_str) {
        if text.chars().count() > 200 {
            map.insert(
                "previewText".to_owned(),
                Value::String(text.chars().take(200).collect()),
            );
        }
    }
    object.insert("target".to_owned(), target_value);
    object.insert(
        "artifactId".to_owned(),
        Value::String(target.artifact_id.clone()),
    );
    object.insert(
        "baseVersionId".to_owned(),
        Value::String(target.version_id.clone()),
    );
}

/// Builds the `ArtifactProposalCreated` event for an `artifact.update` / `artifact.patch` call
/// that produced a pending targeted-edit proposal instead of committing a new version.
/// The proposal payload is the JSON `ToolOutput.content` returned by `tools/artifact.rs`
/// (`proposalId`, `artifactId`, `baseVersionId`, `summary`). Returns `None` for any other output,
/// or when the payload is missing the proposal id, so callers can simply `if let Some(event)`.
pub(crate) fn proposal_created_event(
    conversation_id: &str,
    output: &crate::tools::ToolOutput,
) -> Option<ChatEvent> {
    if output.artifact_operation.as_deref() != Some("propose") {
        return None;
    }
    let payload: Value = serde_json::from_str(&output.content).ok()?;
    let proposal_id = payload.get("proposalId")?.as_str()?.to_owned();
    if proposal_id.is_empty() {
        return None;
    }
    let artifact_id = payload
        .get("artifactId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| output.artifact_id.clone())?;
    let base_version_id = payload
        .get("baseVersionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| output.artifact_version_id.clone())?;
    let summary = payload
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or(output.summary.as_str())
        .to_owned();
    Some(ChatEvent::ArtifactProposalCreated {
        proposal_id,
        conversation_id: conversation_id.to_owned(),
        artifact_id,
        base_version_id,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
use crate::contract::{
        InMemoryCredentialStore, NewProvider, Protocol, RemoteModel, SystemPromptMode,
    };
    use async_trait::async_trait;
    use futures_util::stream::{self, BoxStream};
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn web_search_approval_shows_a_sanitized_query_without_changing_tool_metadata() {
        let descriptor = ToolDescriptor {
            name: "web.search".into(),
            description: "Search the web".into(),
            input_schema: json!({"type":"object"}),
            permission: "network search".into(),
            target: "https://api.tavily.com/search".into(),
            outbound_fields: vec!["query".into()],
            result_destination: "current model".into(),
            timeout: Duration::from_secs(10),
            max_result_bytes: 4096,
        };
        let displayed =
            approval_descriptor(&descriptor, &json!({"query":"  current policy\nupdates  "}));
        assert_eq!(
            displayed.description,
            "Actual query to send to 未绑定搜索服务: current policy updates"
        );
        assert_eq!(displayed.target, "未绑定搜索服务");
        assert_eq!(descriptor.description, "Search the web");

        let pinned = PinnedSearchProvider {
            id: "sp-exa".into(),
            kind: crate::contract::SearchProviderKind::Exa,
            name: "Exa Work".into(),
            revision: 1,
            credential_ref: "ref".into(),
        };
        let (bound_desc, bound_pres) = approval_presentation(
            &descriptor,
            &json!({"query":"  current policy\nupdates  "}),
            Some(&pinned),
            None,
        );
        assert_eq!(
            bound_desc.description,
            "Actual query to send to Exa Work: current policy updates"
        );
        assert_eq!(bound_desc.target, web_search::EXA_ENDPOINT);
        assert!(bound_pres.recipient.unwrap().contains("Exa Work"));
    }

    #[test]
    fn project_instructions_compose_in_order_and_keep_builtin_rules() {
        let conn = repo::test_conn();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = ChatTarget {
            model: model.clone(),
            config: ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url: provider.base_url.clone(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                global_instructions: Some("GLOBAL_RULE".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let project = crate::projects::repo::create(
            &conn,
            "季度经营复盘",
            None,
            Some("PROJECT_RULE_V1"),
        )
        .unwrap();
        let conv = repo::conversation::create(&conn, "经营分析").unwrap();
        crate::projects::repo::move_conversation(&conn, &conv.id, Some(&project.id)).unwrap();
        repo::conversation::configure(
            &conn,
            &conv.id,
            crate::contract::SystemPromptMode::Append,
            Some("CONV_RULE"),
        )
        .unwrap();

        let prepared = begin_send_with_effective_tools(
            &conn,
            &conv.id,
            &target,
            "请总结",
            None,
            Some(&["web.search".to_owned()]),
        )
        .unwrap();
        let sys = prepared.request.system.unwrap();
        let g = sys.find("GLOBAL_RULE").unwrap();
        let p = sys.find("PROJECT_RULE_V1").unwrap();
        let c = sys.find("CONV_RULE").unwrap();
        assert!(g < p && p < c, "expected order global -> project -> conversation");
        assert!(sys.contains("research-report") || sys.contains("结论") || sys.contains("web.search"));

        // Assistant message stores exact historical project instruction revision.
        let assistant = repo::message::get(&conn, &prepared.assistant_message_id).unwrap();
        assert_eq!(assistant.project_instruction_revision, Some(1));
        assert!(assistant.project_instruction_revision_id.is_some());

        // Editing project instructions to v2 does not mutate prior message ref.
        let v2 = crate::projects::repo::update_instructions(&conn, &project.id, "PROJECT_RULE_V2").unwrap();
        assert_eq!(v2.revision, 2);
        let assistant_after = repo::message::get(&conn, &prepared.assistant_message_id).unwrap();
        assert_eq!(assistant_after.project_instruction_revision, Some(1));

        // Explicit Empty clears user instructions while keeping built-in skills intact.
        repo::conversation::configure(&conn, &conv.id, crate::contract::SystemPromptMode::Empty, None).unwrap();
        let empty_turn = begin_send_with_effective_tools(
            &conn,
            &conv.id,
            &target,
            "再来一次",
            None,
            Some(&["web.search".to_owned()]),
        )
        .unwrap();
        let empty_sys = empty_turn.request.system.unwrap();
        assert!(!empty_sys.contains("GLOBAL_RULE"));
        assert!(!empty_sys.contains("PROJECT_RULE_V2"));
        assert!(empty_sys.contains("web.search"));
    }

    #[tokio::test]
    async fn multimodal_images_forward_to_stream_multimodal_and_reject_unsupported_default() {
        struct CaptureMultimodalAdapter {
            received_count: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl ProviderAdapter for CaptureMultimodalAdapter {
            async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
                Ok(Vec::new())
            }
            async fn stream(
                &self,
                _req: ChatRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                Err(AppError::internal("expected stream_multimodal to be called"))
            }
            async fn stream_multimodal(
                &self,
                _req: ChatRequest,
                message_images: Vec<crate::provider::MessageImages>,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                let total: usize = message_images.iter().map(|m| m.images.len()).sum();
                self.received_count.store(total, Ordering::SeqCst);
                Ok(Box::pin(stream::iter(vec![
                    Ok(StreamChunk::Delta("seen".into())),
                    Ok(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ])))
            }
        }
        struct TextOnlyAdapter;
        #[async_trait]
        impl ProviderAdapter for TextOnlyAdapter {
            async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
                Ok(Vec::new())
            }
            async fn stream(
                &self,
                _req: ChatRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                Ok(Box::pin(stream::iter(vec![Ok(StreamChunk::TurnComplete(
                    TurnFinishReason::Stop,
                ))])))
            }
        }

        let store = RecordingStore::default();
        let req = ChatRequest {
            model: "vision-model".into(),
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "Describe".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            }],
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: ReasoningSummaryMode::Off,
            tools: Vec::new(),
        };
        let images = vec![crate::provider::MessageImages {
            message_index: 0,
            images: vec![crate::provider::ImagePart {
                mime_type: "image/png".into(),
                base64_data: "iVBORw0KGgo=".into(),
                detail: None,
                asset_id: Some("a1".into()),
            }],
        }];
        let received = Arc::new(AtomicUsize::new(0));
        let ok_adapter = CaptureMultimodalAdapter {
            received_count: received.clone(),
        };
        let ok_outcome = run_stream_with_tools_and_images(
            &store,
            &ok_adapter,
            "m-ok",
            req.clone(),
            images.clone(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            None,
            |_| {},
        )
        .await;
        assert_eq!(ok_outcome.status, MessageStatus::Done);
        assert_eq!(received.load(Ordering::SeqCst), 1);

        let err_outcome = run_stream_with_tools_and_images(
            &store,
            &TextOnlyAdapter,
            "m-err",
            req,
            images,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            None,
            |_| {},
        )
        .await;
        assert_eq!(err_outcome.status, MessageStatus::Error);
    }

    // ------------------------------------------------------------ fakes

    #[derive(Clone)]
    enum Step {
        Chunk(StreamChunk),
        Fail(AppError),
        Sleep(Duration),
    }

    /// Fake adapter replaying a script. Like real adapters, the stream ends quietly
    /// when `cancel` fires.
    struct FakeAdapter {
        script: Vec<Step>,
        start_error: Option<AppError>,
        seen: Arc<Mutex<Vec<ChatRequest>>>,
    }

    impl FakeAdapter {
        fn new(script: Vec<Step>) -> Self {
            Self {
                script,
                start_error: None,
                seen: Arc::default(),
            }
        }
    }

    #[async_trait]
    impl ProviderAdapter for FakeAdapter {
        async fn stream(
            &self,
            req: ChatRequest,
            cancel: CancellationToken,
        ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
            self.seen.lock().unwrap().push(req);
            if let Some(e) = &self.start_error {
                return Err(e.clone());
            }
            let script = self.script.clone();
            let s = stream::unfold(
                (script.into_iter(), cancel),
                |(mut it, cancel)| async move {
                    loop {
                        if cancel.is_cancelled() {
                            return None;
                        }
                        match it.next()? {
                            Step::Sleep(d) => {
                                tokio::select! {
                                    _ = cancel.cancelled() => return None,
                                    _ = tokio::time::sleep(d) => {}
                                }
                            }
                            Step::Chunk(c) => return Some((Ok(c), (it, cancel))),
                            Step::Fail(e) => return Some((Err(e), (it, cancel))),
                        }
                    }
                },
            );
            Ok(s.boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
            Ok(vec![])
        }
    }

    struct ScriptedAdapter {
        scripts: Mutex<VecDeque<Vec<Step>>>,
        seen: Arc<Mutex<Vec<ChatRequest>>>,
    }

    impl ScriptedAdapter {
        fn new(scripts: Vec<Vec<Step>>) -> Self {
            Self {
                scripts: Mutex::new(scripts.into()),
                seen: Arc::default(),
            }
        }
    }

    #[async_trait]
    impl ProviderAdapter for ScriptedAdapter {
        async fn stream(
            &self,
            request: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
            self.seen.lock().unwrap().push(request);
            let script = self.scripts.lock().unwrap().pop_front().unwrap_or_default();
            Ok(stream::iter(script.into_iter().map(|step| match step {
                Step::Chunk(chunk) => Ok(chunk),
                Step::Fail(error) => Err(error),
                Step::Sleep(_) => Err(AppError::invalid(
                    "sleep is not supported by scripted adapter",
                )),
            }))
            .boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
            Ok(Vec::new())
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Write {
        Progress(String),
        Final(String, MessageStatus, Option<Usage>, Option<AppError>),
    }

    #[derive(Default)]
    struct RecordingStore {
        writes: Mutex<Vec<Write>>,
        tool_calls: Mutex<Vec<ToolCallSummary>>,
        fail_final: bool,
    }

    impl ReplyStore for RecordingStore {
        fn save_progress(&self, _id: &str, content: &str) -> AppResult<()> {
            self.writes
                .lock()
                .unwrap()
                .push(Write::Progress(content.to_owned()));
            Ok(())
        }
        fn save_final(
            &self,
            _id: &str,
            content: &str,
            status: MessageStatus,
            usage: Option<&Usage>,
            error: Option<&AppError>,
        ) -> AppResult<()> {
            if self.fail_final {
                return Err(AppError::internal("disk full"));
            }
            self.writes.lock().unwrap().push(Write::Final(
                content.to_owned(),
                status,
                usage.copied(),
                error.cloned(),
            ));
            Ok(())
        }

        fn save_tool_calls(&self, _id: &str, calls: &[ToolCallSummary]) -> AppResult<()> {
            *self.tool_calls.lock().unwrap() = calls.to_vec();
            Ok(())
        }
    }

    fn delta(s: &str) -> Step {
        Step::Chunk(StreamChunk::Delta(s.to_owned()))
    }

    fn usage(i: u64, o: u64) -> Usage {
        Usage {
            input_tokens: i,
            output_tokens: o,
            ..Default::default()
        }
    }

    fn req() -> ChatRequest {
        build_request("m", &[])
    }

    async fn run(
        store: &dyn ReplyStore,
        adapter: &FakeAdapter,
        cancel: CancellationToken,
    ) -> (StreamOutcome, Vec<ChatEvent>) {
        let mut events = Vec::new();
        let outcome = run_stream(store, adapter, "a1", req(), cancel, |e| events.push(e)).await;
        (outcome, events)
    }

    // ------------------------------------------------------------ pure tests (no repo)

    #[test]
    fn auto_title_trims_and_truncates() {
        assert_eq!(
            auto_title("  hello \n world  ").as_deref(),
            Some("hello world")
        );
        assert_eq!(auto_title(" \n ").as_deref(), None);
        let long = "一".repeat(40);
        let t = auto_title(&long).unwrap();
        assert_eq!(t.chars().count(), AUTO_TITLE_MAX_CHARS + 1);
        assert!(t.ends_with('…'));
        let exact = "a".repeat(AUTO_TITLE_MAX_CHARS);
        assert_eq!(auto_title(&exact).unwrap(), exact);
    }

    #[test]
    fn build_request_skips_unfinished_replies() {
        let msg = |role, content: &str, status| Message {
            id: repo::new_id(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            reasoning_content: None,
            status,
            model_id: None,
            usage: None,
            error: None,
            tool_calls: Vec::new(),
            blocks: Vec::new(),
            sources: Vec::new(),
            attachments: Vec::new(),
            project_instruction_revision_id: None,
            project_instruction_revision: None,
            favorite: false,
            parent_message_id: None,
            variant_id: None,
            created_at: 0,
        };
        let history = vec![
            msg(MessageRole::System, "sys", MessageStatus::Done),
            msg(MessageRole::User, "q1", MessageStatus::Done),
            msg(MessageRole::Assistant, "a1", MessageStatus::Done),
            msg(MessageRole::User, "q2", MessageStatus::Done),
            msg(MessageRole::Assistant, "partial", MessageStatus::Cancelled),
            msg(MessageRole::Assistant, "", MessageStatus::Error),
            msg(MessageRole::User, "q3", MessageStatus::Done),
            msg(MessageRole::Assistant, "", MessageStatus::Streaming),
        ];
        let r = build_request("gpt-x", &history);
        assert_eq!(r.model, "gpt-x");
        let got: Vec<_> = r
            .messages
            .iter()
            .map(|m| (m.role, m.content.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (MessageRole::User, "q1"),
                (MessageRole::Assistant, "a1"),
                (MessageRole::User, "q2"),
                (MessageRole::User, "q3"),
            ]
        );
    }

    #[tokio::test]
    async fn memory_delayed_extraction_failure_keeps_completed_reply() {
        let store = RecordingStore::default();
        let chat = FakeAdapter::new(vec![delta("ok")]);
        let (outcome, events) = run(&store, &chat, CancellationToken::new()).await;
        assert_eq!(events.last(), Some(&ChatEvent::Done));
        let learner = FakeAdapter::new(vec![
            Step::Sleep(Duration::from_millis(30)),
            Step::Fail(AppError::invalid("offline")),
        ]);
        let pending = crate::commands::memory::extract(&learner, "fast", "{}");
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(pending.await.is_none());
        let requests = learner.seen.lock().unwrap();
        assert!(requests[0].tools.is_empty());
        assert_eq!(requests[0].messages.len(), 1);
        assert_eq!(outcome.content, "ok");
    }

    #[tokio::test]
    async fn stream_forwards_deltas_and_usage_then_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![
            delta("Hel"),
            delta(""),
            delta("lo"),
            Step::Chunk(StreamChunk::Usage(usage(3, 2))),
        ]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(
            events,
            vec![
                ChatEvent::Delta { text: "Hel".into() },
                ChatEvent::Delta { text: "lo".into() },
                ChatEvent::Usage(usage(3, 2)),
                ChatEvent::Done,
            ]
        );
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(
            store.writes.lock().unwrap().last().cloned(),
            Some(Write::Final(
                "Hello".into(),
                MessageStatus::Done,
                Some(usage(3, 2)),
                None
            ))
        );
    }

    #[tokio::test]
    async fn stream_error_mid_way_keeps_partial_text() {
        let store = RecordingStore::default();
        let err = AppError::new(ErrorKind::RateLimit, "slow down");
        let adapter =
            FakeAdapter::new(vec![delta("part"), Step::Fail(err.clone()), delta("never")]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(
            events,
            vec![
                ChatEvent::Delta {
                    text: "part".into()
                },
                ChatEvent::Error { error: err.clone() }
            ]
        );
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(
            *store.writes.lock().unwrap(),
            vec![Write::Final(
                "part".into(),
                MessageStatus::Error,
                None,
                Some(err)
            )]
        );
    }

    #[tokio::test]
    async fn stream_start_error_is_reported() {
        let store = RecordingStore::default();
        let mut adapter = FakeAdapter::new(vec![]);
        let err = AppError::new(ErrorKind::Auth, "bad key");
        adapter.start_error = Some(err.clone());
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(events, vec![ChatEvent::Error { error: err.clone() }]);
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(outcome.error, Some(err));
    }

    #[tokio::test]
    async fn cancel_mid_stream_persists_partial_and_sends_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![
            delta("a"),
            delta("b"),
            Step::Sleep(Duration::from_secs(30)),
            delta("c"),
        ]);
        let cancel = CancellationToken::new();
        let canceller = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            canceller.cancel();
        });
        let started = Instant::now();
        let (outcome, events) = run(&store, &adapter, cancel).await;
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel must stop the stream promptly"
        );
        assert_eq!(
            events,
            vec![
                ChatEvent::Delta { text: "a".into() },
                ChatEvent::Delta { text: "b".into() },
                ChatEvent::Done
            ]
        );
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(
            store.writes.lock().unwrap().last().cloned(),
            Some(Write::Final(
                "ab".into(),
                MessageStatus::Cancelled,
                None,
                None
            ))
        );
    }

    #[tokio::test]
    async fn cancel_before_start_sends_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![delta("x")]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (outcome, events) = run(&store, &adapter, cancel).await;
        assert_eq!(events, vec![ChatEvent::Done]);
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(outcome.content, "");
    }

    #[tokio::test]
    async fn slow_stream_persists_progress_throttled() {
        let store = RecordingStore::default();
        let pause = Step::Sleep(PERSIST_INTERVAL / 2 + Duration::from_millis(20));
        let mut script = Vec::new();
        for i in 0..6 {
            script.push(delta(&i.to_string()));
            script.push(pause.clone());
        }
        let adapter = FakeAdapter::new(script);
        let (outcome, _) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(outcome.content, "012345");
        let writes = store.writes.lock().unwrap();
        let progress = writes
            .iter()
            .filter(|w| matches!(w, Write::Progress(_)))
            .count();
        // ~1.6s of streaming at a 500ms throttle: some writes, far fewer than deltas.
        assert!((1..=3).contains(&progress), "progress writes: {progress}");
        assert!(
            matches!(writes.last(), Some(Write::Final(c, MessageStatus::Done, None, None)) if c == "012345")
        );
    }

    #[tokio::test]
    async fn final_write_failure_reports_error() {
        let store = RecordingStore {
            fail_final: true,
            ..Default::default()
        };
        let adapter = FakeAdapter::new(vec![delta("hi")]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(outcome.error, Some(AppError::internal("disk full")));
        assert_eq!(
            events.last(),
            Some(&ChatEvent::Error {
                error: AppError::internal("disk full")
            })
        );
    }

    #[tokio::test]
    async fn failed_checkpoint_stops_stream_and_reports_partial_content() {
        struct FailingCheckpointStore(RecordingStore);
        impl ReplyStore for FailingCheckpointStore {
            fn save_progress(&self, _: &str, _: &str) -> AppResult<()> {
                Err(AppError::internal("checkpoint disk full"))
            }
            fn save_final(&self, id: &str, content: &str, status: MessageStatus, usage: Option<&Usage>, error: Option<&AppError>) -> AppResult<()> {
                self.0.save_final(id, content, status, usage, error)
            }
        }
        let store = FailingCheckpointStore(RecordingStore::default());
        let adapter = FakeAdapter::new(vec![
            delta("a"), Step::Sleep(PERSIST_INTERVAL + Duration::from_millis(20)),
            delta("b"), delta("must not be consumed"),
        ]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(outcome.content, "ab");
        assert!(outcome.error.unwrap().message.contains("checkpoint disk full"));
        assert!(matches!(events.last(), Some(ChatEvent::Error { .. })));
        assert!(!events.iter().any(|event| matches!(event, ChatEvent::Done)));
    }

    struct CountingTool {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl crate::tools::AgentTool for CountingTool {
        fn descriptor(&self) -> crate::tools::ToolDescriptor {
            crate::tools::ToolDescriptor {
                name: "test.lookup".into(),
                description: "Test-only harmless lookup".into(),
                input_schema: serde_json::json!({
                    "type":"object",
                    "properties":{"query":{"type":"string"}},
                    "required":["query"],
                    "additionalProperties":false
                }),
                permission: "Test permission".into(),
                target: "local fake tool".into(),
                outbound_fields: vec!["query".into()],
                result_destination: "the active test model".into(),
                timeout: Duration::from_secs(2),
                max_result_bytes: 1024,
            }
        }

        async fn execute(
            &self,
            _context: ToolContext,
            arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<crate::tools::ToolOutput> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(crate::tools::ToolOutput {
                content: format!(
                    "answer for {}",
                    arguments["query"].as_str().unwrap_or_default()
                ),
                summary: "Fake lookup completed".into(),
                side_effect_committed: false,
                artifact_id: None,
                artifact_version_id: None,
                artifact_title: None,
                artifact_type: None,
                artifact_operation: None,
                compute_result: None,
            })
        }
    }

    fn tool_environment() -> (
        Arc<ToolRegistry>,
        Arc<ToolApprovalManager>,
        Arc<AtomicUsize>,
    ) {
        let registry = Arc::new(ToolRegistry::new());
        let calls = Arc::new(AtomicUsize::new(0));
        registry
            .register(Arc::new(CountingTool {
                calls: calls.clone(),
            }))
            .unwrap();
        (registry, Arc::new(ToolApprovalManager::new()), calls)
    }

    async fn run_scripted_tools(
        store: &RecordingStore,
        adapter: &ScriptedAdapter,
        registry: Arc<ToolRegistry>,
        approvals: Arc<ToolApprovalManager>,
        cancel: CancellationToken,
        decision: Option<ToolApprovalDecision>,
    ) -> (StreamOutcome, Vec<ChatEvent>) {
        let request_id = "request-tools".to_owned();
        let enabled_tools = if registry.definitions_for(&["web.search".to_owned()]).is_ok() { vec!["web.search".to_owned()] } else { vec!["test.lookup".to_owned()] };
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "question".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        request.tools = registry.definitions_for(&enabled_tools).unwrap();
        let enabled_tools_for_search = enabled_tools[0] == "web.search";
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let emit_sender = sender.clone();
        let run = run_stream_with_tools_retry(
            store,
            adapter,
            "assistant-tools",
            request,
            cancel,
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: request_id.clone(),
                conversation_id: "conversation-tools".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: if enabled_tools_for_search { Some((PinnedSearchProvider { id: "fake".into(), kind: crate::contract::SearchProviderKind::Tavily, name: "Fake".into(), revision: 1, credential_ref: "fake".into() }, Arc::new(FakeSearch))) } else { None },
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            move |event| {
                let _ = emit_sender.send(event);
            },
        );
        tokio::pin!(run);
        let mut events = Vec::new();
        let outcome = loop {
            tokio::select! {
                outcome = &mut run => break outcome,
                event = receiver.recv() => {
                    let Some(event) = event else { continue };
                    if let ChatEvent::ToolApprovalRequired { request_id, call_id, approval_id, .. } = &event {
                        if let Some(decision) = decision {
                            approvals.resolve(request_id, call_id, approval_id, decision).unwrap();
                        }
                    }
                    events.push(event);
                }
            }
        };
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        (outcome, events)
    }

    struct FakeSearch;
    #[async_trait]
    impl SearchProvider for FakeSearch {
        fn id(&self) -> &'static str { "fake" }
        async fn search(&self, query: &web_search::SearchQuery, _: CancellationToken) -> AppResult<crate::contract::WebSearchResult> {
            Ok(crate::contract::WebSearchResult { provider: "fake".into(), search_depth: "basic".into(), retrieved_at: 0, sources: vec![], provider_id: None, provider_name: None, provider_revision: None, query: Some(query.query.clone()), unsupported_filters: vec![] })
        }
    }

    #[tokio::test]
    async fn web_search_continues_past_two_calls() {
        let store = RecordingStore::default();
        let mut turns = (0..3).map(|i| vec![
            Step::Chunk(StreamChunk::ToolCall(ToolCall { id: format!("search-{i}"), name: "mc_web_search".into(), arguments: r#"{"query":"weather"}"#.into() })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
        ]).collect::<Vec<_>>();
        turns.push(vec![delta("Finished."), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))]);
        let adapter = ScriptedAdapter::new(turns);
        let registry = Arc::new(ToolRegistry::new());
        web_search::register_unpinned(&registry).unwrap();
        let (outcome, _) = run_scripted_tools(&store, &adapter, registry, Arc::new(ToolApprovalManager::new()), CancellationToken::new(), Some(ToolApprovalDecision::AllowOnce)).await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "Finished.");
        let summaries = store.tool_calls.lock().unwrap();
        assert_eq!(summaries.len(), 3);
        assert!(summaries.iter().all(|summary| summary.status == ToolCallStatus::Completed));
        assert_eq!(adapter.seen.lock().unwrap().len(), 4);
    }

    /// Fake `artifact.update` that answers exactly like `tools/artifact.rs` does for a
    /// targeted edit committed as a pending proposal (no new version written).
    struct ProposalTool;

    #[async_trait]
    impl crate::tools::AgentTool for ProposalTool {
        fn descriptor(&self) -> crate::tools::ToolDescriptor {
            crate::tools::ToolDescriptor {
                name: "artifact.update".into(),
                description: "Test-only targeted edit proposal writer".into(),
                input_schema: serde_json::json!({
                    "type":"object",
                    "properties":{
                        "artifactId":{"type":"string"},
                        "baseVersionId":{"type":"string"},
                        "content":{"type":"string"}
                    },
                    "required":["artifactId","baseVersionId","content"],
                    "additionalProperties":false
                }),
                permission: "Test permission".into(),
                target: "local fake artifact store".into(),
                outbound_fields: vec!["artifactId".into(), "content".into()],
                result_destination: "the active test model".into(),
                timeout: Duration::from_secs(2),
                max_result_bytes: 4096,
            }
        }

        async fn execute(
            &self,
            _context: ToolContext,
            _arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<crate::tools::ToolOutput> {
            Ok(crate::tools::ToolOutput {
                content: json!({
                    "proposalId": "proposal-9",
                    "artifactId": "artifact-9",
                    "baseVersionId": "version-9",
                    "originalHash": "hash-9",
                    "status": "pending",
                    "summary": "已生成局部修改提案（待确认）：调整第 12 行段落"
                })
                .to_string(),
                summary: "已生成局部修改提案（待确认）：调整第 12 行段落".into(),
                side_effect_committed: false,
                artifact_id: Some("artifact-9".into()),
                artifact_version_id: Some("version-9".into()),
                artifact_title: Some("季度复盘".into()),
                artifact_type: None,
                artifact_operation: Some("propose".into()),
                compute_result: None,
            })
        }
    }

    #[tokio::test]
    async fn proposal_tool_output_emits_artifact_proposal_created_event() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        registry.register(Arc::new(ProposalTool)).unwrap();
        let enabled_tools = vec!["artifact.update".to_owned()];
        let wire_name = registry.definitions_for(&enabled_tools).unwrap()[0].name.clone();
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-propose".into(),
                    name: wire_name,
                    arguments: r#"{"artifactId":"artifact-9","baseVersionId":"version-9","content":"更简洁的段落"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("已生成修改提案。"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "把这句改得更简洁".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        request.tools = registry.definitions_for(&enabled_tools).unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let emit_sender = sender.clone();
        let run = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-proposal",
            request,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "request-proposal".into(),
                conversation_id: "conversation-proposal".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals: Arc::new(ToolApprovalManager::new()),
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            move |event| {
                let _ = emit_sender.send(event);
            },
        );
        tokio::pin!(run);
        let mut events = Vec::new();
        let outcome = loop {
            tokio::select! {
                outcome = &mut run => break outcome,
                event = receiver.recv() => {
                    if let Some(event) = event {
                        events.push(event);
                    }
                }
            }
        };
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        assert_eq!(outcome.status, MessageStatus::Done);
        let proposal_event = events
            .iter()
            .find_map(|event| match event {
                ChatEvent::ArtifactProposalCreated {
                    proposal_id,
                    conversation_id,
                    artifact_id,
                    base_version_id,
                    summary,
                } => Some((
                    proposal_id.clone(),
                    conversation_id.clone(),
                    artifact_id.clone(),
                    base_version_id.clone(),
                    summary.clone(),
                )),
                _ => None,
            })
            .expect("tool loop must emit ArtifactProposalCreated for a propose output");
        assert_eq!(
            proposal_event,
            (
                "proposal-9".to_owned(),
                "conversation-proposal".to_owned(),
                "artifact-9".to_owned(),
                "version-9".to_owned(),
                "已生成局部修改提案（待确认）：调整第 12 行段落".to_owned(),
            )
        );
        // The tool status summary still reports the propose operation and committed=false.
        let summaries = store.tool_calls.lock().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].status, ToolCallStatus::Completed);
        assert_eq!(summaries[0].artifact_operation.as_deref(), Some("propose"));
        assert!(!summaries[0].side_effect_committed);
    }

    // ------------------------------------------------------------ Tool-cycle tests

    #[tokio::test]
    async fn tool_loop_continues_past_previous_request_and_call_limits() {
        let store = RecordingStore::default();
        let mut turns = (0..9).map(|i| vec![
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: format!("call-{i}"),
                name: "mc_test_lookup".into(),
                arguments: r#"{"query":"weather"}"#.into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
        ]).collect::<Vec<_>>();
        turns.push(vec![delta("Finished."), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))]);
        let adapter = ScriptedAdapter::new(turns);
        let (registry, approvals, calls) = tool_environment();
        let (outcome, _) = run_scripted_tools(&store, &adapter, registry, approvals,
            CancellationToken::new(), Some(ToolApprovalDecision::AllowOnce)).await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "Finished.");
        assert_eq!(calls.load(Ordering::SeqCst), 9);
        assert_eq!(adapter.seen.lock().unwrap().len(), 10);
    }
    #[tokio::test]
    async fn approved_tool_runs_once_then_returns_to_the_model() {
        let store = RecordingStore::default();
        let adapter = ScriptedAdapter::new(vec![
            vec![
                delta("Checking. "),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-1".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"weather"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                Step::Chunk(StreamChunk::Usage(usage(5, 2))),
            ],
            vec![
                delta("It is clear."),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                Step::Chunk(StreamChunk::Usage(usage(7, 3))),
            ],
        ]);
        let (registry, approvals, calls) = tool_environment();
        let (outcome, events) = run_scripted_tools(
            &store,
            &adapter,
            registry,
            approvals,
            CancellationToken::new(),
            Some(ToolApprovalDecision::AllowOnce),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "Checking. It is clear.");
        assert_eq!(outcome.usage, Some(usage(12, 5)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChatEvent::Done | ChatEvent::Error { .. }))
                .count(),
            1
        );
        assert!(matches!(events.last(), Some(ChatEvent::Done)));
        let requests = adapter.seen.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].messages[1].tool_calls[0].id, "call-1");
        assert_eq!(
            requests[1].messages[2].tool_call_id.as_deref(),
            Some("call-1")
        );
        assert_eq!(requests[1].messages[2].content, "answer for weather");
        let summaries = store.tool_calls.lock().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].status, ToolCallStatus::Completed);
        assert_eq!(summaries[0].summary, "Fake lookup completed");
    }

    #[tokio::test]
    async fn rejection_does_not_execute_tool_and_is_reported_to_the_model() {
        let store = RecordingStore::default();
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-denied".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"private"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("I did not run that tool."),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let (registry, approvals, calls) = tool_environment();
        let (outcome, events) = run_scripted_tools(
            &store,
            &adapter,
            registry,
            approvals,
            CancellationToken::new(),
            Some(ToolApprovalDecision::Deny),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(events.iter().any(|event| matches!(
            event,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Rejected,
                ..
            }
        )));
        let requests = adapter.seen.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .messages
            .iter()
            .any(|message| message.content.contains("denied")));
    }

    #[tokio::test]
    async fn malformed_and_duplicate_tool_calls_are_rejected_before_any_execution() {
        // 1. Duplicate tool-call ids remain a hard protocol error before any approval/execution.
        {
            let store = RecordingStore::default();
            let script = vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "duplicate".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"ok"}"#.into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "duplicate".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"ok"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ];
            let adapter = ScriptedAdapter::new(vec![script]);
            let (registry, approvals, calls) = tool_environment();
            let (outcome, events) = run_scripted_tools(
                &store,
                &adapter,
                registry,
                approvals,
                CancellationToken::new(),
                Some(ToolApprovalDecision::AllowOnce),
            )
            .await;
            assert_eq!(outcome.status, MessageStatus::Error);
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            assert!(!events
                .iter()
                .any(|event| matches!(event, ChatEvent::ToolApprovalRequired { .. })));
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, ChatEvent::Done | ChatEvent::Error { .. }))
                    .count(),
                1
            );
        }

        // 2. Malformed JSON arguments never trigger approval or execution, and feed back a
        //    diagnostic tool result so the model can self-heal on the next turn.
        {
            let store = RecordingStore::default();
            let adapter = ScriptedAdapter::new(vec![
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: "malformed".into(),
                        name: "mc_test_lookup".into(),
                        arguments: "{".into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ],
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: "fixed".into(),
                        name: "mc_test_lookup".into(),
                        arguments: r#"{"query":"recovered"}"#.into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ],
                vec![
                    delta("Recovered cleanly."),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ],
            ]);
            let (registry, approvals, calls) = tool_environment();
            let (outcome, events) = run_scripted_tools(
                &store,
                &adapter,
                registry,
                approvals,
                CancellationToken::new(),
                Some(ToolApprovalDecision::AllowOnce),
            )
            .await;
            assert_eq!(outcome.status, MessageStatus::Done);
            assert_eq!(outcome.content, "Recovered cleanly.");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            // Only the valid second call requested approval; the malformed first call did not.
            let approval_calls: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    ChatEvent::ToolApprovalRequired { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(approval_calls, vec!["fixed"]);
            let requests = adapter.seen.lock().unwrap();
            assert!(requests[1]
                .messages
                .iter()
                .any(|m| m.role == MessageRole::Tool && m.content.contains("json_parse")));
        }
    }

    #[tokio::test]
    async fn cancelling_while_waiting_for_approval_never_executes_the_tool() {
        let store = RecordingStore::default();
        let adapter = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: "call-cancel".into(),
                name: "mc_test_lookup".into(),
                arguments: r#"{"query":"cancel"}"#.into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
        ]]);
        let (registry, approvals, calls) = tool_environment();
        let cancel = CancellationToken::new();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let emit_sender = sender.clone();
        let mut request = req();
        request.tools = registry.definitions_for(&["test.lookup".into()]).unwrap();
        let future = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-cancel",
            request,
            cancel.clone(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "request-cancel".into(),
                conversation_id: "conversation-cancel".into(),
                enabled_tools: vec!["test.lookup".into()],
                context_budget_tokens: 24_000,
                registry,
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            move |event| {
                let _ = emit_sender.send(event);
            },
        );
        tokio::pin!(future);
        let mut saw_approval = false;
        let outcome = loop {
            tokio::select! {
                outcome = &mut future => break outcome,
                event = receiver.recv() => {
                    if matches!(event, Some(ChatEvent::ToolApprovalRequired { .. })) {
                        saw_approval = true;
                        cancel.cancel();
                    }
                }
            }
        };
        assert!(saw_approval);
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            store.tool_calls.lock().unwrap()[0].status,
            ToolCallStatus::Cancelled
        );
    }

    // ------------------------------------------------------------ DB tests
    // These use the real repo layer (storage workstream); they pass once repo/* is
    // implemented. Names start with `db_`.

    struct Fixture {
        db: Mutex<Connection>,
        creds: InMemoryCredentialStore,
        model_id: String,
        provider_id: String,
    }

    fn fixture() -> Fixture {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Test".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "remote-1", "Remote 1").unwrap();
        let creds = InMemoryCredentialStore::new();
        creds.set(&provider.id, "sk-test").unwrap();
        Fixture {
            db: Mutex::new(conn),
            creds,
            model_id: model.id,
            provider_id: provider.id,
        }
    }

    impl Fixture {
        fn target(&self) -> AppResult<ChatTarget> {
            resolve_target(&self.db.lock().unwrap(), &self.creds, &self.model_id)
        }
        fn new_conversation(&self) -> String {
            repo::conversation::create(&self.db.lock().unwrap(), DEFAULT_TITLE)
                .unwrap()
                .id
        }
        fn send(&self, conv: &str, content: &str) -> PreparedChat {
            let target = self.target().unwrap();
            begin_send(&self.db.lock().unwrap(), conv, &target, content).unwrap()
        }
        fn messages(&self, conv: &str) -> Vec<Message> {
            repo::message::list(&self.db.lock().unwrap(), conv).unwrap()
        }
    }

    #[test]
    fn db_memory_summary_respects_master_switch_and_incognito() {
        let f = fixture();
        let conv = f.new_conversation();
        {
            let conn = f.db.lock().unwrap();
            assert!(!repo::smart::injection_allowed(&conn, &conv));
            assert!(!repo::smart::learning_allowed(&conn, &conv));
            repo::memory::create(
                &conn,
                &crate::contract::UserMemoryInput {
                    category: crate::contract::MemoryCategory::CreativeStyle,
                    content: "用户偏好纯色粗描边插画，避免复杂渐变。".into(),
                    enabled: Some(false),
                    send_to_model: Some(false),
                },
                Some(&conv),
            )
            .unwrap();
        }
        let disabled = f.send(&conv, "帮我画一张插图");
        let disabled_sys = disabled.request.system.as_deref().unwrap_or("");
        assert!(!disabled_sys.contains("用户记忆摘要"));
        assert!(!disabled_sys.contains("纯色粗描边插画"));

        repo::smart::settings(&f.db.lock().unwrap(), None, Some(true)).unwrap();
        let enabled = f.send(&conv, "再帮我画一张插图");
        let enabled_sys = enabled.request.system.as_deref().unwrap_or("");
        assert!(enabled_sys.contains("用户记忆摘要"));
        assert!(enabled_sys.contains("纯色粗描边插画"));

        repo::smart::settings(&f.db.lock().unwrap(), Some(&conv), Some(true)).unwrap();
        let hidden = f.send(&conv, "第三张插图");
        let hidden_sys = hidden.request.system.as_deref().unwrap_or("");
        assert!(!hidden_sys.contains("用户记忆摘要"));
        assert!(!hidden_sys.contains("纯色粗描边插画"));
    }

    #[test]
    fn db_context_budget_ignores_legacy_global_override() {
        let f = fixture();
        let conv = f.new_conversation();
        {
            let conn = f.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    context_budget_tokens: Some(12_000),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let prepared = f.send(&conv, "测试上下文长度自动管理");
        assert_ne!(prepared.context_budget_tokens, 12_000);
        assert_eq!(prepared.context_budget_tokens, DEFAULT_CONTEXT_BUDGET_TOKENS);
    }

    #[test]
    fn style_composition_order_project_override_session_modes_and_soft_degrade() {
        let f = fixture();
        let conv = f.new_conversation();

        // 1. Default style injects nothing extra.
        let baseline = f.send(&conv, "你好");
        let base_sys = baseline.request.system.as_deref().unwrap_or("");
        assert!(!base_sys.contains("互动风格偏好"));

        // 2. Global style precedes global_instructions and built-in rules.
        {
            let conn = f.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    global_instructions: Some("GLOBAL_CUSTOM_RULE".into()),
                    style_profile: Some(crate::contract::StyleProfile {
                        active_pack_id: Some("builtin:efficient".into()),
                        config: crate::style::builtin_pack_config("builtin:efficient").unwrap(),
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let with_global = f.send(&conv, "总结一下");
        let sys = with_global.request.system.as_deref().unwrap();
        let style_pos = sys.find("## 全局互动风格偏好").expect("global style block");
        let global_pos = sys.find("GLOBAL_CUSTOM_RULE").expect("global rule");
        let fmt_pos = sys.find("Output formatting").expect("builtin formatting rule");
        assert!(style_pos < global_pos);
        assert!(global_pos < fmt_pos);
        assert!(sys.contains("干练直接"));

        // 3. Project style override replaces global style and sits between global_instructions and project_instruction.
        let proj_id = {
            let conn = f.db.lock().unwrap();
            let pack = repo::style::create(
                &conn,
                &crate::contract::CustomStylePackInput {
                    name: "英文科研".into(),
                    description: "严谨英文".into(),
                    config: crate::contract::StyleConfig {
                        language_style: crate::contract::LanguageStyle::Professional,
                        reply_language: crate::contract::ReplyLanguage::En,
                        ..Default::default()
                    },
                },
            )
            .unwrap();
            let proj = crate::projects::repo::create(
                &conn,
                "Paper Project",
                None,
                Some("PROJECT_CUSTOM_RULE"),
            )
            .unwrap();
            crate::projects::repo::update_style_override(
                &conn,
                &proj.id,
                Some(&crate::contract::ProjectStyleOverride::Pack {
                    pack_id: format!("custom:{}", pack.id),
                    snapshot: pack.config,
                }),
            )
            .unwrap();
            crate::projects::repo::move_conversation(&conn, &conv, Some(&proj.id)).unwrap();
            proj.id
        };

        let with_project = f.send(&conv, "Draft section 1");
        let psys = with_project.request.system.as_deref().unwrap();
        assert!(!psys.contains("## 全局互动风格偏好"));
        assert!(!psys.contains("干练直接"));
        let g_pos = psys.find("GLOBAL_CUSTOM_RULE").unwrap();
        let p_style_pos = psys.find("## 项目互动风格偏好").unwrap();
        let p_inst_pos = psys.find("PROJECT_CUSTOM_RULE").unwrap();
        assert!(g_pos < p_style_pos);
        assert!(p_style_pos < p_inst_pos);
        assert!(psys.contains("默认回复语言：English"));

        // 4. Replace and Empty session modes suppress both global and project styles.
        {
            let conn = f.db.lock().unwrap();
            repo::conversation::configure(
                &conn,
                &conv,
                SystemPromptMode::Replace,
                Some("ONLY_SESSION"),
            )
            .unwrap();
        }
        let replaced = f.send(&conv, "hi");
        let rsys = replaced.request.system.as_deref().unwrap();
        assert!(rsys.contains("ONLY_SESSION"));
        assert!(!rsys.contains("互动风格偏好"));
        assert!(rsys.contains("Output formatting"));

        {
            let conn = f.db.lock().unwrap();
            repo::conversation::configure(&conn, &conv, SystemPromptMode::Empty, None).unwrap();
        }
        let emptied = f.send(&conv, "hi");
        let esys = emptied.request.system.as_deref().unwrap();
        assert!(!esys.contains("互动风格偏好"));
        assert!(!esys.contains("GLOBAL_CUSTOM_RULE"));
        assert!(esys.contains("Output formatting"));

        // 5. Non-blocking soft degradation on unverified gateway model (system_instruction == Unknown).
        let gateway_model_id = {
            let conn = f.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    global_instructions: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
            crate::projects::repo::move_conversation(&conn, &conv, None).unwrap();
            repo::conversation::configure(&conn, &conv, SystemPromptMode::Inherit, None).unwrap();
            let gw = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Relay".into(),
                    protocol: Protocol::OpenAiChat,
                    base_url: "https://relay.example.com/v1".into(),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            f.creds.set(&gw.id, "sk-relay").unwrap();
            let m = repo::model::add(&conn, &gw.id, "gpt-4.1", "Relay GPT").unwrap();
            let caps = crate::provider::capabilities::for_model(&conn, &m.id).unwrap();
            assert_eq!(caps.system_instruction, CapabilityState::Unknown);
            m.id
        };
        let gw_target = resolve_target(&f.db.lock().unwrap(), &f.creds, &gateway_model_id).unwrap();
        let soft = begin_send(&f.db.lock().unwrap(), &conv, &gw_target, "测试软降级").unwrap();
        assert_eq!(soft.request.system, None);
        let _ = proj_id;
    }

    #[test]
    fn db_resolve_target_validates_model_provider_and_key() {
        let f = fixture();
        let t = f.target().unwrap();
        assert_eq!(t.config.api_key, "sk-test");
        assert_eq!(t.model.remote_id, "remote-1");

        let conn = f.db.lock().unwrap();
        assert_eq!(
            resolve_target(&conn, &f.creds, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );
        f.creds.delete(&f.provider_id).unwrap();
        assert_eq!(
            resolve_target(&conn, &f.creds, &f.model_id)
                .unwrap_err()
                .kind,
            ErrorKind::Auth
        );
        f.creds.set(&f.provider_id, "sk-test").unwrap();
        let patch = crate::contract::ProviderPatch {
            enabled: Some(false),
            ..Default::default()
        };
        repo::provider::update(&conn, &f.provider_id, &patch).unwrap();
        assert_eq!(
            resolve_target(&conn, &f.creds, &f.model_id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
    }

    #[tokio::test]
    async fn db_send_streams_and_persists_reply() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(
            &conv,
            "  What is Rust, the programming language everyone mentions?  ",
        );

        let msgs = f.messages(&conv);
        assert_eq!(msgs.len(), 2);
        assert_eq!(
            (msgs[0].role, msgs[0].status),
            (MessageRole::User, MessageStatus::Done)
        );
        assert_eq!(
            (msgs[1].role, msgs[1].status),
            (MessageRole::Assistant, MessageStatus::Streaming)
        );
        assert_eq!(msgs[1].model_id.as_deref(), Some(f.model_id.as_str()));
        assert_eq!(p.request.messages.len(), 1);
        assert_eq!(p.request.model, "remote-1");

        let title = repo::conversation::get(&f.db.lock().unwrap(), &conv)
            .unwrap()
            .title;
        assert_eq!(
            title,
            auto_title("What is Rust, the programming language everyone mentions?").unwrap()
        );

        let adapter = FakeAdapter::new(vec![
            delta("A "),
            delta("language."),
            Step::Chunk(StreamChunk::Usage(usage(5, 2))),
        ]);
        let mut events = Vec::new();
        run_stream(
            &f.db,
            &adapter,
            &p.assistant_message_id,
            p.request,
            CancellationToken::new(),
            |e| events.push(e),
        )
        .await;
        assert_eq!(events.last(), Some(&ChatEvent::Done));

        let reply = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!(reply.content, "A language.");
        assert_eq!(reply.status, MessageStatus::Done);
        assert_eq!(reply.usage, Some(usage(5, 2)));

        // Second exchange: history includes the reply, title unchanged.
        let p2 = f.send(&conv, "And Go?");
        let roles: Vec<_> = p2.request.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            vec![MessageRole::User, MessageRole::Assistant, MessageRole::User]
        );
        assert_eq!(
            repo::conversation::get(&f.db.lock().unwrap(), &conv)
                .unwrap()
                .title,
            title
        );
    }

    #[test]
    fn db_send_uses_session_prompt_override_and_append_mode() {
        let f = fixture();
        let conv = f.new_conversation();
        {
            let conn = f.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    global_instructions: Some("Global base".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            repo::conversation::configure(
                &conn,
                &conv,
                SystemPromptMode::Append,
                Some("Session extra"),
            )
            .unwrap();
        }
        let appended = f.send(&conv, "Append check");
        let appended_sys = appended.request.system.as_deref().unwrap_or("");
        assert!(appended_sys.starts_with("Global base\n\nSession extra"));
        assert!(appended_sys.contains("Current local device time"));

        repo::conversation::configure(
            &f.db.lock().unwrap(),
            &conv,
            SystemPromptMode::Replace,
            Some("Session-specific instructions"),
        )
        .unwrap();
        let replaced = f.send(&conv, "Replace check");
        let replaced_sys = replaced.request.system.as_deref().unwrap_or("");
        assert!(replaced_sys.starts_with("Session-specific instructions"));
        assert!(!replaced_sys.contains("Global base"));
    }

    #[test]
    fn explicit_empty_session_prompt_disables_global_instructions() {
        let f = fixture();
        let conv = f.new_conversation();
        {
            let conn = f.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    global_instructions: Some("Global base".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            repo::conversation::configure(&conn, &conv, SystemPromptMode::Empty, None).unwrap();
        }

        let prepared = f.send(&conv, "Hello");
        let sys = prepared.request.system.as_deref().unwrap_or("");
        assert!(!sys.contains("Global base"));
        assert!(sys.contains("Current local device time"));
    }

    #[test]
    fn trim_context_drops_old_complete_turns_and_keeps_the_current_turn() {
        let mut request = req();
        request.messages = vec![
            ChatMessage {
                role: MessageRole::User,
                content: "old ".repeat(6_000),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::Assistant,
                content: "old answer".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "最近一轮问题".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::Assistant,
                content: "最近一轮回答".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
            ChatMessage {
                role: MessageRole::User,
                content: "当前问题".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            },
        ];
        trim_context(&mut request, 8_192, &[]).unwrap();
        assert_eq!(request.messages.len(), 3);
        assert_eq!(request.messages[0].content, "最近一轮问题");
        assert_eq!(request.messages[1].content, "最近一轮回答");
        assert_eq!(request.messages[2].content, "当前问题");
    }

    #[test]
    fn trim_context_rejects_an_oversized_current_question() {
        let mut request = req();
        request.messages = vec![ChatMessage {
            role: MessageRole::User,
            content: "x".repeat(20_000),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }];
        assert_eq!(
            trim_context(&mut request, 8_192, &[]).unwrap_err().kind,
            ErrorKind::Invalid
        );
    }

    #[test]
    fn q02r2_09_b06_trim_context_preserves_pinned_old_turns_and_errors_when_pinned_over_budget() {
        let mut request = req();
        let mk = |content: String| ChatMessage {
            role: MessageRole::User,
            content,
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        };
        request.messages = vec![
            mk("old-pinned ".repeat(1_500)),
            mk("middle-droppable ".repeat(4_000)),
            mk("current question".into()),
        ];
        trim_context(&mut request, 8_192, &[true, false, false]).unwrap();
        assert_eq!(request.messages.len(), 2);
        assert!(request.messages[0].content.starts_with("old-pinned "));
        assert_eq!(request.messages[1].content, "current question");

        let mut over = req();
        over.messages = vec![mk("pinned-over ".repeat(6_000)), mk("now".into())];
        let err = trim_context(&mut over, 8_192, &[true, false]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("固定"));
    }

    #[test]
    fn db_custom_title_is_kept() {
        let f = fixture();
        let conv = repo::conversation::create(&f.db.lock().unwrap(), "My title")
            .unwrap()
            .id;
        f.send(&conv, "hello");
        assert_eq!(
            repo::conversation::get(&f.db.lock().unwrap(), &conv)
                .unwrap()
                .title,
            "My title"
        );
    }

    #[test]
    fn db_zh_default_title_is_auto_titled() {
        let f = fixture();
        let conv = repo::conversation::create(&f.db.lock().unwrap(), DEFAULT_TITLE_ZH)
            .unwrap()
            .id;
        f.send(&conv, "  你好，MuseCanvas  ");
        assert_eq!(
            repo::conversation::get(&f.db.lock().unwrap(), &conv)
                .unwrap()
                .title,
            "你好，MuseCanvas"
        );
    }

    #[test]
    fn db_send_rejects_empty_and_unknown_conversation() {
        let f = fixture();
        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        assert_eq!(
            begin_send(&conn, "nope", &target, "hi").unwrap_err().kind,
            ErrorKind::NotFound
        );
        let conv = repo::conversation::create(&conn, DEFAULT_TITLE).unwrap().id;
        assert_eq!(
            begin_send(&conn, &conv, &target, "  ").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert!(repo::message::list(&conn, &conv).unwrap().is_empty());
    }

    #[test]
    fn db_attachment_binding_failure_rolls_back_send_and_auto_title() {
        let f = fixture();
        let target = f.target().unwrap();
        let conv = f.new_conversation();
        let conn = f.db.lock().unwrap();
        let error = begin_send_with_notes_clock_and_bindings(
            &conn, &conv, &target, "hello with attachment", None, None, &[], None, None,
            &crate::clock::SystemClock,
            |conn, user_message_id| {
                crate::repo::asset::attach_to_message(
                    conn, user_message_id, "missing-asset", Some("F1"), None, true,
                )?;
                Ok(())
            },
        ).unwrap_err();
        assert!(!error.message.is_empty());
        assert!(repo::message::list(&conn, &conv).unwrap().is_empty());
        assert_eq!(repo::conversation::get(&conn, &conv).unwrap().title, DEFAULT_TITLE);
        let dangling: i64 = conn.query_row("SELECT COUNT(*) FROM message_assets", [], |row| row.get(0)).unwrap();
        assert_eq!(dangling, 0);
    }

    #[test]
    fn db_send_rejects_unknown_thinking_before_inserting_messages() {
        let f = fixture();
        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, DEFAULT_TITLE).unwrap().id;
        let error = begin_send_with_thinking(
            &conn,
            &conv,
            &target,
            "hello",
            Some(ThinkingSetting::Effort {
                value: "high".into(),
            }),
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert!(repo::message::list(&conn, &conv).unwrap().is_empty());
    }

    #[tokio::test]
    async fn db_error_then_retry_replaces_reply_without_duplicate_user_message() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(&conv, "hi");
        let failing = FakeAdapter::new(vec![
            delta("par"),
            Step::Fail(AppError::new(ErrorKind::Network, "reset")),
        ]);
        run_stream(
            &f.db,
            &failing,
            &p.assistant_message_id,
            p.request,
            CancellationToken::new(),
            |_| {},
        )
        .await;
        let failed = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!(failed.status, MessageStatus::Error);
        assert_eq!(failed.error.map(|e| e.kind), Some(ErrorKind::Network));

        let target = f.target().unwrap();
        let r = begin_retry(&f.db.lock().unwrap(), &p.assistant_message_id, &target).unwrap();
        assert_eq!(r.user_message_id, p.user_message_id);
        let msgs = f.messages(&conv);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, p.user_message_id);
        assert_eq!(
            (msgs[1].id.as_str(), msgs[1].status),
            (r.assistant_message_id.as_str(), MessageStatus::Streaming)
        );
        let contents: Vec<_> = r
            .request
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(contents, vec!["hi"]);

        let ok = FakeAdapter::new(vec![delta("hello")]);
        run_stream(
            &f.db,
            &ok,
            &r.assistant_message_id,
            r.request,
            CancellationToken::new(),
            |_| {},
        )
        .await;
        assert_eq!(
            repo::message::get(&f.db.lock().unwrap(), &r.assistant_message_id)
                .unwrap()
                .status,
            MessageStatus::Done
        );
    }

    #[tokio::test]
    async fn stored_edit_target_is_replayed_into_retried_request() {
use crate::contract::{ArtifactEditTarget, ArtifactEditTargetRef, ArtifactTargetKind};

        let f = fixture();
        let conv = f.new_conversation();
        let dir = std::env::temp_dir().join(format!("mc-retry-edit-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let doc = repo::artifact::create(
            &f.db.lock().unwrap(),
            &dir,
            &conv,
            crate::contract::ArtifactType::Markdown,
            "报告",
            "# 标题\n\n第一段内容\n\n第二段内容",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let edit_target = ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &f.db.lock().unwrap(),
            &dir,
            &conv,
            &doc.id,
            &doc.version_id,
            &edit_target,
        )
        .unwrap();
        let reference = ArtifactEditTargetRef {
            conversation_id: conv.clone(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target: edit_target,
            original_hash: located.original_hash.clone(),
            original_fragment: located.original_fragment.clone(),
        };
        let stored = serde_json::to_string(&reference).unwrap();
        let tools = vec!["artifact.read".to_owned(), "artifact.update".to_owned()];

        let conn = f.db.lock().unwrap();
        let user = repo::message::insert(
            &conn,
            &conv,
            MessageRole::User,
            "把第二段改短",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        repo::message::set_edit_target_json(&conn, &user.id, Some(&stored)).unwrap();
        let failed = repo::message::insert(
            &conn,
            &conv,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();

        // D4: retry replays the stored target note even though the command no longer
        // receives `edit_target` from the frontend, then replaces the failed reply in place.
        // NB: `f.target()` borrows the DB mutex, so it must be resolved before locking `conn`.
        drop(conn);
        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        let (replayed, note) = resolve_stored_edit_target_note(&conn, &dir, &failed.id, &tools)
            .unwrap()
            .expect("stored target must be replayed on retry");
        assert_eq!(replayed, reference);
        let mut prepared =
            begin_retry_with_effective_tools(&conn, &failed.id, &target, None, Some(&tools))
                .unwrap();
        append_system_note(&mut prepared.request, &note);
        let system = prepared.request.system.as_deref().unwrap_or("");
        assert!(system.contains("Targeted edit target selected by the user"));
        assert!(system.contains(&located.original_hash));
        assert!(system.contains("第二段内容"));
        assert_eq!(prepared.user_message_id, user.id);
        assert!(repo::message::get(&conn, &failed.id).is_err());
        assert!(repo::message::get(&conn, &prepared.assistant_message_id).is_ok());
        // The user row keeps the stored target so a later retry can replay it again.
        assert_eq!(
            repo::message::get_edit_target_json(&conn, &user.id).unwrap(),
            Some(stored)
        );
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn db_cancel_marks_cancelled_and_retry_rules() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(&conv, "hi");
        let slow = FakeAdapter::new(vec![delta("so far"), Step::Sleep(Duration::from_secs(30))]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            c2.cancel();
        });
        let mut events = Vec::new();
        run_stream(
            &f.db,
            &slow,
            &p.assistant_message_id,
            p.request,
            cancel,
            |e| events.push(e),
        )
        .await;
        assert_eq!(events.last(), Some(&ChatEvent::Done));
        let msg = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!(
            (msg.content.as_str(), msg.status),
            ("so far", MessageStatus::Cancelled)
        );

        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        // A user message cannot be retried.
        assert_eq!(
            begin_retry(&conn, &p.user_message_id, &target)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let r = begin_retry(&conn, &p.assistant_message_id, &target).unwrap();
        // A reply whose stream task is still alive in this process cannot be retried.
        let active = ActiveStreamGuard::new(&r.assistant_message_id);
        assert_eq!(
            begin_retry(&conn, &r.assistant_message_id, &target)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        drop(active);
        // Once no live task owns it (e.g. the previous process died mid-stream), a
        // streaming row is stale and can be regenerated in place.
        let regenerated = begin_retry(&conn, &r.assistant_message_id, &target).unwrap();
        let regenerated_row = repo::message::get(&conn, &regenerated.assistant_message_id).unwrap();
        assert_eq!(regenerated_row.status, MessageStatus::Streaming);
        assert_eq!(
            begin_retry(&conn, "missing", &target).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn attached_sources_stay_out_of_stored_content_and_are_reused_on_retry() {
        let f = fixture();
        let conv = f.new_conversation();
        let target = f.target().unwrap();
        let sources = vec![AttachedSearchSource {
            id: "S1".into(),
            title: "June Sales Brief".into(),
            url: "https://example.org/june".into(),
            snippet: "Sales rose 18% YoY.".into(),
            published_at: Some("2026-12-01".into()),
            retrieved_at: 1000,
            provider_id: "exa-1".into(),
            provider_name: "Exa Work".into(),
            query: "June auto sales".into(),
        }];
        let p = {
            let conn = f.db.lock().unwrap();
            begin_send_with_options(
                &conn,
                &conv,
                &target,
                "总结六月销量",
                None,
                Some(&[]),
                &sources,
                None,
            )
            .unwrap()
        };
        // Stored user message stays pure (no English excerpt markers).
        let stored_user = repo::message::get(&f.db.lock().unwrap(), &p.user_message_id).unwrap();
        assert_eq!(stored_user.content, "总结六月销量");
        assert_eq!(stored_user.sources.len(), 1);
        assert!(p.request.messages.last().unwrap().content.contains("Sales rose 18% YoY."));
        assert!(p.request.messages.last().unwrap().content.contains("[S1] June Sales Brief"));

        // Fail then retry: saved sources are automatically reused in the retry wire request.
        let failing = FakeAdapter::new(vec![Step::Fail(AppError::new(ErrorKind::Network, "drop"))]);
        run_stream(
            &f.db,
            &failing,
            &p.assistant_message_id,
            p.request,
            CancellationToken::new(),
            |_| {},
        )
        .await;
        let retry_prep = begin_retry(&f.db.lock().unwrap(), &p.assistant_message_id, &target).unwrap();
        assert!(retry_prep.request.messages.last().unwrap().content.contains("Sales rose 18% YoY."));
    }

    #[test]
    fn feature_status_matrix_matches_runtime_rules_without_contradictions() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let registry = ToolRegistry::new();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Codex".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://chatgpt.com/backend-api/codex".into(),
                preset_id: Some("openai-codex".into()),
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        let codex_model = repo::model::add(&conn, &provider.id, "gpt-5.4", "GPT-5.4").unwrap();
        let meta_cache = ModelMetaCache::new();

        // Register dummy artifact.create & unpinned web.search descriptor (never defaults to Tavily).
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        let dir = std::env::temp_dir().join(format!("mc-status-matrix-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::tools::artifact::register(&registry, Arc::new(Mutex::new(repo::test_conn())), dir.clone()).unwrap();

        let empty_mcp = McpStatusSnapshot { configured_count: 0, connected_count: 0, registered_mcp_tools: vec![] };
        let disconnected_mcp = McpStatusSnapshot { configured_count: 1, connected_count: 0, registered_mcp_tools: vec![] };
        let connected_no_tools = McpStatusSnapshot { configured_count: 1, connected_count: 1, registered_mcp_tools: vec!["mcp.srv.echo".into()] };

        // 1. Search OFF + Artifact ON + Global ON + Unknown Codex model -> attemptable
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                tools_enabled: Some(true),
                artifact_enabled: Some(true),
                web_search_mode: Some(WebSearchMode::Off),
                ..Default::default()
            },
        )
        .unwrap();
        let res = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&empty_mcp), &codex_model.id, None).unwrap();
        let art = res.artifact_status.unwrap();
        assert_eq!(art.state, FeatureState::Available);
        assert_eq!(art.label, "可尝试");
        let ws = res.web_search_status.unwrap();
        assert_eq!(ws.state, FeatureState::Disabled);
        assert_eq!(ws.label, "已关闭");
        assert_eq!(res.mcp_status.unwrap().state, FeatureState::NeedsSetup);

        // 2. Manual search without provider/key -> NeedsSetup (NOT ManualOnly!)
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Manual),
                ..Default::default()
            },
        )
        .unwrap();
        let res = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&disconnected_mcp), &codex_model.id, None).unwrap();
        assert_eq!(res.web_search_status.unwrap().state, FeatureState::NeedsSetup);
        assert_eq!(res.mcp_status.as_ref().unwrap().state, FeatureState::Disconnected);
        assert_eq!(res.mcp_status.as_ref().unwrap().label, "未连接");

        // 3. Manual search WITH valid provider & key -> ManualOnly
        let sp = repo::search::create(&conn, crate::contract::SearchProviderKind::Exa, "Exa Work").unwrap();
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                default_search_provider_id: Some(sp.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let res_no_key = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&connected_no_tools), &codex_model.id, None).unwrap();
        assert_eq!(res_no_key.web_search_status.unwrap().state, FeatureState::NeedsSetup);
        assert_eq!(res_no_key.mcp_status.unwrap().state, FeatureState::NoEnabledTools);

        creds.set(&sp.credential_ref, "exa-secret").unwrap();
        let res_manual = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&connected_no_tools), &codex_model.id, None).unwrap();
        assert_eq!(res_manual.web_search_status.unwrap().state, FeatureState::ManualOnly);

        // 4. Model search WITH key + global ON + Unknown model -> Available ("可尝试")
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Model),
                allowed_tools: Some(vec!["web.search".into(), "mcp.srv.echo".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        let res_unknown_attempt = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&connected_no_tools), &codex_model.id, None).unwrap();
        let ws_unknown = res_unknown_attempt.web_search_status.unwrap();
        assert_eq!(ws_unknown.state, FeatureState::Available);
        assert_eq!(ws_unknown.label, "可尝试");
        let mcp_unknown = res_unknown_attempt.mcp_status.unwrap();
        assert_eq!(mcp_unknown.state, FeatureState::Available);
        assert_eq!(mcp_unknown.label, "可尝试");

        // 5. Global switch OFF -> Disabled (even with key & allowed MCP)
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                tools_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let res_global_off = resolve_effective_tools_full(&conn, &creds, Some(&meta_cache), &registry, Some(&connected_no_tools), &codex_model.id, None).unwrap();
        assert_eq!(res_global_off.artifact_status.unwrap().state, FeatureState::Disabled);
        assert_eq!(res_global_off.web_search_status.unwrap().state, FeatureState::Disabled);
        assert_eq!(res_global_off.mcp_status.unwrap().state, FeatureState::Disabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn eligibility_matrix_aligns_ui_status_and_request_tools_across_all_five_model_categories() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let registry = ToolRegistry::new();
        let meta_cache = ModelMetaCache::new();
        let dir = std::env::temp_dir().join(format!("mc-five-cats-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool_db = Arc::new(Mutex::new(repo::test_conn()));
        crate::tools::artifact::register(&registry, tool_db.clone(), dir.clone()).unwrap();
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        crate::tools::task_progress::register(&registry, tool_db).unwrap();

        // Populate third-party catalog with one supported and one unsupported gateway model.
        let catalog_json = r#"{
          "custom": {
            "models": {
              "cat-tools-yes": { "id": "cat-tools-yes", "name": "Cat Yes", "tool_call": true },
              "cat-tools-no": { "id": "cat-tools-no", "name": "Cat No", "tool_call": false }
            }
          }
        }"#;
        let entries =
            crate::provider::catalog::parse_models_dev_json(catalog_json, repo::now_ms()).unwrap();
        crate::provider::catalog::replace_catalog(
            &conn,
            crate::provider::catalog::CATALOG_SOURCE_MODELS_DEV,
            &entries,
        )
        .unwrap();

        let official = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();
        let gateway = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Gateway".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://gateway.example/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();
        let deepseek = repo::provider::create(
            &conn,
            &NewProvider {
                name: "DeepSeek".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.deepseek.com/v1".into(),
                preset_id: Some("deepseek".into()),
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();

        let m_official = repo::model::add(&conn, &official.id, "gpt-5.4", "GPT-5.4").unwrap();
        let m_cat_yes = repo::model::add(&conn, &gateway.id, "cat-tools-yes", "Cat Yes").unwrap();
        let m_unknown = repo::model::add(&conn, &gateway.id, "my-custom-llm", "Custom LLM").unwrap();
        let m_official_no =
            repo::model::add(&conn, &deepseek.id, "deepseek-v3.2-speciale", "Speciale").unwrap();
        let m_cat_no = repo::model::add(&conn, &gateway.id, "cat-tools-no", "Cat No").unwrap();
        let m_non_chat =
            repo::model::add(&conn, &official.id, "text-embedding-3-large", "Embedding").unwrap();

        let sp = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily").unwrap();
        creds.set(&sp.credential_ref, "tvly-secret").unwrap();
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                tools_enabled: Some(true),
                artifact_enabled: Some(true),
                web_search_mode: Some(WebSearchMode::Model),
                default_search_provider_id: Some(sp.id.clone()),
                allowed_tools: Some(vec![
                    "artifact.create".into(),
                    "web.search".into(),
                    "mcp.srv.echo".into(),
                ]),
                ..Default::default()
            },
        )
        .unwrap();
        let mcp_snap = McpStatusSnapshot {
            configured_count: 1,
            connected_count: 1,
            registered_mcp_tools: vec!["mcp.srv.echo".into()],
        };

        // 1 & 2: Official supported and third-party catalog supported -> Available ("可用"), tools sent.
        for model_id in [&m_official.id, &m_cat_yes.id] {
            let av = resolve_effective_tools_full(
                &conn,
                &creds,
                Some(&meta_cache),
                &registry,
                Some(&mcp_snap),
                model_id,
                None,
            )
            .unwrap();
            assert!(av.available);
            assert!(av.blockers.is_empty());
            assert!(av.artifact_available && av.web_search_available);
            assert_eq!(av.artifact_status.as_ref().unwrap().state, FeatureState::Available);
            assert_eq!(av.artifact_status.as_ref().unwrap().label, "可用");
            assert_eq!(av.web_search_status.as_ref().unwrap().label, "可用");
            assert_eq!(av.mcp_status.as_ref().unwrap().label, "可用");
            assert!(!registry.definitions_for(&av.effective_tools).unwrap().is_empty());
        }

        // 3: Unknown custom model -> Available ("可尝试"), tools sent ONLY when enabled & allowed.
        let av_unk = resolve_effective_tools_full(
            &conn,
            &creds,
            Some(&meta_cache),
            &registry,
            Some(&mcp_snap),
            &m_unknown.id,
            None,
        )
        .unwrap();
        assert!(av_unk.available);
        assert!(av_unk.blockers.is_empty());
        assert_eq!(av_unk.artifact_status.as_ref().unwrap().state, FeatureState::Available);
        assert_eq!(av_unk.artifact_status.as_ref().unwrap().label, "可尝试");
        assert_eq!(av_unk.web_search_status.as_ref().unwrap().label, "可尝试");
        assert_eq!(av_unk.mcp_status.as_ref().unwrap().label, "可尝试");
        assert!(!registry.definitions_for(&av_unk.effective_tools).unwrap().is_empty());

        // 4: Explicit unsupported (both official rule and third-party catalog) -> NO tools, text chat intact.
        for model_id in [&m_official_no.id, &m_cat_no.id] {
            let av = resolve_effective_tools_full(
                &conn,
                &creds,
                Some(&meta_cache),
                &registry,
                Some(&mcp_snap),
                model_id,
                None,
            )
            .unwrap();
            assert!(!av.available);
            assert!(av.effective_tools.is_empty());
            assert!(av.blockers.iter().any(|b| b.code == "model_unsupported"));
            assert_eq!(av.artifact_status.as_ref().unwrap().state, FeatureState::Unsupported);
            assert_eq!(av.web_search_status.as_ref().unwrap().state, FeatureState::ManualOnly);
            assert_eq!(av.mcp_status.as_ref().unwrap().state, FeatureState::Unsupported);
        }

        // 5: Non-chat model -> NO tools, explicitly flagged non_chat_model.
        let av_nc = resolve_effective_tools_full(
            &conn,
            &creds,
            Some(&meta_cache),
            &registry,
            Some(&mcp_snap),
            &m_non_chat.id,
            None,
        )
        .unwrap();
        assert!(!av_nc.available);
        assert!(av_nc.effective_tools.is_empty());
        assert!(av_nc.blockers.iter().any(|b| b.code == "non_chat_model"));
        assert_eq!(av_nc.artifact_status.as_ref().unwrap().label, "非对话模型");
        assert_eq!(av_nc.web_search_status.as_ref().unwrap().label, "非对话模型");
        assert_eq!(av_nc.mcp_status.as_ref().unwrap().label, "非对话模型");

        // 6: Empty allowlist MUST produce zero effective_tools even when task.plan is registered.
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                artifact_enabled: Some(false),
                web_search_mode: Some(WebSearchMode::Off),
                allowed_tools: Some(Vec::new()),
                ..Default::default()
            },
        )
        .unwrap();
        let av_empty = resolve_effective_tools_full(
            &conn,
            &creds,
            Some(&meta_cache),
            &registry,
            Some(&mcp_snap),
            &m_unknown.id,
            None,
        )
        .unwrap();
        assert!(!av_empty.available);
        assert!(av_empty.effective_tools.is_empty());
        assert!(av_empty.blockers.iter().any(|b| b.code == "no_allowed_tools"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tool_rejection_auth_ratelimit_timeout_never_resend_and_surface_accurate_errors() {
        let (registry, approvals, _calls) = tool_environment();
        let tool_defs = registry.definitions_for(&["test.lookup".into()]).unwrap();

        // 1. Server explicitly rejects tool parameters -> clear Chinese guidance, single request (no auto-retry).
        let store1 = RecordingStore::default();
        let adapter1 = ScriptedAdapter::new(vec![vec![Step::Fail(AppError::new(
            ErrorKind::Provider,
            "HTTP 400: This model does not support tools parameter",
        ))]]);
        let mut req1 = req();
        req1.tools = tool_defs.clone();
        let out1 = run_stream_with_tools_retry(
            &store1,
            &adapter1,
            "msg-tool-reject",
            req1,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-reject".into(),
                conversation_id: "conv-1".into(),
                enabled_tools: vec!["test.lookup".into()],
                context_budget_tokens: 24_000,
                registry: registry.clone(),
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |_| {},
        )
        .await;
        assert_eq!(adapter1.seen.lock().unwrap().len(), 1, "must never auto-resend on tool rejection");
        assert_eq!(out1.status, MessageStatus::Error);
        let err1 = out1.error.unwrap();
        assert_eq!(err1.kind, ErrorKind::Provider);
        assert!(err1.message.contains("关闭工具"));
        assert!(err1.message.contains("切换支持工具的模型"));
        assert!(err1.message.contains("does not support tools"));

        // 2. 401 Auth, 429 RateLimit, Timeout Network -> preserved verbatim, single request only.
        for (kind, raw_msg) in [
            (ErrorKind::Auth, "HTTP 401: invalid api key"),
            (ErrorKind::RateLimit, "HTTP 429: rate limit exceeded"),
            (ErrorKind::Network, "request timed out: deadline elapsed"),
        ] {
            let store = RecordingStore::default();
            let adapter = ScriptedAdapter::new(vec![vec![Step::Fail(AppError::new(kind, raw_msg))]]);
            let mut r = req();
            r.tools = tool_defs.clone();
            let out = run_stream_with_tools_retry(
                &store,
                &adapter,
                "msg-err",
                r,
                CancellationToken::new(),
                None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                None,
                |_| {},
            )
            .await;
            assert_eq!(adapter.seen.lock().unwrap().len(), 1);
            assert_eq!(out.status, MessageStatus::Error);
            let err = out.error.unwrap();
            assert_eq!(err.kind, kind);
            assert_eq!(err.message, raw_msg);
        }
    }

    #[tokio::test]
    async fn approval_policy_allow_executes_without_prompt_and_deny_blocks_runtime() {
        let store = RecordingStore::default();
        let (registry, approvals, calls) = tool_environment();
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-auto".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"auto"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("auto-done"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut request = req();
        request.tools = registry.definitions_for(&["test.lookup".into()]).unwrap();
        let mut events = Vec::new();
        let outcome = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-auto",
            request,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-auto".into(),
                conversation_id: "conv-auto".into(),
                enabled_tools: vec!["test.lookup".into()],
                context_budget_tokens: 24_000,
                registry: registry.clone(),
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| events.push(ev),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Completed,
                ..
            }
        )));

        // Defense-in-depth: Deny policy rejects at runtime without executing or prompting.
        let store_deny = RecordingStore::default();
        let adapter_deny = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-deny".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"deny"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("denied-reply"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_deny = req();
        req_deny.tools = registry.definitions_for(&["test.lookup".into()]).unwrap();
        let mut deny_events = Vec::new();
        let deny_outcome = run_stream_with_tools_retry(
            &store_deny,
            &adapter_deny,
            "assistant-deny",
            req_deny,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-deny".into(),
                conversation_id: "conv-deny".into(),
                enabled_tools: vec!["test.lookup".into()],
                context_budget_tokens: 24_000,
                registry,
                approvals,
                approval_policy: ToolApprovalPolicy::Deny,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| deny_events.push(ev),
        )
        .await;
        assert_eq!(deny_outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 1); // still only 1 call from Allow
        assert!(!deny_events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        assert!(deny_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Rejected,
                ..
            }
        )));
    }

    #[tokio::test]
    async fn python_exec_respects_allow_ask_and_deny_approval_policies() {
        struct FakePythonExecTool {
            calls: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl crate::tools::AgentTool for FakePythonExecTool {
            fn descriptor(&self) -> crate::tools::ToolDescriptor {
                crate::tools::ToolDescriptor {
                    name: "python.exec".into(),
                    description: "Test-only isolated Python tool".into(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "properties": { "code": { "type": "string" } },
                        "required": ["code"],
                        "additionalProperties": false
                    }),
                    permission: "Local isolated WASM compute sandbox".into(),
                    target: "local WASM sandbox (no network, no host files)".into(),
                    outbound_fields: Vec::new(),
                    result_destination: "current conversation".into(),
                    timeout: Duration::from_secs(2),
                    max_result_bytes: 1024,
                }
            }

            async fn execute(
                &self,
                _context: ToolContext,
                arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<crate::tools::ToolOutput> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(crate::tools::ToolOutput {
                    content: format!(r#"{{"status":"ok","verified":true,"code":{}}}"#, arguments["code"]),
                    summary: "Python 计算已验证（10 ms）".into(),
                    side_effect_committed: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: None,
                    compute_result: None,
                })
            }
        }

        let registry = Arc::new(ToolRegistry::new());
        let calls = Arc::new(AtomicUsize::new(0));
        registry
            .register(Arc::new(FakePythonExecTool {
                calls: calls.clone(),
            }))
            .unwrap();
        let approvals = Arc::new(ToolApprovalManager::new());

        // 1. Allow policy: executes python.exec directly without prompting.
        let store_allow = RecordingStore::default();
        let adapter_allow = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-py-allow".into(),
                    name: "mc_python_exec".into(),
                    arguments: r#"{"code":"print(1 + 1)"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("2"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_allow = req();
        req_allow.tools = registry.definitions_for(&["python.exec".into()]).unwrap();
        let mut allow_events = Vec::new();
        let allow_outcome = run_stream_with_tools_retry(
            &store_allow,
            &adapter_allow,
            "assistant-py-allow",
            req_allow,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-py-allow".into(),
                conversation_id: "conv-py".into(),
                enabled_tools: vec!["python.exec".into()],
                context_budget_tokens: 24_000,
                registry: registry.clone(),
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| allow_events.push(ev),
        )
        .await;
        assert_eq!(allow_outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!allow_events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        assert!(allow_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Running,
                summary,
                ..
            } if summary == "已按会话策略自动允许，正在隔离沙箱中执行"
        )));
        assert!(allow_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Completed,
                ..
            }
        )));

        // 2. Ask policy -> AllowOnce: prompts once with updated risk_note, then executes.
        let store_ask_allow = RecordingStore::default();
        let adapter_ask_allow = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-py-ask-allow".into(),
                    name: "mc_python_exec".into(),
                    arguments: r#"{"code":"print(2 + 2)"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("4"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_ask_allow = req();
        req_ask_allow.tools = registry.definitions_for(&["python.exec".into()]).unwrap();
        let mut ask_allow_events = Vec::new();
        let approvals_for_allow = approvals.clone();
        let ask_allow_outcome = run_stream_with_tools_retry(
            &store_ask_allow,
            &adapter_ask_allow,
            "assistant-py-ask-allow",
            req_ask_allow,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-py-ask-allow".into(),
                conversation_id: "conv-py".into(),
                enabled_tools: vec!["python.exec".into()],
                context_budget_tokens: 24_000,
                registry: registry.clone(),
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| {
                if let ChatEvent::ToolApprovalRequired {
                    ref request_id,
                    ref call_id,
                    ref approval_id,
                    ref tool_name,
                    ref risk_note,
                    ..
                } = ev
                {
                    assert_eq!(tool_name, "python.exec");
                    let note = risk_note.as_deref().unwrap_or_default();
                    assert!(note.contains("自动允许"));
                    assert!(!note.contains("需要你按次确认"));
                    approvals_for_allow
                        .resolve(request_id, call_id, approval_id, ToolApprovalDecision::AllowOnce)
                        .unwrap();
                }
                ask_allow_events.push(ev);
            },
        )
        .await;
        assert_eq!(ask_allow_outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(ask_allow_events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));

        // 3. Ask policy -> Deny: prompts once and blocks execution.
        let store_ask_deny = RecordingStore::default();
        let adapter_ask_deny = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-py-ask-deny".into(),
                    name: "mc_python_exec".into(),
                    arguments: r#"{"code":"print(3 + 3)"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("denied"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_ask_deny = req();
        req_ask_deny.tools = registry.definitions_for(&["python.exec".into()]).unwrap();
        let mut ask_deny_events = Vec::new();
        let approvals_for_deny = approvals.clone();
        let ask_deny_outcome = run_stream_with_tools_retry(
            &store_ask_deny,
            &adapter_ask_deny,
            "assistant-py-ask-deny",
            req_ask_deny,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-py-ask-deny".into(),
                conversation_id: "conv-py".into(),
                enabled_tools: vec!["python.exec".into()],
                context_budget_tokens: 24_000,
                registry: registry.clone(),
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| {
                if let ChatEvent::ToolApprovalRequired {
                    ref request_id,
                    ref call_id,
                    ref approval_id,
                    ..
                } = ev
                {
                    approvals_for_deny
                        .resolve(request_id, call_id, approval_id, ToolApprovalDecision::Deny)
                        .unwrap();
                }
                ask_deny_events.push(ev);
            },
        )
        .await;
        assert_eq!(ask_deny_outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(ask_deny_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Rejected,
                ..
            }
        )));

        // 4. Deny policy: rejects immediately without prompting or executing.
        let store_deny = RecordingStore::default();
        let adapter_deny = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-py-deny".into(),
                    name: "mc_python_exec".into(),
                    arguments: r#"{"code":"print(4 + 4)"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("policy-denied"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_deny = req();
        req_deny.tools = registry.definitions_for(&["python.exec".into()]).unwrap();
        let mut deny_events = Vec::new();
        let deny_outcome = run_stream_with_tools_retry(
            &store_deny,
            &adapter_deny,
            "assistant-py-deny",
            req_deny,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-py-deny".into(),
                conversation_id: "conv-py".into(),
                enabled_tools: vec!["python.exec".into()],
                context_budget_tokens: 24_000,
                registry,
                approvals,
                approval_policy: ToolApprovalPolicy::Deny,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| deny_events.push(ev),
        )
        .await;
        assert_eq!(deny_outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!deny_events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        assert!(deny_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Rejected,
                ..
            }
        )));
    }

    #[test]
    fn resolve_effective_tools_respects_session_web_search_toggle_and_deny_policy() {
        let conn = repo::test_conn();
        let creds = crate::contract::InMemoryCredentialStore::new();
        let registry = ToolRegistry::new();
        let official = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &official.id, "gpt-5.4", "GPT-5.4").unwrap();
        let sp = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily").unwrap();
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                default_search_provider_id: Some(sp.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        creds.set(&sp.credential_ref, "tvly-key").unwrap();
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        let dir = std::env::temp_dir().join(format!("mc-toggle-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::tools::artifact::register(&registry, Arc::new(Mutex::new(repo::test_conn())), dir.clone()).unwrap();

        let on = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            Some(ToolApprovalPolicy::Ask),
        )
        .unwrap();
        assert!(on.web_search_available);
        assert!(on.effective_tools.iter().any(|t| t == "web.search"));

        let off = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(false),
            Some(ToolApprovalPolicy::Ask),
        )
        .unwrap();
        assert!(!off.web_search_available);
        assert!(off.artifact_available);
        assert!(!off.blockers.iter().any(|b| b.code == "web_search_disabled"));
        assert_eq!(off.web_search_status.unwrap().state, FeatureState::Disabled);

        let denied = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            Some(ToolApprovalPolicy::Deny),
        )
        .unwrap();
        assert!(!denied.available);
        assert!(denied.effective_tools.is_empty());
        assert!(denied.blockers.iter().any(|b| b.code == "policy_denied"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn streams_reasoning_persists_to_sqlite_and_computes_tps() {
        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let conv = repo::conversation::create(&conn.lock().unwrap(), "TPS").unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();

        let adapter = FakeAdapter::new(vec![
            Step::Chunk(StreamChunk::ReasoningDelta("Plan A. ".into())),
            Step::Sleep(Duration::from_millis(80)),
            Step::Chunk(StreamChunk::ReasoningDelta("Plan B.".into())),
            Step::Chunk(StreamChunk::Delta("Final answer".into())),
            Step::Sleep(Duration::from_millis(80)),
            Step::Chunk(StreamChunk::Usage(Usage {
                input_tokens: 10,
                output_tokens: 40,
                reasoning_tokens: Some(15),
                ..Default::default()
            })),
        ]);
        let mut events = Vec::new();
        let outcome = run_stream(
            conn.as_ref(),
            &adapter,
            &msg.id,
            req(),
            CancellationToken::new(),
            |e| events.push(e),
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events
            .iter()
            .any(|e| matches!(e, ChatEvent::ReasoningDelta { text } if text == "Plan A. ")));
        let persisted = repo::message::get(&conn.lock().unwrap(), &msg.id).unwrap();
        assert_eq!(persisted.content, "Final answer");
        assert_eq!(persisted.reasoning_content.as_deref(), Some("Plan A. Plan B."));
        let u = persisted.usage.expect("usage persisted");
        assert_eq!(u.input_tokens, 10);
        assert_eq!(u.output_tokens, 40);
        assert_eq!(u.reasoning_tokens, Some(15));
        let duration_ms = u.duration_ms.expect("duration_ms computed");
        assert!(duration_ms >= 100, "expected >= 100ms, got {duration_ms}");
        let tps = u.tps.expect("tps computed");
        assert!(tps > 10.0 && tps < 1000.0, "unexpected tps: {tps}");
        assert_eq!(
            persisted.blocks,
            vec![
                MessageBlock::Thinking {
                    text: "Plan A. Plan B.".into()
                },
                MessageBlock::Text {
                    text: "Final answer".into()
                },
            ]
        );
    }

    #[tokio::test]
    async fn artifact_retry_after_invalid_fields_commits_only_corrected_draft() {
        let conn=Arc::new(Mutex::new(repo::test_conn()));
        let conv=repo::conversation::create(&conn.lock().unwrap(),"retry").unwrap();
        let msg=repo::message::insert(&conn.lock().unwrap(),&conv.id,MessageRole::Assistant,"",MessageStatus::Streaming,None).unwrap();
        let registry=Arc::new(ToolRegistry::new());
        let dir=std::env::temp_dir().join(repo::new_id());
        crate::tools::artifact::register(&registry,conn.clone(),dir.clone()).unwrap();
        let enabled_tools=vec!["artifact.create".to_string()];
        let mut request=req();
        request.tools=registry.definitions_for(&enabled_tools).unwrap();
        let make=|id:&str, delta:Value|{
            let spec=serde_json::json!({"schemaVersion":2,"layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},"components":{"m":{"type":"Metric","name":"Sales","props":{"label":"Sales","value":1,"delta":delta}}},"tray":[]});
            vec![Step::Chunk(StreamChunk::ToolCall(ToolCall{id:id.into(),name:"mc_artifact_create".into(),
                arguments:serde_json::json!({"type":"composition","title":"Report","content":spec}).to_string()})),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls))]
        };
        let adapter=ScriptedAdapter::new(vec![make("bad",serde_json::json!(42)),make("fixed",serde_json::json!("+42%")),vec![Step::Chunk(StreamChunk::Delta("ok".into())),Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))]]);
        let runtime=ToolRunContext{conversation_id:conv.id.clone(),request_id:repo::new_id(),registry,approvals:tool_environment().1,enabled_tools,context_budget_tokens:16000,pinned_search:None,browser:None,fetch_pipeline:None,db:None,attachment_excerpts:vec![],approval_policy:ToolApprovalPolicy::Allow};
        let outcome=run_stream_with_tools_and_images(conn.as_ref(),&adapter,&msg.id,request,vec![],CancellationToken::new(),None::<fn()->std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,Some(runtime),|_|{}).await;
        assert_eq!(outcome.status,MessageStatus::Done);
        let seen=adapter.seen.lock().unwrap();
        let hint=&seen[1].messages.last().unwrap().content;
        assert!(hint.contains("delta") && hint.contains("string"),"{hint}");
        let db=conn.lock().unwrap();
        let saved=repo::message::get(&db,&msg.id).unwrap();
        let failure=&saved.tool_calls[0];
        assert!(!failure.side_effect_committed && !failure.outcome_uncertain);
        assert!(!failure.summary.contains("delta") && failure.summary.contains("数据"));
        assert_eq!(repo::artifact::list(&db,&conv.id).unwrap().len(),1);
    }

    #[tokio::test]
    async fn composition_drafts_ask_once_before_commit_and_deny_saves_nothing() {
        let conn=Arc::new(Mutex::new(repo::test_conn()));
        let conv=repo::conversation::create(&conn.lock().unwrap(),"ask").unwrap();
        let registry=Arc::new(ToolRegistry::new());
        let dir=std::env::temp_dir().join(repo::new_id());
        crate::tools::artifact::register(&registry,conn.clone(),dir.clone()).unwrap();
        let spec=serde_json::json!({"schemaVersion":2,"layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},"components":{"m":{"type":"Metric","name":"Sales","props":{"label":"Sales","value":1}}},"tray":[]});
        let run=|decision:ToolApprovalDecision|{
            let conn=conn.clone();
            let registry=registry.clone();
            let approvals=tool_environment().1;
            let conv=conv.id.clone();
            let spec=spec.clone();
            async move {
                let msg=repo::message::insert(&conn.lock().unwrap(),&conv,MessageRole::Assistant,"",MessageStatus::Streaming,None).unwrap();
                let msg_id=msg.id.clone();
                let adapter=ScriptedAdapter::new(vec![
                    vec![Step::Chunk(StreamChunk::ToolCall(ToolCall{id:"c1".into(),name:"mc_artifact_create".into(),arguments:serde_json::json!({"type":"composition","title":"Report","content":spec}).to_string()})),Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls))],
                    vec![Step::Chunk(StreamChunk::Delta("ready".into())),Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))]]);
                let mut request=req();
                request.tools=registry.definitions_for(&["artifact.create".into()]).unwrap();
                let runtime=ToolRunContext{conversation_id:conv.clone(),request_id:repo::new_id(),registry,approvals:approvals.clone(),enabled_tools:vec!["artifact.create".into()],context_budget_tokens:16000,pinned_search:None,browser:None,fetch_pipeline:None,db:None,attachment_excerpts:vec![],approval_policy:ToolApprovalPolicy::Ask};
                let (sender,mut receiver)=tokio::sync::mpsc::unbounded_channel();
                let fut=run_stream_with_tools_and_images(conn.as_ref(),&adapter,&msg_id,request,vec![],CancellationToken::new(),None::<fn()->std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,Some(runtime),move|event|{let _=sender.send(event);});
                tokio::pin!(fut);
                let mut prompts=vec![];
                let outcome=loop{
                    tokio::select!{
                        outcome=&mut fut=>break outcome,
                        event=receiver.recv()=>{
                            let Some(event)=event else {continue};
                            if let ChatEvent::ToolApprovalRequired{request_id,call_id,approval_id,tool_name,..}=event {
                                prompts.push(tool_name);
                                approvals.resolve(&request_id,&call_id,&approval_id,decision).unwrap();
                            }
                        }
                    }
                };
                (outcome,msg_id.clone(),prompts)
            }
        };
        let (outcome,_,prompts)=run(ToolApprovalDecision::AllowOnce).await;
        assert_eq!(outcome.status,MessageStatus::Done);
        // Staging is side-effect free, so the only prompt is the single save confirmation.
        assert_eq!(prompts,vec!["artifact.commit".to_string()]);
        assert_eq!(repo::artifact::list(&conn.lock().unwrap(),&conv.id).unwrap().len(),1);
        let (outcome,denied,prompts)=run(ToolApprovalDecision::Deny).await;
        assert_eq!(outcome.status,MessageStatus::Done);
        assert_eq!(prompts,vec!["artifact.commit".to_string()]);
        assert_eq!(repo::artifact::list(&conn.lock().unwrap(),&conv.id).unwrap().len(),1);
        let saved=repo::message::get(&conn.lock().unwrap(),&denied).unwrap();
        assert_eq!(saved.tool_calls[0].status,ToolCallStatus::Rejected);
        assert!(!saved.tool_calls[0].side_effect_committed);
        let _=std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn guide_gate_flow_blocks_then_allows_the_unchanged_retry_without_prompting_for_the_guide() {
        let conn=Arc::new(Mutex::new(repo::test_conn()));
        let conv=repo::conversation::create(&conn.lock().unwrap(),"gate").unwrap();
        let registry=Arc::new(ToolRegistry::new());
        let dir=std::env::temp_dir().join(repo::new_id());
        crate::tools::artifact::register_guarded(&registry,conn.clone(),dir.clone()).unwrap();
        let msg=repo::message::insert(&conn.lock().unwrap(),&conv.id,MessageRole::Assistant,"",MessageStatus::Streaming,None).unwrap();
        let create_args=serde_json::json!({"type":"markdown","title":"Notes","content":"# Notes\n\nBody"}).to_string();
        let call=|id:&str,name:&str,args:String|vec![Step::Chunk(StreamChunk::ToolCall(ToolCall{id:id.into(),name:name.into(),arguments:args})),Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls))];
        let adapter=ScriptedAdapter::new(vec![
            call("c1","mc_artifact_create",create_args.clone()),
            call("c2","mc_artifact_guide",serde_json::json!({"type":"markdown"}).to_string()),
            call("c3","mc_artifact_create",create_args),
            vec![Step::Chunk(StreamChunk::Delta("done".into())),Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))]]);
        let enabled=crate::tools::artifact::with_guide_tool(&registry,vec!["artifact.create".into()]);
        assert!(enabled.iter().any(|t|t=="artifact.guide"));
        let mut request=req();
        request.tools=registry.definitions_for(&enabled).unwrap();
        let approvals=tool_environment().1;
        let runtime=ToolRunContext{conversation_id:conv.id.clone(),request_id:repo::new_id(),registry:registry.clone(),approvals:approvals.clone(),enabled_tools:enabled,context_budget_tokens:16000,pinned_search:None,browser:None,fetch_pipeline:None,db:None,attachment_excerpts:vec![],approval_policy:ToolApprovalPolicy::Ask};
        let (sender,mut receiver)=tokio::sync::mpsc::unbounded_channel();
        let fut=run_stream_with_tools_and_images(conn.as_ref(),&adapter,&msg.id,request,vec![],CancellationToken::new(),None::<fn()->std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,Some(runtime),move|event|{let _=sender.send(event);});
        tokio::pin!(fut);
        let mut prompts=vec![];
        let outcome=loop{
            tokio::select!{
                outcome=&mut fut=>break outcome,
                event=receiver.recv()=>{
                    let Some(event)=event else {continue};
                    if let ChatEvent::ToolApprovalRequired{request_id,call_id,approval_id,tool_name,..}=event {
                        prompts.push(tool_name);
                        approvals.resolve(&request_id,&call_id,&approval_id,ToolApprovalDecision::AllowOnce).unwrap();
                    }
                }
            }
        };
        assert_eq!(outcome.status,MessageStatus::Done);
        // The blocked create never reached approval, the guide needs none, the retried create asks once.
        assert_eq!(prompts,vec!["artifact.create".to_string()]);
        let seen=adapter.seen.lock().unwrap();
        let hint=&seen[1].messages.last().unwrap().content;
        assert!(hint.contains("artifact.guide") && hint.contains("markdown"),"{hint}");
        let db=conn.lock().unwrap();
        assert_eq!(repo::artifact::list(&db,&conv.id).unwrap().len(),1);
        let saved=repo::message::get(&db,&msg.id).unwrap();
        assert_eq!(saved.tool_calls.len(),3);
        assert_eq!(saved.tool_calls[0].status,ToolCallStatus::Failed);
        assert!(!saved.tool_calls[0].outcome_uncertain);
        assert_eq!(saved.tool_calls[1].tool_name,"artifact.guide");
        assert_eq!(saved.tool_calls[1].status,ToolCallStatus::Completed);
        assert_eq!(saved.tool_calls[2].status,ToolCallStatus::Completed);
        let _=std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn interleaved_thinking_with_tools_and_text_preserves_exact_block_order() {
        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let conv = repo::conversation::create(&conn.lock().unwrap(), "Interleaved").unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();

        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ReasoningDelta("First thought".into())),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-interleaved-1".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"weather"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ReasoningDelta("Second thought".into())),
                Step::Chunk(StreamChunk::Delta("Part 1. ".into())),
                Step::Chunk(StreamChunk::ReasoningDelta("Third thought".into())),
                Step::Chunk(StreamChunk::Delta("Part 2.".into())),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let (registry, approvals, _calls) = tool_environment();
        let mut request = req();
        request.tools = registry.definitions_for(&["test.lookup".to_owned()]).unwrap();
        let tool_runtime = ToolRunContext {
            conversation_id: conv.id.clone(),
            request_id: "req-interleaved".into(),
            registry,
            approvals,
            enabled_tools: vec!["test.lookup".into()],
            context_budget_tokens: 16_000,
            pinned_search: None,
            browser: None,
            fetch_pipeline: None,
            db: None,
            attachment_excerpts: Vec::new(),
            approval_policy: ToolApprovalPolicy::Allow,
        };

        let outcome = run_stream_with_tools_and_images(
            conn.as_ref(),
            &adapter,
            &msg.id,
            request,
            Vec::new(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(tool_runtime),
            |_| {},
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Done);
        let persisted = repo::message::get(&conn.lock().unwrap(), &msg.id).unwrap();
        assert_eq!(persisted.content, "Part 1. Part 2.");
        assert_eq!(
            persisted.reasoning_content.as_deref(),
            Some("First thought\n\nSecond thought\n\nThird thought")
        );
        assert_eq!(
            persisted.blocks,
            vec![
                MessageBlock::Thinking {
                    text: "First thought".into()
                },
                MessageBlock::ToolCall {
                    call_id: "call-interleaved-1".into()
                },
                MessageBlock::Thinking {
                    text: "Second thought".into()
                },
                MessageBlock::Text {
                    text: "Part 1. ".into()
                },
                MessageBlock::Thinking {
                    text: "Third thought".into()
                },
                MessageBlock::Text {
                    text: "Part 2.".into()
                },
            ]
        );
    }

    #[tokio::test]
    async fn tool_failure_preserves_prior_thinking_blocks_and_allows_retry_for_read_only_tools() {
        struct FailingWebSearch;

        #[async_trait]
        impl crate::tools::web_search::SearchProvider for FailingWebSearch {
            fn id(&self) -> &'static str {
                "tavily"
            }

            async fn search(
                &self,
                _query: &crate::tools::web_search::SearchQuery,
                _cancel: CancellationToken,
            ) -> AppResult<crate::contract::WebSearchResult> {
                Err(AppError::new(
                    ErrorKind::RateLimit,
                    "Tavily search rate limit was reached",
                ))
            }
        }

        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let provider = repo::provider::create(
            &conn.lock().unwrap(),
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model =
            repo::model::add(&conn.lock().unwrap(), &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn.lock().unwrap(), "Search fail").unwrap();
        let _user = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::User,
            "帮我搜一下最新数据",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model.id),
        )
        .unwrap();

        let registry = Arc::new(ToolRegistry::new());
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        let enabled_tools = vec!["web.search".to_owned()];
        let mut request = req();
        request.tools = registry.definitions_for(&enabled_tools).unwrap();

        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ReasoningDelta("先思考检索关键词".into())),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-search-1".into(),
                    name: "mc_web_search".into(),
                    arguments: r#"{"query":"2026 Q4 report"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![Step::Fail(AppError::new(
                ErrorKind::Provider,
                "upstream failed after tool",
            ))],
        ]);

        let pinned = PinnedSearchProvider {
            id: "sp-1".into(),
            kind: crate::contract::SearchProviderKind::Tavily,
            name: "Tavily".into(),
            revision: 1,
            credential_ref: "ref-1".into(),
        };
        let tool_runtime = ToolRunContext {
            conversation_id: conv.id.clone(),
            request_id: "req-search-fail".into(),
            registry,
            approvals: tool_environment().1,
            enabled_tools,
            context_budget_tokens: 16_000,
            pinned_search: Some((pinned, Arc::new(FailingWebSearch))),
            browser: None,
            fetch_pipeline: None,
            db: None,
            attachment_excerpts: Vec::new(),
            approval_policy: ToolApprovalPolicy::Allow,
        };

        let outcome = run_stream_with_tools_and_images(
            conn.as_ref(),
            &adapter,
            &msg.id,
            request,
            Vec::new(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(tool_runtime),
            |_| {},
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Error);
        let persisted = repo::message::get(&conn.lock().unwrap(), &msg.id).unwrap();
        assert_eq!(
            persisted.reasoning_content.as_deref(),
            Some("先思考检索关键词")
        );
        assert_eq!(
            persisted.blocks,
            vec![
                MessageBlock::Thinking {
                    text: "先思考检索关键词".into()
                },
                MessageBlock::ToolCall {
                    call_id: "call-search-1".into()
                },
            ]
        );
        assert_eq!(persisted.tool_calls.len(), 1);
        let call = &persisted.tool_calls[0];
        assert_eq!(call.status, ToolCallStatus::Failed);
        assert!(!call.side_effect_committed);
        assert!(!call.outcome_uncertain);
        assert!(call.summary.contains("过于频繁"));

        // Read-only tool failure must not block retrying the failed assistant message.
        let target = ChatTarget {
            model,
            config: ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url: provider.base_url,
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        let retried = begin_retry(&conn.lock().unwrap(), &msg.id, &target);
        assert!(retried.is_ok(), "expected retry to succeed: {retried:?}");
    }

    fn test_target_for(conn: &Connection) -> (ChatTarget, String) {
        let provider = repo::provider::create(
            conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = ChatTarget {
            model: model.clone(),
            config: ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url: provider.base_url.clone(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        (target, model.id)
    }

    #[test]
    fn recover_interrupted_messages_marks_only_stale_assistant_rows_cancelled() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Recover").unwrap();
        let user = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let pending = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Pending,
            None,
        )
        .unwrap();
        let streaming = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "partial",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();
        let done = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "ok",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let errored = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "bad",
            MessageStatus::Error,
            None,
        )
        .unwrap();

        let repaired = recover_interrupted_messages(&conn).unwrap();
        assert_eq!(repaired, 2);
        assert_eq!(
            repo::message::get(&conn, &pending.id).unwrap().status,
            MessageStatus::Cancelled
        );
        let streaming_row = repo::message::get(&conn, &streaming.id).unwrap();
        assert_eq!(streaming_row.status, MessageStatus::Cancelled);
        assert_eq!(streaming_row.content, "partial");
        assert_eq!(
            repo::message::get(&conn, &done.id).unwrap().status,
            MessageStatus::Done
        );
        assert_eq!(
            repo::message::get(&conn, &errored.id).unwrap().status,
            MessageStatus::Error
        );
        assert_eq!(
            repo::message::get(&conn, &user.id).unwrap().status,
            MessageStatus::Done
        );
        // Idempotent: a second startup finds nothing left to repair.
        assert_eq!(recover_interrupted_messages(&conn).unwrap(), 0);
    }

    #[test]
    fn context_notes_merge_into_current_user_turn_and_count_toward_budget() {
        let conn = repo::test_conn();
        let (target, _model_id) = test_target_for(&conn);
        let conv = repo::conversation::create(&conn, "Notes").unwrap();
        let notes = "[已选附件: report.pdf (sha256=abc)]\n第一页内容";
        let prepared = begin_send_with_notes(
            &conn,
            &conv.id,
            &target,
            "总结一下",
            None,
            Some(&[]),
            &[],
            None,
            Some(notes),
        )
        .unwrap();
        let user_messages: Vec<_> = prepared
            .request
            .messages
            .iter()
            .filter(|m| m.role == MessageRole::User)
            .collect();
        assert_eq!(user_messages.len(), 1, "notes must not become a second user message");
        assert!(user_messages[0].content.starts_with("总结一下"));
        assert!(user_messages[0].content.contains("第一页内容"));
        // The persisted user message stays clean prose without attachment excerpts.
        let stored = repo::message::get(&conn, &prepared.user_message_id).unwrap();
        assert_eq!(stored.content, "总结一下");

        // Notes that overflow the conservative context budget fail cleanly and roll back
        // (no dangling user/assistant rows are left behind).
        let before = repo::message::list(&conn, &conv.id).unwrap().len();
        let huge = "x".repeat(1_500_000);
        let err = begin_send_with_notes(
            &conn,
            &conv.id,
            &target,
            "再总结",
            None,
            Some(&[]),
            &[],
            None,
            Some(&huge),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert_eq!(repo::message::list(&conn, &conv.id).unwrap().len(), before);
    }

    #[test]
    fn resolve_edit_target_note_validates_scope_version_hash_and_tools() {
use crate::contract::{ArtifactEditTarget, ArtifactEditTargetRef, ArtifactTargetKind};

        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-edit-target-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "Edit target").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "报告",
            "# 标题\n\n第一段内容\n\n第二段内容",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let target = ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            &target,
        )
        .unwrap();
        let reference = ArtifactEditTargetRef {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target: target.clone(),
            original_hash: located.original_hash.clone(),
            original_fragment: located.original_fragment.clone(),
        };
        let tools = vec!["artifact.read".to_owned(), "artifact.update".to_owned()];

        let note = resolve_edit_target_note(&conn, &dir, &conv.id, &reference, &tools).unwrap();
        assert!(note.contains("Targeted edit target selected by the user"));
        assert!(note.contains(&located.original_hash));
        assert!(note.contains("第二段内容"));

        // PC-004: the model-facing metadata must parse as JSON and its `target` object must not
        // contain any null fields (the model copies it verbatim into artifact.update.target, and
        // the tool schema rejects null for string/integer fields).
        let note_prefix = "Targeted edit target selected by the user for THIS message (only this fragment should change; do not mention internal IDs in prose):\n";
        let after_prefix = note.strip_prefix(note_prefix).expect("note must start with the metadata header");
        let metadata_end = after_prefix.find("\n\nOriginal fragment").expect("note must delimit the metadata block");
        let metadata: Value = serde_json::from_str(&after_prefix[..metadata_end]).expect("metadata block must be valid JSON");
        assert_eq!(metadata["artifactId"], doc.id);
        assert_eq!(metadata["versionId"], doc.version_id);
        assert_eq!(metadata["originalHash"], located.original_hash);
        let target_obj = metadata["target"].as_object().expect("target must be an object");
        assert!(target_obj.values().all(|value| !value.is_null()), "target metadata contained null fields: {target_obj:?}");
        assert_eq!(target_obj["kind"], "wholeDocument");
        assert!(note.contains("call artifact.update with artifactId, baseVersionId"));
        assert!(note.contains("Do not add originalHash"));

        // PC-004 regression for a paragraph-scoped target (nodeId/occurrence are None on the struct
// and must be omitted from the note's target object; startLine/endLine/paragraphIndex and
// previewText are Some and must be kept).
        let paragraph_target = ArtifactEditTarget {
            kind: ArtifactTargetKind::MarkdownParagraph,
            start_line: Some(3),
            end_line: Some(3),
            paragraph_index: Some(1),
            heading_path: vec!["标题".to_string()],
            preview_text: Some("第一段内容".to_string()),
            ..target.clone()
        };
        let located_para = repo::artifact::locate_target_contract(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            &paragraph_target,
        )
        .expect("line 3 of the test document must be locatable as a markdown paragraph");
        let paragraph_reference = ArtifactEditTargetRef {
            target: paragraph_target,
            original_hash: located_para.original_hash.clone(),
            original_fragment: located_para.original_fragment.clone(),
            ..reference.clone()
        };
        let paragraph_note = resolve_edit_target_note(&conn, &dir, &conv.id, &paragraph_reference, &tools).unwrap();
        let paragraph_after = paragraph_note.strip_prefix(note_prefix).unwrap();
        let paragraph_end = paragraph_after.find("\n\nOriginal fragment").unwrap();
        let paragraph_metadata: Value = serde_json::from_str(&paragraph_after[..paragraph_end]).unwrap();
        let paragraph_obj = paragraph_metadata["target"].as_object().unwrap();
        assert_eq!(paragraph_obj["kind"], "markdownParagraph");
        assert_eq!(paragraph_obj["startLine"], 3);
        assert_eq!(paragraph_obj["endLine"], 3);
        assert!(paragraph_obj.get("paragraphIndex").is_some());
        assert!(paragraph_obj.values().all(|value| !value.is_null()), "paragraph target metadata contained null fields: {paragraph_obj:?}");
        assert!(paragraph_obj.get("nodeId").is_none());
        assert!(paragraph_obj.get("occurrence").is_none());
        // The note's target object must satisfy the real artifact.update target schema as-is.
        assert!(!paragraph_note.contains("\":null"));
        let registry = ToolRegistry::new();
        crate::tools::artifact::register(
            &registry,
            Arc::new(Mutex::new(crate::repo::test_conn())),
            std::env::temp_dir(),
        )
        .unwrap();
        let update_schema = registry
            .definitions_for(&["artifact.update".to_owned()])
            .unwrap()[0]
            .parameters
            .clone();
        let target_schema = &update_schema["properties"]["target"];
        crate::tools::validate_arguments(
            &serde_json::json!({
                "type": "object",
                "properties": { "target": target_schema.clone() },
                "required": ["target"],
                "additionalProperties": false
            }),
            &serde_json::json!({ "target": paragraph_metadata["target"].clone() }),
        )
        .unwrap();

        // Wrong conversation scope.
        assert_eq!(
            resolve_edit_target_note(&conn, &dir, "other-conv", &reference, &tools)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        // Artifact tools not enabled for this turn.
        assert_eq!(
            resolve_edit_target_note(&conn, &dir, &conv.id, &reference, &[])
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        // Tampered fragment hash.
        let mut tampered = reference.clone();
        tampered.original_hash = "deadbeef".into();
        assert!(resolve_edit_target_note(&conn, &dir, &conv.id, &tampered, &tools)
            .unwrap_err()
            .message
            .contains("发生变化"));
        // Unlocatable target (line range far outside the document).
        let mut unlocatable = reference.clone();
        unlocatable.target = ArtifactEditTarget {
            kind: ArtifactTargetKind::CodeLines,
            start_line: Some(999),
            end_line: Some(1000),
            ..ArtifactEditTarget {
                kind: ArtifactTargetKind::CodeLines,
                node_id: None,
                start_line: None,
                end_line: None,
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: None,
            }
        };
        assert!(resolve_edit_target_note(&conn, &dir, &conv.id, &unlocatable, &tools).is_err());

        // After the artifact moves to v2, the old target is rejected as stale before any
        // message rows are written.
        repo::artifact::update(
            &conn,
            &dir,
            &doc.id,
            &doc.version_id,
            "# 标题\n\n第一段内容\n\n第二段内容（已更新）",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let stale_err = resolve_edit_target_note(&conn, &dir, &conv.id, &reference, &tools)
            .unwrap_err();
        assert_eq!(stale_err.kind, ErrorKind::Invalid);
        assert!(stale_err.message.contains("新版本"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_stored_edit_target_note_replays_only_for_retryable_reply() {
use crate::contract::{
            ArtifactEditTarget, ArtifactEditTargetRef, ArtifactTargetKind, MessageRole,
            MessageStatus,
        };

        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-edit-retry-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "Edit retry").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "报告",
            "# 标题\n\n第一段内容\n\n第二段内容",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let target = ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            &target,
        )
        .unwrap();
        let reference = ArtifactEditTargetRef {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target: target.clone(),
            original_hash: located.original_hash.clone(),
            original_fragment: located.original_fragment.clone(),
        };
        let stored = serde_json::to_string(&reference).unwrap();
        let tools = vec!["artifact.read".to_owned(), "artifact.update".to_owned()];

        // (1) No stored target on the preceding user message → nothing to replay.
        let u0 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "普通消息",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let a0 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();
        assert_eq!(u0.role, MessageRole::User);
        assert!(resolve_stored_edit_target_note(&conn, &dir, &a0.id, &tools)
            .unwrap()
            .is_none());

        // (2) A failed reply whose user message stored the target replays the exact note.
        let u1 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "改一下第二段",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        repo::message::set_edit_target_json(&conn, &u1.id, Some(&stored)).unwrap();
        let a1 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();
        let (replayed, note) = resolve_stored_edit_target_note(&conn, &dir, &a1.id, &tools)
            .unwrap()
            .expect("stored target must replay for a failed latest reply");
        assert_eq!(replayed, reference);
        assert_eq!(
            note,
            resolve_edit_target_note(&conn, &dir, &conv.id, &reference, &tools).unwrap()
        );
        assert!(note.contains("Targeted edit target selected by the user"));

        // (3) Not the latest message → `None` (begin_retry reports the canonical error).
        let u2 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "再改一次",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        repo::message::set_edit_target_json(&conn, &u2.id, Some(&stored)).unwrap();
        assert!(resolve_stored_edit_target_note(&conn, &dir, &a1.id, &tools)
            .unwrap()
            .is_none());

        // (4) Completed reply → `None` (only failed/cancelled/pending/streaming are retryable).
        let a2 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "好了",
            MessageStatus::Done,
            Some("m"),
        )
        .unwrap();
        assert!(resolve_stored_edit_target_note(&conn, &dir, &a2.id, &tools)
            .unwrap()
            .is_none());
        repo::message::delete(&conn, &a2.id).unwrap();

        // (5) Malformed stored JSON surfaces as an actionable invalid error.
        repo::message::set_edit_target_json(&conn, &u2.id, Some("{not-json")).unwrap();
        let a_bad = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();
        let bad_err = resolve_stored_edit_target_note(&conn, &dir, &a_bad.id, &tools).unwrap_err();
        assert_eq!(bad_err.kind, ErrorKind::Invalid);
        assert!(bad_err.message.contains("重新选择"));
        repo::message::delete(&conn, &a_bad.id).unwrap();
        repo::message::set_edit_target_json(&conn, &u2.id, Some(&stored)).unwrap();

        // (6) Once the artifact moves to v2 the stored target is stale: the error is raised
        // BEFORE any retry mutation, and the failed reply row is still present afterwards.
        let a3 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();
        repo::artifact::update(
            &conn,
            &dir,
            &doc.id,
            &doc.version_id,
            "# 标题\n\n第一段内容\n\n第二段内容（已更新）",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let err = resolve_stored_edit_target_note(&conn, &dir, &a3.id, &tools)
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("新版本"));
        assert!(repo::message::get(&conn, &a3.id).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_system_note_keeps_existing_system_prompt() {
        let mut request = ChatRequest {
            model: "m".into(),
            system: Some("BASE".into()),
            messages: Vec::new(),
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: ReasoningSummaryMode::default(),
        };
        append_system_note(&mut request, "TARGET_NOTE");
        assert_eq!(request.system.as_deref(), Some("BASE\n\nTARGET_NOTE"));
        append_system_note(&mut request, "   ");
        assert_eq!(request.system.as_deref(), Some("BASE\n\nTARGET_NOTE"));
    }

    #[test]
    fn output_formatting_skill_enforces_end_citations_with_clickable_links() {
        assert!(OUTPUT_FORMATTING_SKILL.contains("Place references at the end"));
        assert!(OUTPUT_FORMATTING_SKILL.contains("clickable Markdown hyperlink"));
        let combined = crate::projects::prompt::attach_builtin_rules(
            Some("USER_RULE".to_owned()),
            &[OUTPUT_FORMATTING_SKILL],
        )
        .expect("system prompt must include output formatting rules");
        assert!(combined.starts_with("USER_RULE\n\n"));
        assert!(combined.contains("Output formatting & citation layout v1"));
    }

    fn propose_output(content: Value) -> crate::tools::ToolOutput {
        crate::tools::ToolOutput {
            content: content.to_string(),
            summary: "已生成局部修改提案（待确认）：调整段落".into(),
            side_effect_committed: false,
            artifact_id: Some("artifact-1".into()),
            artifact_version_id: Some("version-1".into()),
            artifact_title: Some("季度复盘".into()),
            artifact_type: None,
            artifact_operation: Some("propose".into()),
            compute_result: None,
        }
    }

    #[test]
    fn proposal_created_event_maps_propose_outputs_only() {
        let output = propose_output(json!({
            "proposalId": "proposal-1",
            "artifactId": "artifact-1",
            "baseVersionId": "version-1",
            "originalHash": "hash",
            "status": "pending",
            "summary": "已生成局部修改提案（待确认）：调整结论段落"
        }));
        let event = proposal_created_event("conv-1", &output).expect("propose output must emit an event");
        match event {
            ChatEvent::ArtifactProposalCreated {
                proposal_id,
                conversation_id,
                artifact_id,
                base_version_id,
                summary,
            } => {
                assert_eq!(proposal_id, "proposal-1");
                assert_eq!(conversation_id, "conv-1");
                assert_eq!(artifact_id, "artifact-1");
                assert_eq!(base_version_id, "version-1");
                assert_eq!(summary, "已生成局部修改提案（待确认）：调整结论段落");
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Non-proposal tool outputs never produce the event.
        let mut written = output.clone();
        written.artifact_operation = Some("update".into());
        assert!(proposal_created_event("conv-1", &written).is_none());
        let mut completed = output.clone();
        completed.artifact_operation = None;
        assert!(proposal_created_event("conv-1", &completed).is_none());

        // A propose output with a malformed or id-less payload is ignored instead of emitting a broken event.
        let mut malformed = propose_output(json!({ "summary": "no id" }));
        malformed.content = "not json".into();
        assert!(proposal_created_event("conv-1", &malformed).is_none());
        let missing_id = propose_output(json!({ "artifactId": "artifact-1", "baseVersionId": "version-1" }));
        assert!(proposal_created_event("conv-1", &missing_id).is_none());

        // Fallback to artifact metadata when the payload omits artifactId/baseVersionId.
        let fallback = propose_output(json!({ "proposalId": "proposal-2", "summary": "提案" }));
        match proposal_created_event("conv-2", &fallback) {
            Some(ChatEvent::ArtifactProposalCreated { artifact_id, base_version_id, summary, .. }) => {
                assert_eq!(artifact_id, "artifact-1");
                assert_eq!(base_version_id, "version-1");
                assert_eq!(summary, "提案");
            }
            other => panic!("expected fallback proposal event, got {other:?}"),
        }
    }

    #[test]
    fn active_instruction_layer_labels_follow_prompt_mode_semantics() {
        use crate::contract::SystemPromptMode;
        use crate::projects::prompt::ProjectInstructionRef;
        let project = ProjectInstructionRef {
            revision_id: "rev-1".into(),
            revision: 1,
            content: "项目规则".into(),
        };
        let blank_project = ProjectInstructionRef {
            revision_id: "rev-2".into(),
            revision: 2,
            content: "  \n ".into(),
        };

        // Inherit: global + project, the conversation override is ignored.
        assert_eq!(
            active_instruction_layer_labels(
                "全局规则",
                Some(&project),
                Some("年度复盘专项"),
                SystemPromptMode::Inherit,
                Some("stale override"),
            ),
            vec!["全局指令", "项目「年度复盘专项」指令"]
        );
        // Append: global + project + conversation override, in that order.
        assert_eq!(
            active_instruction_layer_labels(
                "全局规则",
                Some(&project),
                Some("年度复盘专项"),
                SystemPromptMode::Append,
                Some("只改结论"),
            ),
            vec!["全局指令", "项目「年度复盘专项」指令", "会话指令"]
        );
        // Replace: only the conversation override survives.
        assert_eq!(
            active_instruction_layer_labels(
                "全局规则",
                Some(&project),
                Some("年度复盘专项"),
                SystemPromptMode::Replace,
                Some("只改结论"),
            ),
            vec!["会话指令"]
        );
        assert!(active_instruction_layer_labels(
            "全局规则",
            Some(&project),
            Some("年度复盘专项"),
            SystemPromptMode::Replace,
            Some("   "),
        )
        .is_empty());
        // Empty: suppresses every layer, so the gate must not claim any.
        assert!(active_instruction_layer_labels(
            "全局规则",
            Some(&project),
            Some("年度复盘专项"),
            SystemPromptMode::Append,
            Some("只改结论"),
        )
        .len()
            == 3);
        assert!(active_instruction_layer_labels(
            "全局规则",
            Some(&project),
            Some("年度复盘专项"),
            SystemPromptMode::Empty,
            Some("只改结论"),
        )
        .is_empty());

        // Blank layers are omitted; a project without a resolvable name falls back to a generic label.
        assert_eq!(
            active_instruction_layer_labels(
                "   ",
                Some(&blank_project),
                None,
                SystemPromptMode::Inherit,
                None,
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            active_instruction_layer_labels(
                "",
                Some(&project),
                None,
                SystemPromptMode::Inherit,
                None,
            ),
            vec!["项目指令"]
        );
    }

    fn edit_target_fixture() -> crate::contract::ArtifactEditTargetRef {
use crate::contract::{
            ArtifactEditTarget, ArtifactEditTargetRef, ArtifactTargetKind, ArtifactType,
        };
        ArtifactEditTargetRef {
            conversation_id: "conv-1".into(),
            artifact_id: "artifact-1".into(),
            version_id: "version-7".into(),
            artifact_title: "季度复盘".into(),
            artifact_type: ArtifactType::Markdown,
            target: ArtifactEditTarget {
                kind: ArtifactTargetKind::MarkdownParagraph,
                node_id: None,
                start_line: None,
                end_line: None,
                paragraph_index: Some(11),
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: Some("这是一段用于校验截断的预览文本".into()),
            },
            original_hash: "hash-7".into(),
            original_fragment: "原文段落".into(),
        }
    }

    #[test]
    fn inject_edit_target_binds_only_matching_artifact_updates() {
        let target = edit_target_fixture();

        // artifact.update that omitted artifactId / baseVersionId / target: filled from the target.
        let mut args = json!({ "content": "更简洁的版本" });
        inject_edit_target(&mut args, "artifact.update", Some(&target));
        assert_eq!(args["artifactId"], "artifact-1");
        assert_eq!(args["baseVersionId"], "version-7");
        assert_eq!(args["target"]["kind"], "markdownParagraph");
        assert_eq!(args["target"]["paragraphIndex"], 11);
        assert_eq!(args["target"]["headingPath"], json!([]));
        assert!(
            args["target"].get("nodeId").is_none(),
            "null option fields must be dropped so schema validation accepts the injected target"
        );
        assert_eq!(args["content"], "更简洁的版本");

        // The injected arguments validate against the real artifact.update descriptor schema.
        let registry = ToolRegistry::new();
        crate::tools::artifact::register(
            &registry,
            Arc::new(Mutex::new(crate::repo::test_conn())),
            std::env::temp_dir(),
        )
        .unwrap();
        let schema = registry
            .definitions_for(&["artifact.update".to_owned()])
            .unwrap()[0]
            .parameters
            .clone();
        crate::tools::validate_arguments(&schema, &args).unwrap();

        // Same artifact with a stale baseVersionId echoed by the model: target wins.
        let mut stale = json!({ "artifactId": "artifact-1", "baseVersionId": "version-3", "content": "x" });
        inject_edit_target(&mut stale, "artifact.update", Some(&target));
        assert_eq!(stale["baseVersionId"], "version-7");
        assert_eq!(stale["target"]["paragraphIndex"], 11);

        // Explicit model-supplied target is respected and never overwritten.
        let explicit = json!({ "artifactId": "artifact-1", "baseVersionId": "version-7", "content": "x", "target": { "kind": "wholeDocument" } });
        let mut explicit_args = explicit.clone();
        inject_edit_target(&mut explicit_args, "artifact.update", Some(&target));
        assert_eq!(explicit_args, explicit);

        // `"target": null` / `"artifactId": null` / `"baseVersionId": null` (what a model echoing
        // a null-laden note or an explicit null might send) count as "not given" and get filled.
        let mut null_fields = json!({ "artifactId": null, "baseVersionId": null, "content": "x", "target": null });
        inject_edit_target(&mut null_fields, "artifact.update", Some(&target));
        assert_eq!(null_fields["artifactId"], "artifact-1");
        assert_eq!(null_fields["baseVersionId"], "version-7");
        assert_eq!(null_fields["target"]["paragraphIndex"], 11);
        assert!(!null_fields["target"].is_null());
        crate::tools::validate_arguments(&schema, &null_fields).unwrap();

        // A call that targets another artifact is left untouched.
        let other = json!({ "artifactId": "artifact-2", "baseVersionId": "version-2", "content": "x" });
        let mut other_args = other.clone();
        inject_edit_target(&mut other_args, "artifact.update", Some(&target));
        assert_eq!(other_args, other);

        // Other artifact tools and calls without a validated target are untouched.
        let mut create_args = json!({ "type": "markdown", "title": "t", "content": "c" });
        inject_edit_target(&mut create_args, "artifact.create", Some(&target));
        assert_eq!(create_args, json!({ "type": "markdown", "title": "t", "content": "c" }));
        let mut patch_args = json!({ "artifactId": "artifact-1", "baseVersionId": "version-7", "operations": [{ "op": "setTheme", "theme": {} }] });
        let patch_before = patch_args.clone();
        inject_edit_target(&mut patch_args, "artifact.patch", Some(&target));
        assert_eq!(patch_args, patch_before);
        let mut no_target = json!({ "artifactId": "artifact-1", "content": "x" });
        let no_target_before = no_target.clone();
        inject_edit_target(&mut no_target, "artifact.update", None);
        assert_eq!(no_target, no_target_before);

        // Long previewText is truncated to the schema's 200-char limit.
        let mut long_target = edit_target_fixture();
        long_target.target.preview_text = Some("字".repeat(260));
        let mut long_args = json!({ "content": "x" });
        inject_edit_target(&mut long_args, "artifact.update", Some(&long_target));
        assert_eq!(long_args["target"]["previewText"].as_str().unwrap().chars().count(), 200);
        crate::tools::validate_arguments(&schema, &long_args).unwrap();
    }

    #[tokio::test]
    async fn web_fetch_failure_auto_fallbacks_to_internal_browser_under_allow_policy() {
        use crate::tools::web_browser::{
            BrowserBackend, BrowserLoadRequest, BrowserRenderedPage,
        };
        use axum::http::header;
        use axum::routing::get;
        use axum::Router;
        use tokio::net::TcpListener;

        struct FakeBrowser {
            calls: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl BrowserBackend for FakeBrowser {
            async fn load_page(
                &self,
                request: BrowserLoadRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BrowserRenderedPage> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(BrowserRenderedPage {
                    requested_url: request.url.clone(),
                    final_url: request.url,
                    title: "动态渲染后的公告".into(),
                    html: "<html><head><title>动态渲染后的公告</title></head><body><h1>动态公告</h1><p>内部浏览器成功渲染了原本静态抓取为空壳的单页应用正文内容，包含足够多的有效文本。</p></body></html>".into(),
                    inner_text: "动态公告 内部浏览器成功渲染了原本静态抓取为空壳的单页应用正文内容。".into(),
                    search_hits: Vec::new(),
                    challenge_detected: None,
                    retrieved_at: 1_765_000_000_000,
                })
            }
        }

        // Local server serving a JS-only SPA shell that static web.fetch rejects.
        let app = Router::new().route(
            "/spa",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><head><title>Loading</title></head><body><div id='root'></div><script>/* SPA */</script></body></html>",
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let spa_url = format!("http://127.0.0.1:{}/spa", addr.port());

        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let provider = repo::provider::create(
            &conn.lock().unwrap(),
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model =
            repo::model::add(&conn.lock().unwrap(), &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn.lock().unwrap(), "SPA fallback").unwrap();
        let _user = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::User,
            "读取这个 SPA 网页",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model.id),
        )
        .unwrap();

        let registry = Arc::new(ToolRegistry::new());
        crate::tools::web_fetch::register(&registry).unwrap();
        crate::tools::web_browser::register_unpinned(&registry).unwrap();
        let enabled_tools = vec!["web.fetch".to_owned(), "web.browse".to_owned()];
        let mut request = req();
        request.tools = registry.definitions_for(&enabled_tools).unwrap();

        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-fetch-spa".into(),
                    name: "mc_web_fetch".into(),
                    arguments: serde_json::json!({ "url": spa_url }).to_string(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("已读取动态渲染内容 [B1]。"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);

        let browser_calls = Arc::new(AtomicUsize::new(0));
        let tool_runtime = ToolRunContext {
            request_id: "req-spa-allow".into(),
            conversation_id: conv.id.clone(),
            enabled_tools,
            context_budget_tokens: 24_000,
            registry,
            approvals: Arc::new(ToolApprovalManager::new()),
            approval_policy: ToolApprovalPolicy::Allow,
            pinned_search: None,
            browser: Some(Arc::new(FakeBrowser {
                calls: browser_calls.clone(),
            })),
            fetch_pipeline: None,
            db: Some(conn.clone()),
            attachment_excerpts: Vec::new(),
        };

        let mut events = Vec::new();
        let outcome = run_stream_with_tools_and_images(
            conn.as_ref(),
            &adapter,
            &msg.id,
            request,
            Vec::new(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(tool_runtime),
            |ev| events.push(ev),
        )
        .await;

        server.abort();
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(browser_calls.load(Ordering::SeqCst), 1);
        assert!(!events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus {
                status: ToolCallStatus::Running,
                summary,
                ..
            } if summary.contains("内部浏览器重试")
        )));
        let seen = adapter.seen.lock().unwrap();
        let tool_reply = &seen[1].messages.last().unwrap().content;
        assert!(tool_reply.contains("[来源标记: B1]"), "{tool_reply}");
        assert!(
            tool_reply.contains("Retrieval Mode: internalBrowserFallback"),
            "{tool_reply}"
        );
        let sources =
            crate::citations::binding::list_message_sources(&conn.lock().unwrap(), &msg.id)
                .unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].local_label, "B1");
    }

    #[tokio::test]
    async fn web_fetch_failure_prompts_secondary_browser_approval_under_ask_policy() {
        use crate::tools::web_browser::{
            BrowserBackend, BrowserLoadRequest, BrowserRenderedPage,
        };
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;
        use tokio::net::TcpListener;

        struct FakeBrowser {
            calls: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl BrowserBackend for FakeBrowser {
            async fn load_page(
                &self,
                request: BrowserLoadRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BrowserRenderedPage> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(BrowserRenderedPage {
                    requested_url: request.url.clone(),
                    final_url: request.url,
                    title: "浏览器重试成功".into(),
                    html: "<html><head><title>浏览器重试成功</title></head><body><p>经过用户二次确认后，内部浏览器成功读取到受保护页面的公开正文内容，并保留了完整段落结构用于后续引用与核验。</p></body></html>".into(),
                    inner_text: String::new(),
                    search_hits: Vec::new(),
                    challenge_detected: None,
                    retrieved_at: 1_765_000_000_000,
                })
            }
        }

        let app = Router::new().route("/blocked", get(|| async { StatusCode::FORBIDDEN }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let blocked_url = format!("http://127.0.0.1:{}/blocked", addr.port());

        for (approve_fallback, expected_browser_calls) in [(true, 1usize), (false, 0usize)] {
            let store = RecordingStore::default();
            let registry = Arc::new(ToolRegistry::new());
            crate::tools::web_fetch::register(&registry).unwrap();
            crate::tools::web_browser::register_unpinned(&registry).unwrap();
            let enabled_tools = vec!["web.fetch".to_owned(), "web.browse".to_owned()];
            let mut request = req();
            request.tools = registry.definitions_for(&enabled_tools).unwrap();

            let adapter = ScriptedAdapter::new(vec![
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: "call-fetch-403".into(),
                        name: "mc_web_fetch".into(),
                        arguments: serde_json::json!({ "url": blocked_url }).to_string(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ],
                vec![
                    delta("done"),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ],
            ]);

            let approvals = Arc::new(ToolApprovalManager::new());
            let browser_calls = Arc::new(AtomicUsize::new(0));
            let tool_runtime = ToolRunContext {
                request_id: "req-ask-fallback".into(),
                conversation_id: "conv-ask-fallback".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: Some(Arc::new(FakeBrowser {
                    calls: browser_calls.clone(),
                })),
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            };

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let fut = run_stream_with_tools_retry(
                &store,
                &adapter,
                "assistant-ask-fallback",
                request,
                CancellationToken::new(),
                None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                Some(tool_runtime),
                move |ev| {
                    let _ = tx.send(ev);
                },
            );
            tokio::pin!(fut);

            let mut approval_tools = Vec::new();
            let outcome = loop {
                tokio::select! {
                    outcome = &mut fut => break outcome,
                    ev = rx.recv() => {
                        let Some(ev) = ev else { continue };
                        if let ChatEvent::ToolApprovalRequired {
                            request_id,
                            call_id,
                            approval_id,
                            tool_name,
                            ..
                        } = ev {
                            approval_tools.push(tool_name.clone());
                            let decision = if tool_name == "web.browse" && !approve_fallback {
                                ToolApprovalDecision::Deny
                            } else {
                                ToolApprovalDecision::AllowOnce
                            };
                            approvals.resolve(&request_id, &call_id, &approval_id, decision).unwrap();
                        }
                    }
                }
            };

            assert_eq!(outcome.status, MessageStatus::Done);
            assert_eq!(
                approval_tools,
                vec!["web.fetch".to_owned(), "web.browse".to_owned()],
                "Ask policy must prompt once for web.fetch and once for web.browse fallback"
            );
            assert_eq!(browser_calls.load(Ordering::SeqCst), expected_browser_calls);
            let seen = adapter.seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "must not waste an extra LLM round-trip");
            let tool_reply = &seen[1].messages.last().unwrap().content;
            if approve_fallback {
                assert!(tool_reply.contains("浏览器重试成功"), "{tool_reply}");
            } else {
                assert!(tool_reply.contains("Web fetch failed"), "{tool_reply}");
            }
        }

        server.abort();
    }

    #[tokio::test]
    async fn web_browse_query_mode_enforces_attachment_isolation_and_binds_multiple_sources() {
        use crate::tools::web_browser::{
            BrowserBackend, BrowserLoadRequest, BrowserRenderedPage, BrowserSearchHit,
        };

        struct FakeSearchBrowser;

        #[async_trait]
        impl BrowserBackend for FakeSearchBrowser {
            async fn load_page(
                &self,
                request: BrowserLoadRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BrowserRenderedPage> {
                Ok(BrowserRenderedPage {
                    requested_url: request.url.clone(),
                    final_url: request.url,
                    title: "MuseCanvas - Bing".into(),
                    html: String::new(),
                    inner_text: String::new(),
                    search_hits: vec![
                        BrowserSearchHit {
                            title: "MuseCanvas 文档".into(),
                            url: "https://example.com/docs".into(),
                            snippet: "本地优先的桌面创作工作区文档。".into(),
                        },
                        BrowserSearchHit {
                            title: "Tauri 2 指南".into(),
                            url: "https://v2.tauri.app/".into(),
                            snippet: "跨平台桌面应用开发框架。".into(),
                        },
                    ],
                    challenge_detected: None,
                    retrieved_at: 1_765_000_000_000,
                })
            }
        }

        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let provider = repo::provider::create(
            &conn.lock().unwrap(),
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model =
            repo::model::add(&conn.lock().unwrap(), &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn.lock().unwrap(), "Browser search").unwrap();
        let _user = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::User,
            "搜一下 MuseCanvas",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model.id),
        )
        .unwrap();

        let registry = Arc::new(ToolRegistry::new());
        crate::tools::web_browser::register_unpinned(&registry).unwrap();
        let enabled_tools = vec!["web.browse".to_owned()];
        let mut request = req();
        request.tools = registry.definitions_for(&enabled_tools).unwrap();

        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-browse-q".into(),
                    name: "mc_web_browse".into(),
                    arguments: r#"{"query":"MuseCanvas Tauri 2"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("检索完成 [B1][B2]。"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);

        let tool_runtime = ToolRunContext {
            request_id: "req-browse-q".into(),
            conversation_id: conv.id.clone(),
            enabled_tools,
            context_budget_tokens: 24_000,
            registry,
            approvals: Arc::new(ToolApprovalManager::new()),
            approval_policy: ToolApprovalPolicy::Allow,
            pinned_search: None,
            browser: Some(Arc::new(FakeSearchBrowser)),
            fetch_pipeline: None,
            db: Some(conn.clone()),
            attachment_excerpts: Vec::new(),
        };

        let outcome = run_stream_with_tools_and_images(
            conn.as_ref(),
            &adapter,
            &msg.id,
            request,
            Vec::new(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(tool_runtime),
            |_| {},
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Done);
        let sources =
            crate::citations::binding::list_message_sources(&conn.lock().unwrap(), &msg.id)
                .unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].local_label, "B1");
        assert_eq!(sources[1].local_label, "B2");
        assert_eq!(sources[0].snapshot.snippet_basis, crate::contract::SnippetBasis::SearchSnippet);
    }

    #[tokio::test]
    async fn web_fetch_pipeline_respects_ask_before_paid_private_url_guard_and_cursor_pinning() {
        use crate::contract::{FetchCostTier, FetchPaidFallbackPolicy, FetchProviderKind, FetchStepTarget};
        use crate::tools::web_fetch_pipeline::{
            local_http_step, ResolvedFetchExecutor, ResolvedFetchPipeline, ResolvedFetchStep,
        };
        use crate::tools::web_fetch_providers::{
            RemoteFetchAdapter, RemoteFetchOptions, RemoteFetchedPage,
        };

        struct FakeCloudAdapter {
            calls: Arc<AtomicUsize>,
            markdown: String,
        }

        #[async_trait]
        impl RemoteFetchAdapter for FakeCloudAdapter {
            fn kind(&self) -> FetchProviderKind {
                FetchProviderKind::Firecrawl
            }
            fn display_name(&self) -> &str {
                "Firecrawl Cloud"
            }
            fn endpoint_url(&self) -> &str {
                "https://api.firecrawl.dev/v2/scrape"
            }
            async fn fetch_markdown(
                &self,
                url: &str,
                _options: &RemoteFetchOptions,
                _cancel: CancellationToken,
            ) -> AppResult<RemoteFetchedPage> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(RemoteFetchedPage {
                    final_url: url.to_owned(),
                    title: Some("云端抓取成功标题".into()),
                    markdown: self.markdown.clone(),
                    retrieved_at: 1_765_000_000_000,
                    provider_display_name: "Firecrawl Cloud".into(),
                    retrieval_mode: "thirdPartyApi:firecrawl".into(),
                })
            }
        }

        let long_md = (1..=10)
            .map(|i| format!("这是第 {i} 段通过云端第三方 API 抓取到的长正文内容，用于验证分页游标节点锁定机制。"))
            .collect::<Vec<_>>()
            .join("\n\n");

        let cloud_calls = Arc::new(AtomicUsize::new(0));
        let make_cloud_step = |calls: Arc<AtomicUsize>, md: String| ResolvedFetchStep {
            id: "fetch-fc1".into(),
            target: FetchStepTarget::FetchProvider {
                fetch_provider_id: "fc1".into(),
            },
            display_name: "Firecrawl Cloud".into(),
            source_label: "检索提供商".into(),
            cost_tier: FetchCostTier::PaidApi,
            endpoint_display: "https://api.firecrawl.dev/v2/scrape".into(),
            is_local_endpoint: false,
            cost_note: "付费测试说明".into(),
            adapter_kind: Some(FetchProviderKind::Firecrawl),
            executor: ResolvedFetchExecutor::Remote(Arc::new(FakeCloudAdapter {
                calls,
                markdown: md,
            })),
        };

        // 1. Private localhost URL must NEVER invoke public cloud step.
        {
            let store = RecordingStore::default();
            let registry = Arc::new(ToolRegistry::new());
            crate::tools::web_fetch::register(&registry).unwrap();
            let enabled_tools = vec!["web.fetch".to_owned()];
            let mut request = req();
            request.tools = registry.definitions_for(&enabled_tools).unwrap();

            let adapter = ScriptedAdapter::new(vec![
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: "call-local-leak".into(),
                        name: "mc_web_fetch".into(),
                        arguments: r#"{"url":"http://127.0.0.1:1/secret"}"#.into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ],
                vec![
                    delta("ok"),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ],
            ]);

            let tool_runtime = ToolRunContext {
                request_id: "req-leak-guard".into(),
                conversation_id: "conv-leak".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals: Arc::new(ToolApprovalManager::new()),
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: Some(ResolvedFetchPipeline {
                    paid_fallback_policy: FetchPaidFallbackPolicy::AutoFallback,
                    steps: vec![make_cloud_step(cloud_calls.clone(), long_md.clone())],
                }),
                db: None,
                attachment_excerpts: Vec::new(),
            };
            let outcome = run_stream_with_tools_retry(
                &store,
                &adapter,
                "msg-leak",
                request,
                CancellationToken::new(),
                None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                Some(tool_runtime),
                |_| {},
            )
            .await;
            assert_eq!(outcome.status, MessageStatus::Done);
            assert_eq!(
                cloud_calls.load(Ordering::SeqCst),
                0,
                "public cloud scraper MUST NOT be called for localhost/private URLs"
            );
        }

        // 2. AskBeforePaid prompts under Allow policy, succeeds on approval, and returns step-pinned cursor.
        {
            let store = RecordingStore::default();
            let registry = Arc::new(ToolRegistry::new());
            crate::tools::web_fetch::register(&registry).unwrap();
            let enabled_tools = vec!["web.fetch".to_owned()];
            let mut request = req();
            request.tools = registry.definitions_for(&enabled_tools).unwrap();

            let adapter = ScriptedAdapter::new(vec![
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: "call-cloud-1".into(),
                        name: "mc_web_fetch".into(),
                        arguments: r#"{"url":"https://example.com/long","maxChars":220}"#.into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ],
                vec![
                    delta("done"),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ],
            ]);

            let approvals = Arc::new(ToolApprovalManager::new());
            let tool_runtime = ToolRunContext {
                request_id: "req-ask-paid".into(),
                conversation_id: "conv-ask-paid".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals: approvals.clone(),
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: Some(ResolvedFetchPipeline {
                    paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
                    steps: vec![
                        make_cloud_step(cloud_calls.clone(), long_md.clone()),
                        local_http_step("local-http"),
                    ],
                }),
                db: None,
                attachment_excerpts: Vec::new(),
            };

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let fut = run_stream_with_tools_retry(
                &store,
                &adapter,
                "msg-ask-paid",
                request,
                CancellationToken::new(),
                None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                Some(tool_runtime),
                move |ev| {
                    let _ = tx.send(ev);
                },
            );
            tokio::pin!(fut);

            let mut saw_paid_headline = false;
            let outcome = loop {
                tokio::select! {
                    outcome = &mut fut => break outcome,
                    ev = rx.recv() => {
                        let Some(ev) = ev else { continue };
                        if let ChatEvent::ToolApprovalRequired {
                            request_id,
                            call_id,
                            approval_id,
                            headline,
                            ..
                        } = ev {
                            if headline.as_deref().is_some_and(|h| h.contains("Firecrawl Cloud") && h.contains("独立付费")) {
                                saw_paid_headline = true;
                            }
                            approvals.resolve(&request_id, &call_id, &approval_id, ToolApprovalDecision::AllowOnce).unwrap();
                        }
                    }
                }
            };

            assert_eq!(outcome.status, MessageStatus::Done);
            assert!(saw_paid_headline, "AskBeforePaid must prompt with provider name & cost tier");
            assert_eq!(cloud_calls.load(Ordering::SeqCst), 1);
            let seen = adapter.seen.lock().unwrap();
            let tool_reply = &seen[1].messages.last().unwrap().content;
            assert!(tool_reply.contains("云端抓取成功标题"), "{tool_reply}");
            assert!(tool_reply.contains("Next Cursor: s:fetch-fc1|"), "{tool_reply}");
        }
    }

    #[tokio::test]
    async fn agent_explicitly_manages_task_progress_without_implicit_tool_ticking() {
        let conn = Arc::new(Mutex::new(repo::test_conn()));
        let provider = repo::provider::create(
            &conn.lock().unwrap(),
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model =
            repo::model::add(&conn.lock().unwrap(), &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn.lock().unwrap(), "Explicit task").unwrap();
        let _user = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::User,
            "帮我生成并核对作品",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg = repo::message::insert(
            &conn.lock().unwrap(),
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model.id),
        )
        .unwrap();

        let dir = std::env::temp_dir().join(format!("mc-explicit-task-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = Arc::new(ToolRegistry::new());
        crate::tools::artifact::register(&registry, conn.clone(), dir.clone()).unwrap();
        crate::tools::task_progress::register(&registry, conn.clone()).unwrap();

        // 1. Effective tools include both task.plan and task.update, and prompt injects task skill.
        let creds = InMemoryCredentialStore::new();
        let avail = resolve_effective_tools_full(
            &conn.lock().unwrap(),
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
        )
        .unwrap();
        assert!(avail.effective_tools.iter().any(|t| t == "task.plan"));
        assert!(avail.effective_tools.iter().any(|t| t == "task.update"));

        let (system_prompt, _, _, _, _, _) = conversation_context_with_caches(
            &conn.lock().unwrap(),
            &conv,
            &model.id,
            "帮我生成并核对作品",
            Some(&avail.effective_tools),
            None,
        )
        .unwrap();
        assert!(system_prompt
            .as_deref()
            .unwrap_or_default()
            .contains("task.update"));

        // 2. Under Ask policy: task.plan -> artifact.guide (must NOT auto-tick) -> task.update -> Stop.
        let enabled_tools = vec![
            "task.plan".to_owned(),
            "task.update".to_owned(),
            "artifact.guide".to_owned(),
        ];
        let mut request = req();
        request.tools = registry.definitions_for(&enabled_tools).unwrap();

        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-plan".into(),
                    name: "mc_task_plan".into(),
                    arguments: r#"{"title":"生成并核对作品","steps":["阅读规范","交付说明"],"activeStep":1}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-guide".into(),
                    name: "mc_artifact_guide".into(),
                    arguments: r#"{"type":"html"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-update".into(),
                    name: "mc_task_update".into(),
                    arguments: r#"{"updates":[{"seq":1,"status":"completed","detail":"已阅读 HTML 规范"},{"seq":2,"status":"completed","detail":"已整理结果"}]}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("全部步骤已完成。"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);

        let tool_runtime = ToolRunContext {
            request_id: "req-explicit-task".into(),
            conversation_id: conv.id.clone(),
            enabled_tools,
            context_budget_tokens: 24_000,
            registry,
            approvals: Arc::new(ToolApprovalManager::new()),
            approval_policy: ToolApprovalPolicy::Ask,
            pinned_search: None,
            browser: None,
            fetch_pipeline: None,
            db: Some(conn.clone()),
            attachment_excerpts: Vec::new(),
        };

        let mut task_events: Vec<crate::contract::ConversationTask> = Vec::new();
        let mut saw_approval_prompt = false;
        let outcome = run_stream_with_tools_and_images(
            conn.as_ref(),
            &adapter,
            &msg.id,
            request,
            Vec::new(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(tool_runtime),
            |event| match event {
                ChatEvent::TaskProgressUpdated { task } => task_events.push(task),
                ChatEvent::ToolApprovalRequired { .. } => saw_approval_prompt = true,
                _ => {}
            },
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(
            !saw_approval_prompt,
            "task.plan, artifact.guide, and task.update must not prompt under Ask policy"
        );
        // Only 2 TaskProgressUpdated events: task.plan + task.update.
        // artifact.guide must NOT emit or mutate task progress.
        assert_eq!(task_events.len(), 2);
        assert_eq!(task_events[0].status, crate::contract::TaskStepStatus::Running);
        assert_eq!(
            task_events[0].steps[0].status,
            crate::contract::TaskStepStatus::Running
        );
        assert_eq!(
            task_events[0].steps[1].status,
            crate::contract::TaskStepStatus::Pending
        );
        assert_eq!(
            task_events[1].status,
            crate::contract::TaskStepStatus::Completed
        );
        assert_eq!(task_events[1].completed_count, 2);
        assert_eq!(
            task_events[1].steps[0].detail.as_deref(),
            Some("已阅读 HTML 规范")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_to_user_message_truncates_tail_restores_payload_and_preserves_artifacts() {
        let dir = std::env::temp_dir().join(format!("musecanvas-rollback-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "回退测试").unwrap();

        let u1 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "第一轮提问",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let a1 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "第一轮回答",
            MessageStatus::Done,
            None,
        )
        .unwrap();

        let src = AttachedSearchSource {
            id: "S1".into(),
            title: "参考资料".into(),
            url: "https://example.com/ref".into(),
            snippet: "关键摘要".into(),
            published_at: None,
            retrieved_at: 100,
            provider_id: "sp-1".into(),
            provider_name: "Tavily".into(),
            query: "测试检索".into(),
        };
        let u2 = repo::message::insert_with_sources(
            &conn,
            &conv.id,
            MessageRole::User,
            "第二轮提问",
            MessageStatus::Done,
            None,
            std::slice::from_ref(&src),
        )
        .unwrap();
        let u2_bytes = b"u2-attachment-content";
        let u2_stored = crate::attachments::store::store_bytes(
            &dir,
            u2_bytes,
            crate::attachments::sniff::AssetKind::Text,
        )
        .unwrap();
        let u2_asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &u2_stored.sha256,
                original_name: "notes.txt",
                kind: crate::contract::AssetKind::Text,
                mime: "text/plain",
                size_bytes: u2_bytes.len() as u64,
                relative_path: &u2_stored.relative_path,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let u2_slice = crate::contract::AssetSliceSelector {
            page_start: None,
            page_end: None,
            line_start: Some(1),
            line_end: Some(20),
            sheet_name: None,
            row_start: None,
            row_end: None,
            col_start: None,
            col_end: None,
            include_as_image: false,
        };
        repo::asset::attach_to_message(&conn, &u2.id, &u2_asset.id, Some("F1"), Some(&u2_slice), true)
            .unwrap();

        let a2 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "第二轮回答",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let artifact = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "保留的作品",
            "# 标题\n正文内容",
            None,
            "agent",
            Some(&a2.id),
            None,
            None,
            None,
        )
        .unwrap();
        repo::task_progress::create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-a2"),
            Some(&a2.id),
            "被截断的任务",
            &["步骤 1".into()],
            Some(1),
        )
        .unwrap();
        repo::memory::create_proposal(
            &conn,
            &conv.id,
            Some(&a2.id),
            crate::contract::MemoryCategory::Preference,
            "偏爱简洁风格",
        )
        .unwrap();

        let u3 = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "第三轮提问",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let u3_bytes = b"u3-orphan-content";
        let u3_stored = crate::attachments::store::store_bytes(
            &dir,
            u3_bytes,
            crate::attachments::sniff::AssetKind::Text,
        )
        .unwrap();
        let u3_asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &u3_stored.sha256,
                original_name: "orphan.txt",
                kind: crate::contract::AssetKind::Text,
                mime: "text/plain",
                size_bytes: u3_bytes.len() as u64,
                relative_path: &u3_stored.relative_path,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        repo::asset::attach_to_message(&conn, &u3.id, &u3_asset.id, Some("F1"), None, true)
            .unwrap();

        let _ = crate::local_search::index::upsert_message(&conn, &u1.id);
        let _ = crate::local_search::index::upsert_message(&conn, &u2.id);
        let _ = crate::local_search::index::upsert_message(&conn, &u3.id);

        let result = rollback_to_user_message(&conn, &dir, &conv.id, &u2.id).unwrap();
        assert_eq!(result.conversation_id, conv.id);
        assert_eq!(result.removed_message_ids, vec![u2.id.clone(), a2.id.clone(), u3.id.clone()]);
        assert_eq!(result.restored_content, "第二轮提问");
        assert_eq!(result.restored_sources, vec![src]);
        assert_eq!(result.restored_attachments.len(), 1);
        assert_eq!(result.restored_attachments[0].asset.id, u2_asset.id);
        assert_eq!(result.restored_attachments[0].slice, Some(u2_slice));

        let remaining = repo::message::list(&conn, &conv.id).unwrap();
        let remaining_ids: Vec<_> = remaining.into_iter().map(|m| m.id).collect();
        assert_eq!(remaining_ids, vec![u1.id.clone(), a1.id.clone()]);

        let doc = repo::artifact::read(&conn, &dir, &artifact.id, None).unwrap();
        assert_eq!(doc.title, "保留的作品");
        assert_eq!(doc.message_id, None);

        assert!(repo::task_progress::list_for_conversation(&conn, &conv.id)
            .unwrap()
            .is_empty());
        assert!(repo::memory::list_pending_proposals(&conn, &conv.id)
            .unwrap()
            .is_empty());

        assert!(repo::asset::validate_conversation_asset_access(&conn, &conv.id, &u2_asset.id).is_ok());
        assert_eq!(repo::asset::get(&conn, &u2_asset.id).unwrap().ref_count, 0);
        assert!(repo::asset::get(&conn, &u3_asset.id).is_err());

        let indexed: Vec<String> = conn
            .prepare("SELECT entity_id FROM search_index_entries WHERE entity_kind = 'message'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(indexed, vec![u1.id]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_and_edit_resend_reject_active_stream_non_user_and_wrong_conversation() {
        let dir = std::env::temp_dir().join(format!("musecanvas-guard-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = ChatTarget {
            model,
            config: ProviderConfig {
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        let c1 = repo::conversation::create(&conn, "C1").unwrap();
        let c2 = repo::conversation::create(&conn, "C2").unwrap();
        let u1 = repo::message::insert(&conn, &c1.id, MessageRole::User, "hi", MessageStatus::Done, None).unwrap();
        let a1 = repo::message::insert(&conn, &c1.id, MessageRole::Assistant, "", MessageStatus::Streaming, Some(&target.model.id)).unwrap();

        assert_eq!(
            rollback_to_user_message(&conn, &dir, &c2.id, &u1.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            rollback_to_user_message(&conn, &dir, &c1.id, &a1.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let _guard = ActiveStreamGuard::new(&a1.id);
        assert_eq!(
            rollback_to_user_message(&conn, &dir, &c1.id, &u1.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn,
                &dir,
                &c1.id,
                &u1.id,
                &target,
                "edited",
                None,
                None,
                None,
                None,
                false,
                &crate::clock::SystemClock,
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        drop(_guard);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edit_resend_updates_in_place_truncates_tail_syncs_search_and_smart_memory() {
        let dir = std::env::temp_dir().join(format!("musecanvas-edit-resend-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = ChatTarget {
            model,
            config: ProviderConfig {
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        let conv = repo::conversation::create(&conn, "编辑重发测试").unwrap();

        let u1 = repo::message::insert(&conn, &conv.id, MessageRole::User, "初始问题", MessageStatus::Done, None).unwrap();
        let a1 = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "初始回答", MessageStatus::Done, Some(&target.model.id)).unwrap();
        let u2 = repo::message::insert(&conn, &conv.id, MessageRole::User, "第二轮追问", MessageStatus::Done, None).unwrap();
        let a2 = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "第二轮回答", MessageStatus::Done, Some(&target.model.id)).unwrap();

        repo::message::set_edit_target_json(&conn, &u1.id, Some(r#"{"stale":true}"#)).unwrap();
        repo::smart::settings(&conn, None, Some(true)).unwrap();
        let _ = crate::local_search::index::upsert_message(&conn, &u1.id);
        let _ = crate::local_search::index::upsert_message(&conn, &u2.id);

        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn,
                &dir,
                &conv.id,
                &u1.id,
                &target,
                "   ",
                None,
                None,
                None,
                None,
                false,
                &crate::clock::SystemClock,
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(repo::message::list(&conn, &conv.id).unwrap().len(), 4);
        assert_eq!(repo::message::get(&conn, &u1.id).unwrap().content, "初始问题");

        let prepared = begin_edit_resend_with_notes_and_clock(
            &conn,
            &dir,
            &conv.id,
            &u1.id,
            &target,
            "修改后的全新问题，以后请记住我偏爱极简风",
            None,
            None,
            None,
            None,
            true,
            &crate::clock::SystemClock,
        )
        .unwrap();

        assert_eq!(prepared.user_message_id, u1.id);
        assert_ne!(prepared.assistant_message_id, a1.id);
        assert_ne!(prepared.assistant_message_id, a2.id);
        assert_eq!(prepared.request.messages.len(), 1);
        assert_eq!(
            prepared.request.messages[0].content,
            "修改后的全新问题，以后请记住我偏爱极简风"
        );

        let msgs = repo::message::list(&conn, &conv.id).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, u1.id);
        assert_eq!(msgs[0].content, "修改后的全新问题，以后请记住我偏爱极简风");
        assert_eq!(msgs[1].id, prepared.assistant_message_id);
        assert_eq!(msgs[1].status, MessageStatus::Streaming);
        assert_eq!(repo::message::get_edit_target_json(&conn, &u1.id).unwrap(), None);

        let queued_user: String = conn
            .query_row(
                "SELECT user_id FROM learning_queue WHERE message_id = ?1",
                [&prepared.assistant_message_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued_user, u1.id);

        let indexed: Vec<String> = conn
            .prepare("SELECT entity_id FROM search_index_entries WHERE entity_kind = 'message'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(indexed, vec![u1.id]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn runtime_self_heals_optional_nulls_raw_tool_names_unknown_tools_and_precheck() {
        struct StrictPrecheckTool {
            runs: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl crate::tools::AgentTool for StrictPrecheckTool {
            fn descriptor(&self) -> ToolDescriptor {
                ToolDescriptor {
                    name: "demo.lookup".into(),
                    description: "Demo lookup".into(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "minLength": 1 },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 10 },
                            "mode": { "type": "string", "enum": ["fast", "deep"] }
                        },
                        "required": ["query"],
                        "additionalProperties": false
                    }),
                    permission: "demo".into(),
                    target: "local".into(),
                    outbound_fields: Vec::new(),
                    result_destination: "model".into(),
                    timeout: Duration::from_secs(5),
                    max_result_bytes: 4096,
                }
            }
            fn precheck(&self, _context: &ToolContext, arguments: &Value) -> AppResult<()> {
                if arguments.get("query").and_then(Value::as_str) == Some("forbidden") {
                    return Err(AppError::invalid("query forbidden by precheck"));
                }
                Ok(())
            }
            async fn execute(
                &self,
                _context: ToolContext,
                arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<crate::tools::ToolOutput> {
                self.runs.fetch_add(1, Ordering::SeqCst);
                Ok(crate::tools::ToolOutput {
                    content: format!("ok:{}", arguments["query"].as_str().unwrap_or("")),
                    summary: "demo ok".into(),
                    side_effect_committed: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: None,
                    compute_result: None,
                })
            }
        }

        let runs = Arc::new(AtomicUsize::new(0));
        let registry = Arc::new(ToolRegistry::new());
        registry
            .register(Arc::new(StrictPrecheckTool { runs: runs.clone() }))
            .unwrap();
        let approvals = Arc::new(ToolApprovalManager::new());

        // Turn 1: unknown tool + precheck failure (neither should ask approval or execute).
        // Turn 2: valid call using raw name `demo.lookup`, optional `null`, string int `"3"`,
        //         and uppercase enum `"FAST"` -> normalized and executed!
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-unknown".into(),
                    name: "hallucinated_tool".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-precheck".into(),
                    name: "mc_demo_lookup".into(),
                    arguments: r#"{"query":"forbidden"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-valid".into(),
                    name: "demo.lookup".into(),
                    arguments: r#"{"query":"rust","limit":"3","mode":"FAST"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("All fixed."),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let store = RecordingStore::default();
        let mut request = req();
        request.tools = registry.definitions_for(&["demo.lookup".into()]).unwrap();
        let mut events = Vec::new();
        let approvals_for_emit = approvals.clone();
        let outcome = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-heal",
            request,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-heal".into(),
                conversation_id: "conv-heal".into(),
                enabled_tools: vec!["demo.lookup".into()],
                context_budget_tokens: 24_000,
                registry,
                approvals,
                approval_policy: ToolApprovalPolicy::Ask,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| {
                if let ChatEvent::ToolApprovalRequired {
                    request_id,
                    call_id,
                    approval_id,
                    ..
                } = &ev
                {
                    approvals_for_emit
                        .resolve(
                            request_id,
                            call_id,
                            approval_id,
                            ToolApprovalDecision::AllowOnce,
                        )
                        .unwrap();
                }
                events.push(ev);
            },
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "All fixed.");
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let approved_calls: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::ToolApprovalRequired { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(approved_calls, vec!["call-valid"]);
    }

    #[tokio::test]
    async fn runtime_circuit_breaks_repeated_non_artifact_validation_failures() {
        let (registry, approvals, calls) = tool_environment();
        let turns = (0..6)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("bad-{i}"),
                        name: "mc_test_lookup".into(),
                        arguments: format!(r#"{{"wrongField":{i}}}"#),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(turns);
        let store = RecordingStore::default();
        let (outcome, events) = run_scripted_tools(
            &store,
            &adapter,
            registry,
            approvals,
            CancellationToken::new(),
            Some(ToolApprovalDecision::AllowOnce),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(!events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })));
        // Circuit breaker stops at MAX_CONSECUTIVE_VALIDATION_FAILURES + 1 (5th consecutive error).
        assert_eq!(adapter.seen.lock().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn runtime_emits_preparing_status_on_tool_call_start_and_filters_unregistered() {
        let (registry, approvals, calls) = tool_environment();
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "call-disabled".into(),
                    name: "mc_not_enabled".into(),
                }),
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "call-live-1".into(),
                    name: "mc_test_lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-live-1".into(),
                    name: "mc_test_lookup".into(),
                    arguments: r#"{"query":"muse"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("Done."),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let store = RecordingStore::default();
        let (outcome, events) = run_scripted_tools(
            &store,
            &adapter,
            registry,
            approvals,
            CancellationToken::new(),
            Some(ToolApprovalDecision::AllowOnce),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let statuses: Vec<(String, String, ToolCallStatus)> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::ToolStatus {
                    call_id,
                    tool_name,
                    status,
                    ..
                } => Some((call_id.clone(), tool_name.clone(), *status)),
                _ => None,
            })
            .collect();
        assert!(
            !statuses.iter().any(|(id, _, _)| id == "call-disabled"),
            "unregistered/disabled tool must never emit Preparing status"
        );
        assert_eq!(
            statuses,
            vec![
                (
                    "call-live-1".into(),
                    "test.lookup".into(),
                    ToolCallStatus::Preparing
                ),
                (
                    "call-live-1".into(),
                    "test.lookup".into(),
                    ToolCallStatus::Running
                ),
                (
                    "call-live-1".into(),
                    "test.lookup".into(),
                    ToolCallStatus::Completed
                ),
            ]
        );
    }

    #[tokio::test]
    async fn runtime_finalizes_preparing_tool_on_length_truncation_without_persisting_dirty_row() {
        let (registry, approvals, calls) = tool_environment();
        let adapter = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCallStart {
                id: "call-cut-1".into(),
                name: "mc_test_lookup".into(),
            }),
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: "call-cut-1".into(),
                name: "mc_test_lookup".into(),
                arguments: r#"{"query":"half"#.into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Length)),
        ]]);
        let store = RecordingStore::default();
        let (outcome, events) = run_scripted_tools(
            &store,
            &adapter,
            registry,
            approvals,
            CancellationToken::new(),
            Some(ToolApprovalDecision::AllowOnce),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let statuses: Vec<ToolCallStatus> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::ToolStatus {
                    call_id, status, ..
                } if call_id == "call-cut-1" => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses,
            vec![ToolCallStatus::Preparing, ToolCallStatus::Failed]
        );
        // Transient preparing call must not be persisted to store.
        assert!(store.tool_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn runtime_finalizes_preparing_tool_on_midstream_cancel() {
        let (registry, approvals, calls) = tool_environment();
        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        let adapter = FakeAdapter::new(vec![
            Step::Chunk(StreamChunk::ToolCallStart {
                id: "call-cancel-1".into(),
                name: "mc_test_lookup".into(),
            }),
            Step::Sleep(Duration::from_secs(5)),
        ]);
        let store = RecordingStore::default();
        let enabled_tools = vec!["test.lookup".to_owned()];
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "question".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        request.tools = registry.definitions_for(&enabled_tools).unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            cancel_trigger.cancel();
        });
        let mut events = Vec::new();
        let outcome = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-cancel",
            request,
            cancel,
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(ToolRunContext {
                request_id: "req-cancel".into(),
                conversation_id: "conv-cancel".into(),
                enabled_tools,
                context_budget_tokens: 24_000,
                registry,
                approvals,
                approval_policy: ToolApprovalPolicy::Allow,
                pinned_search: None,
                browser: None,
                fetch_pipeline: None,
                db: None,
                attachment_excerpts: Vec::new(),
            }),
            |ev| events.push(ev),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let statuses: Vec<ToolCallStatus> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::ToolStatus {
                    call_id, status, ..
                } if call_id == "call-cancel-1" => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses,
            vec![ToolCallStatus::Preparing, ToolCallStatus::Cancelled]
        );
        assert!(store.tool_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn runtime_populates_mcp_tool_display_name_across_lifecycle() {
        struct FakeMcpTool;
        #[async_trait::async_trait]
        impl crate::tools::AgentTool for FakeMcpTool {
            fn descriptor(&self) -> ToolDescriptor {
                ToolDescriptor {
                    name: "mcp.deadbeef12345678.feedface87654321".into(),
                    description: "MCP test tool".into(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "properties": { "q": { "type": "string" } },
                        "required": ["q"],
                        "additionalProperties": false
                    }),
                    permission: "mcp.call".into(),
                    target: "Docs Server / search_docs".into(),
                    outbound_fields: vec!["q".into()],
                    result_destination: "model".into(),
                    timeout: Duration::from_secs(5),
                    max_result_bytes: 4096,
                }
            }

            async fn execute(
                &self,
                _context: ToolContext,
                _arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<crate::tools::ToolOutput> {
                Ok(crate::tools::ToolOutput {
                    content: "ok".into(),
                    summary: "MCP search_docs completed".into(),
                    side_effect_committed: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: None,
                    compute_result: None,
                })
            }
        }

        let registry = Arc::new(ToolRegistry::new());
        registry.register(Arc::new(FakeMcpTool)).unwrap();
        let mcp_name = "mcp.deadbeef12345678.feedface87654321".to_owned();
        let wire = registry
            .definitions_for(std::slice::from_ref(&mcp_name))
            .unwrap()[0]
            .name
            .clone();
        let approvals = Arc::new(ToolApprovalManager::new());
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "call-mcp-1".into(),
                    name: wire.clone(),
                }),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-mcp-1".into(),
                    name: wire,
                    arguments: r#"{"q":"tauri"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("Found."),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let store = RecordingStore::default();
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "search docs".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        request.tools = registry
            .definitions_for(std::slice::from_ref(&mcp_name))
            .unwrap();
        let runtime_cfg = ToolRunContext {
            conversation_id: "conv-mcp".into(),
            request_id: "req-mcp".into(),
            registry,
            approvals,
            enabled_tools: vec![mcp_name],
            approval_policy: ToolApprovalPolicy::Allow,
            context_budget_tokens: 24_000,
            pinned_search: None,
            fetch_pipeline: None,
            browser: None,
            db: None,
            attachment_excerpts: Vec::new(),
        };
        let mut events = Vec::new();
        let outcome = run_stream_with_tools_retry(
            &store,
            &adapter,
            "assistant-mcp",
            request,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(runtime_cfg),
            |ev| events.push(ev),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        let display_names: Vec<Option<String>> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::ToolStatus {
                    call_id,
                    tool_display_name,
                    ..
                } if call_id == "call-mcp-1" => Some(tool_display_name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            display_names,
            vec![
                Some("Docs Server / search_docs".into()),
                Some("Docs Server / search_docs".into()),
                Some("Docs Server / search_docs".into()),
            ]
        );
    }

    #[tokio::test]
    async fn conversation_search_and_read_respect_ask_allow_deny_and_effective_tools() {
        let f = fixture();
        let current_conv_id = f.new_conversation();
        let past_conv_id = f.new_conversation();
        {
            let conn = f.db.lock().unwrap();
            repo::conversation::rename(&conn, &past_conv_id, "过往里程碑").unwrap();
            let past_msg = repo::message::insert(
                &conn,
                &past_conv_id,
                MessageRole::Assistant,
                "里程碑结论：采用 SQLite FTS5 本地检索方案",
                MessageStatus::Done,
                Some(&f.model_id),
            )
            .unwrap();
            repo::conversation::set_archived(&conn, &past_conv_id, true).unwrap();
            crate::local_search::index::ensure_index(&conn).unwrap();
            crate::local_search::index::upsert_message(&conn, &past_msg.id).unwrap();
        }

        let db = Arc::new(f.db);
        let registry = Arc::new(ToolRegistry::new());
        crate::tools::conversation::register(&registry, db.clone(), std::path::PathBuf::new())
            .unwrap();

        // Effective tools expose both conversation tools when tools are allowed, and hide them under Deny.
        {
            let guard = db.lock().unwrap();
            let avail = resolve_effective_tools_with_options(
                &guard,
                &f.creds,
                None,
                &registry,
                None,
                &f.model_id,
                None,
                Some(true),
                Some(ToolApprovalPolicy::Ask),
            )
            .unwrap();
            assert!(avail.effective_tools.iter().any(|t| t == "conversation.search"));
            assert!(avail.effective_tools.iter().any(|t| t == "conversation.read"));

            let denied = resolve_effective_tools_with_options(
                &guard,
                &f.creds,
                None,
                &registry,
                None,
                &f.model_id,
                None,
                Some(true),
                Some(ToolApprovalPolicy::Deny),
            )
            .unwrap();
            assert!(denied.effective_tools.is_empty());
        }

        // Allow policy runs search -> read seamlessly without prompting.
        let store = RecordingStore::default();
        let approvals = Arc::new(ToolApprovalManager::new());
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-s".into(),
                    name: "mc_conversation_search".into(),
                    arguments: serde_json::json!({ "query": "FTS5" }).to_string(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-r".into(),
                    name: "mc_conversation_read".into(),
                    arguments: serde_json::json!({ "conversationId": past_conv_id }).to_string(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("已核对历史结论。"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "查一下之前的检索方案".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        let enabled = vec!["conversation.search".to_owned(), "conversation.read".to_owned()];
        request.tools = registry.definitions_for(&enabled).unwrap();
        let runtime_allow = ToolRunContext {
            conversation_id: current_conv_id.clone(),
            request_id: "req-conv-allow".into(),
            registry: registry.clone(),
            approvals: approvals.clone(),
            enabled_tools: enabled.clone(),
            approval_policy: ToolApprovalPolicy::Allow,
            context_budget_tokens: 24_000,
            pinned_search: None,
            fetch_pipeline: None,
            browser: None,
            db: Some(db.clone()),
            attachment_excerpts: Vec::new(),
        };
        let mut allow_events = Vec::new();
        let outcome = run_stream_with_tools_retry(
            &store,
            &adapter,
            "asst-conv-allow",
            request,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(runtime_allow),
            |ev| allow_events.push(ev),
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(
            !allow_events
                .iter()
                .any(|e| matches!(e, ChatEvent::ToolApprovalRequired { .. })),
            "Allow policy must not prompt"
        );
        assert!(allow_events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { tool_name, status: ToolCallStatus::Completed, .. }
            if tool_name == "conversation.read"
        )));

        // Ask policy MUST prompt before running conversation.search, and denying rejects execution.
        let store_ask = RecordingStore::default();
        let approvals_ask = Arc::new(ToolApprovalManager::new());
        let adapter_ask = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call-ask-s".into(),
                    name: "mc_conversation_search".into(),
                    arguments: serde_json::json!({ "query": "FTS5" }).to_string(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("用户未授权检索历史会话。"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let mut req_ask = req();
        req_ask.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "查历史".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        req_ask.tools = registry.definitions_for(&enabled).unwrap();
        let runtime_ask = ToolRunContext {
            conversation_id: current_conv_id,
            request_id: "req-conv-ask".into(),
            registry: registry.clone(),
            approvals: approvals_ask.clone(),
            enabled_tools: enabled,
            approval_policy: ToolApprovalPolicy::Ask,
            context_budget_tokens: 24_000,
            pinned_search: None,
            fetch_pipeline: None,
            browser: None,
            db: Some(db.clone()),
            attachment_excerpts: Vec::new(),
        };
        let mut prompted = false;
        let approvals_responder = approvals_ask.clone();
        let outcome_ask = run_stream_with_tools_retry(
            &store_ask,
            &adapter_ask,
            "asst-conv-ask",
            req_ask,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(runtime_ask),
            |ev| {
                if let ChatEvent::ToolApprovalRequired {
                    request_id,
                    call_id,
                    approval_id,
                    tool_name,
                    ..
                } = ev
                {
                    assert_eq!(tool_name, "conversation.search");
                    prompted = true;
                    let _ = approvals_responder.resolve(
                        &request_id,
                        &call_id,
                        &approval_id,
                        ToolApprovalDecision::Deny,
                    );
                }
            },
        )
        .await;

        assert!(prompted, "Ask policy must prompt before executing conversation.search");
        assert_eq!(outcome_ask.status, MessageStatus::Done);
    }

    // ------------------------------------------------------------ coverage gap tests

    fn gap_message(role: MessageRole, content: &str, status: MessageStatus) -> Message {
        Message {
            id: repo::new_id(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            reasoning_content: None,
            status,
            model_id: None,
            usage: None,
            error: None,
            tool_calls: Vec::new(),
            blocks: Vec::new(),
            sources: Vec::new(),
            attachments: Vec::new(),
            project_instruction_revision_id: None,
            project_instruction_revision: None,
            favorite: false,
            parent_message_id: None,
            variant_id: None,
            created_at: 0,
        }
    }

    fn gap_descriptor(name: &str) -> ToolDescriptor {
        ToolDescriptor {
            name: name.into(),
            description: "desc".into(),
            input_schema: json!({"type": "object", "properties": {}}),
            permission: "perm".into(),
            target: "target".into(),
            outbound_fields: vec![],
            result_destination: "result".into(),
            timeout: Duration::from_secs(5),
            max_result_bytes: 1024,
        }
    }

    fn gap_summary(call_id: &str, tool_name: &str, status: ToolCallStatus) -> ToolCallSummary {
        ToolCallSummary {
            call_id: call_id.into(),
            tool_name: tool_name.into(),
            tool_display_name: None,
            status,
            summary: "summary".into(),
            side_effect_committed: false,
            outcome_uncertain: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        }
    }

    #[test]
    fn gap_prepared_preview_and_redaction_edge_branches() {
        let prepared = PreparedChat {
            user_message_id: "u1".into(),
            assistant_message_id: "a1".into(),
            request: req(),
            enabled_tools: vec!["task.plan".into()],
            conversation_id: "c1".into(),
            context_budget_tokens: 1234,
        };
        let (result, request) = prepared.into_result("req-1".into());
        assert_eq!(result.request_id, "req-1");
        assert_eq!(result.user_message_id, "u1");
        assert_eq!(result.assistant_message_id, "a1");
        assert_eq!(request.model, "m");

        let conn = repo::test_conn();
        assert_eq!(
            preview_system_and_task(&conn, "missing-conversation", "m", "q", None, None),
            (None, None, false)
        );

        let source = AttachedSearchSource {
            id: "S1".into(),
            title: "Doc".into(),
            url: "https://example.com".into(),
            snippet: "snip".into(),
            published_at: None,
            retrieved_at: 1,
            provider_id: "p".into(),
            provider_name: "Tavily".into(),
            query: "q".into(),
        };
        let mut user = gap_message(MessageRole::User, "hello", MessageStatus::Done);
        user.sources = vec![source];
        let assistant = gap_message(MessageRole::Assistant, "plain answer", MessageStatus::Done);
        let meta = PreviewMetadata {
            blocked_reason: Some("blocked".into()),
            budget_tokens: Some(99),
            trimmed: true,
        };
        let preview = build_redacted_request_preview_full_with_meta(
            "conv-1",
            "m1",
            &[user, assistant],
            Some("Authorization: Bearer secret-token"),
            &["note sk-abc123".to_owned()],
            true,
            meta,
        );
        assert_eq!(preview.blocked_reason.as_deref(), Some("blocked"));
        assert_eq!(preview.budget_tokens, Some(99));
        assert!(preview.trimmed);
        assert!(preview.estimated_bytes > 0);
        assert!(preview.redacted_segments >= 2);
        let serialized = preview.redacted_preview.to_string();
        assert!(!serialized.contains("secret-token"));
        assert!(!serialized.contains("sk-abc123"));
        assert!(serialized.contains("plain answer"));
        assert!(serialized.contains("[S1] Doc"));

        assert_eq!(
            redact_sensitive_text("Bearer tok"),
            ("Bearer [已脱敏]".to_owned(), 1)
        );
        assert_eq!(
            redact_sensitive_text("Bearer \"tok\""),
            ("Bearer \"[已脱敏]\"".to_owned(), 1)
        );
        assert_eq!(
            redact_sensitive_text("Authorization: raw-secret"),
            ("Authorization: [已脱敏]".to_owned(), 1)
        );
        assert_eq!(
            redact_sensitive_text("Authorization: Basic dXNlcjpwYXNz"),
            ("Authorization: Basic [已脱敏]".to_owned(), 1)
        );
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig";
        let (clean_jwt, count) = redact_sensitive_text(jwt);
        assert_eq!(clean_jwt, "[已脱敏]");
        assert_eq!(count, 1);
        let (pem, pem_count) = redact_sensitive_text("-----BEGIN PRIVATE KEY-----no-end");
        assert_eq!(pem, "-----BEGIN PRIVATE KEY-----no-end");
        assert_eq!(pem_count, 0);
        let (other, other_count) = redact_sensitive_text("-----BEGIN CERTIFICATE-----abc");
        assert_eq!(other, "-----BEGIN CERTIFICATE-----abc");
        assert_eq!(other_count, 0);
    }

    #[test]
    fn gap_status_helpers_cover_disabled_provider_and_unregistered_search_tool() {
        let conn = repo::test_conn();
        let mut prefs = repo::settings::get_runtime_preferences(&conn).unwrap();
        prefs.tools_enabled = true;
        prefs.artifact_enabled = true;
        prefs.web_search_mode = WebSearchMode::Model;
        prefs.allowed_tools = vec!["mcp.srv.echo".into()];

        let art = compute_artifact_status(
            &prefs,
            false,
            ModelToolEligibility::Supported,
            true,
            true,
            "models:provider:p1",
        );
        assert_eq!(art.state, FeatureState::Disabled);
        assert_eq!(art.label, "厂商已停用");
        assert_eq!(art.settings_target.as_deref(), Some("models:provider:p1"));

        let web = compute_web_search_status(
            &prefs,
            false,
            ModelToolEligibility::Supported,
            Some("Tavily"),
            true,
            true,
            true,
            "models:provider:p1",
        );
        assert_eq!(web.state, FeatureState::Disabled);
        assert_eq!(web.label, "厂商已停用");

        let web_missing_tool = compute_web_search_status(
            &prefs,
            true,
            ModelToolEligibility::Supported,
            Some("Tavily"),
            true,
            false,
            false,
            "models:provider:p1",
        );
        assert_eq!(web_missing_tool.state, FeatureState::NeedsSetup);
        assert_eq!(web_missing_tool.label, "不可用");
        assert!(web_missing_tool.detail.contains("未注册"));

        let snap = McpStatusSnapshot {
            configured_count: 1,
            connected_count: 1,
            registered_mcp_tools: vec!["mcp.srv.echo".into()],
        };
        let mcp = compute_mcp_status(
            &prefs,
            false,
            ModelToolEligibility::Supported,
            &snap,
            "models:provider:p1",
        );
        assert_eq!(mcp.state, FeatureState::Disabled);
        assert_eq!(mcp.label, "厂商已停用");
        assert_eq!(mcp.settings_target.as_deref(), Some("models:provider:p1"));
    }

    #[test]
    fn gap_resolve_effective_tools_covers_search_modes_unregistered_and_disabled_provider() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&provider.id, "sk-test").unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let registry = ToolRegistry::new();
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        crate::tools::web_fetch::register(&registry).unwrap();
        crate::tools::web_browser::register_unpinned(&registry).unwrap();

        let set_prefs = |patch: crate::contract::RuntimePreferencesPatch| {
            repo::settings::update_runtime_preferences(&conn, &patch).unwrap();
        };
        set_prefs(crate::contract::RuntimePreferencesPatch {
            tools_enabled: Some(true),
            allowed_tools: Some(vec!["web.search".into()]),
            web_search_mode: Some(WebSearchMode::Off),
            ..Default::default()
        });
        repo::settings::set(&conn, "tools.allowed", r#"["web.search"]"#).unwrap();
        let off = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(off.blockers.iter().any(|b| b.code == "web_search_disabled"
            && b.message.contains("已关闭")));

        set_prefs(crate::contract::RuntimePreferencesPatch {
            web_search_mode: Some(WebSearchMode::Manual),
            ..Default::default()
        });
        repo::settings::set(&conn, "tools.allowed", r#"["web.search"]"#).unwrap();
        let manual = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(manual.blockers.iter().any(|b| b.code == "web_search_disabled"
            && b.message.contains("仅手动")));

        set_prefs(crate::contract::RuntimePreferencesPatch {
            web_search_mode: Some(WebSearchMode::Model),
            ..Default::default()
        });
        let no_provider = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(no_provider.blockers.iter().any(|b| b.code == "web_search_disabled"
            && b.message.contains("尚未选择默认联网检索服务商")));

        let sp = repo::search::create(
            &conn,
            crate::contract::SearchProviderKind::Tavily,
            "Tavily",
        )
        .unwrap();
        set_prefs(crate::contract::RuntimePreferencesPatch {
            default_search_provider_id: Some(sp.id.clone()),
            ..Default::default()
        });
        let no_key = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(no_key.blockers.iter().any(|b| b.code == "web_search_disabled"
            && b.message.contains("缺少 API Key")));

        set_prefs(crate::contract::RuntimePreferencesPatch {
            allowed_tools: Some(vec!["not.registered".into()]),
            web_search_mode: Some(WebSearchMode::Off),
            ..Default::default()
        });
        let unregistered = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(unregistered.effective_tools.is_empty());
        assert!(unregistered
            .blockers
            .iter()
            .any(|b| b.code == "tools_unregistered"));

        // Strict offline filters every network/MCP allowlist entry while preserving local tools.
        set_prefs(crate::contract::RuntimePreferencesPatch {
            strict_offline: Some(true),
            tools_enabled: Some(true),
            allowed_tools: Some(vec![
                "web.search".into(),
                "web.fetch".into(),
                "web.browse".into(),
                "mcp.srv.echo".into(),
                "task.plan".into(),
            ]),
            ..Default::default()
        });
        let offline = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            None,
            &model.id,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert!(offline.blockers.iter().any(|b| b.code == "strict_offline"));
        assert!(!offline
            .effective_tools
            .iter()
            .any(|t| t.starts_with("web.") || t.starts_with("mcp.")));

        // Disabled provider surfaces the provider_disabled blocker and all three disabled statuses.
        creds.set(&sp.credential_ref, "tvly-key").unwrap();
        set_prefs(crate::contract::RuntimePreferencesPatch {
            strict_offline: Some(false),
            tools_enabled: Some(true),
            artifact_enabled: Some(true),
            web_search_mode: Some(WebSearchMode::Model),
            default_search_provider_id: Some(sp.id.clone()),
            allowed_tools: Some(vec![
                "artifact.create".into(),
                "web.search".into(),
                "mcp.srv.echo".into(),
            ]),
            ..Default::default()
        });
        conn.execute("UPDATE providers SET enabled = 0 WHERE id = ?1", [&provider.id])
            .unwrap();
        let snap = McpStatusSnapshot {
            configured_count: 1,
            connected_count: 1,
            registered_mcp_tools: vec!["mcp.srv.echo".into()],
        };
        let disabled = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &registry,
            Some(&snap),
            &model.id,
            Some("   "),
            Some(true),
            None,
        )
        .unwrap();
        assert!(disabled
            .blockers
            .iter()
            .any(|b| b.code == "provider_disabled"));
        assert_eq!(
            disabled.artifact_status.as_ref().unwrap().label,
            "厂商已停用"
        );
        assert_eq!(
            disabled.web_search_status.as_ref().unwrap().label,
            "厂商已停用"
        );
        assert_eq!(disabled.mcp_status.as_ref().unwrap().label, "厂商已停用");
    }

    #[test]
    fn gap_trim_context_and_preview_cover_all_budget_branches() {
        let msg = |role, content: &str| ChatMessage {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        };
        let base = || ChatRequest {
            model: "m".into(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: ReasoningSummaryMode::default(),
        };

        let mut req_budget = base();
        req_budget.messages = vec![
            msg(MessageRole::User, "old"),
            msg(MessageRole::Assistant, "old answer"),
            msg(MessageRole::User, "new"),
        ];
        req_budget.thinking = Some(ThinkingSetting::Budget { tokens: 10 });
        trim_context(&mut req_budget, 10_000, &[]).unwrap();
        assert_eq!(req_budget.messages.len(), 3);

        let mut req_effort = base();
        req_effort.messages = vec![msg(MessageRole::User, "new")];
        req_effort.thinking = Some(ThinkingSetting::Effort { value: "high".into() });
        trim_context(&mut req_effort, 10_000, &[]).unwrap();
        assert_eq!(req_effort.messages.len(), 1);

        let mut req_system = base();
        req_system.system = Some("x".repeat(10_000));
        assert_eq!(
            trim_context(&mut req_system, 100, &[]).unwrap_err().kind,
            ErrorKind::Invalid
        );

        let mut req_empty = base();
        trim_context(&mut req_empty, 10_000, &[]).unwrap();

        let mut req_pinned = base();
        req_pinned.messages = vec![
            msg(MessageRole::User, &"x".repeat(300)),
            msg(MessageRole::User, "new"),
        ];
        let err = trim_context(&mut req_pinned, 2_060, &[true, false]).unwrap_err();
        assert!(err.message.contains("已固定的上下文项"));

        // Preview trimming variants.
        let make_message = |id: &str, content: &str| {
            let mut m = gap_message(MessageRole::User, content, MessageStatus::Done);
            m.id = id.into();
            m
        };
        let mut preview_msgs = vec![make_message("u1", "old"), make_message("u2", "new")];
        let blocked = trim_preview_messages(
            &mut preview_msgs,
            Some(&"x".repeat(10_000)),
            100,
            &HashSet::new(),
        );
        assert!(blocked
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("system instructions exceed"));

        let mut empty_msgs: Vec<Message> = Vec::new();
        let empty = trim_preview_messages(&mut empty_msgs, None, 10_000, &HashSet::new());
        assert_eq!(empty, PreviewTrimOutcome::default());

        let mut huge_current = vec![make_message("u1", &"x".repeat(1000))];
        let current_blocked =
            trim_preview_messages(&mut huge_current, None, 2_060, &HashSet::new());
        assert!(current_blocked
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("current message exceeds"));

        let mut pinned_old = vec![
            make_message("u1", &"x".repeat(300)),
            make_message("u2", "new"),
        ];
        let pinned_blocked = trim_preview_messages(
            &mut pinned_old,
            None,
            2_060,
            &HashSet::from(["u1".to_owned()]),
        );
        assert!(pinned_blocked
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("已固定的上下文项"));

        let mut trimmed_msgs = vec![
            make_message("u1", &"x".repeat(300)),
            make_message("u2", "new"),
        ];
        let trimmed = trim_preview_messages(&mut trimmed_msgs, None, 2_060, &HashSet::new());
        assert!(trimmed.trimmed);
        assert_eq!(trimmed_msgs.len(), 1);
        assert_eq!(trimmed_msgs[0].content, "new");

        let mut kept_msgs = vec![make_message("u1", "old"), make_message("u2", "new")];
        let kept = trim_preview_messages(&mut kept_msgs, None, 2_060, &HashSet::new());
        assert!(!kept.trimmed);
        assert_eq!(kept_msgs.len(), 2);
    }

    #[test]
    fn gap_reply_store_mutex_and_default_methods() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Store").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();
        let db = Mutex::new(conn);
        ReplyStore::save_progress(&db, &msg.id, "partial").unwrap();
        ReplyStore::save_progress_with_reasoning(
            &db,
            &msg.id,
            "partial",
            Some("thinking"),
            &[MessageBlock::Thinking {
                text: "thinking".into(),
            }],
        )
        .unwrap();
        ReplyStore::save_tool_calls(
            &db,
            &msg.id,
            &[gap_summary("c1", "test.lookup", ToolCallStatus::Completed)],
        )
        .unwrap();
        {
            let conn = db.lock().unwrap();
            assert_eq!(
                repo::message::get(&conn, &msg.id)
                    .unwrap()
                    .reasoning_content
                    .as_deref(),
                Some("thinking")
            );
        }
        ReplyStore::save_final(
            &db,
            &msg.id,
            "final",
            MessageStatus::Done,
            Some(&usage(2, 3)),
            None,
        )
        .unwrap();
        let saved = {
            let conn = db.lock().unwrap();
            repo::message::get(&conn, &msg.id).unwrap()
        };
        assert_eq!(saved.content, "final");
        assert_eq!(saved.status, MessageStatus::Done);
        assert_eq!(saved.tool_calls.len(), 1);
        assert_eq!(saved.usage, Some(usage(2, 3)));
        ReplyStore::save_final_with_reasoning(
            &db,
            &msg.id,
            "final2",
            Some("final thinking"),
            &[MessageBlock::Thinking {
                text: "final thinking".into(),
            }],
            MessageStatus::Done,
            None,
            None,
        )
        .unwrap();
        {
            let conn = db.lock().unwrap();
            let row = repo::message::get(&conn, &msg.id).unwrap();
            assert_eq!(row.reasoning_content.as_deref(), Some("final thinking"));
            assert_eq!(row.content, "final2");
        }

        // Poisoned lock surfaces an internal error.
        let poisoned = Arc::new(Mutex::new(repo::test_conn()));
        let p2 = poisoned.clone();
        let _ = std::thread::spawn(move || {
            let _guard = p2.lock().unwrap();
            panic!("poison db lock");
        })
        .join();
        let err = ReplyStore::save_progress(&*poisoned, "m", "c").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("poisoned"));

        // Default trait methods delegate to the required methods.
        struct MinimalStore {
            progress: Mutex<Vec<String>>,
            finals: Mutex<Vec<MessageStatus>>,
        }
        impl ReplyStore for MinimalStore {
            fn save_progress(&self, _id: &str, content: &str) -> AppResult<()> {
                self.progress.lock().unwrap().push(content.to_owned());
                Ok(())
            }
            fn save_final(
                &self,
                _id: &str,
                _content: &str,
                status: MessageStatus,
                _usage: Option<&Usage>,
                _error: Option<&AppError>,
            ) -> AppResult<()> {
                self.finals.lock().unwrap().push(status);
                Ok(())
            }
        }
        let minimal = MinimalStore {
            progress: Mutex::new(Vec::new()),
            finals: Mutex::new(Vec::new()),
        };
        minimal
            .save_progress_with_reasoning("id", "progress", Some("r"), &[])
            .unwrap();
        minimal
            .save_final_with_reasoning(
                "id",
                "final",
                Some("r"),
                &[],
                MessageStatus::Done,
                None,
                None,
            )
            .unwrap();
        minimal.save_tool_calls("id", &[]).unwrap();
        assert_eq!(*minimal.progress.lock().unwrap(), vec!["progress"]);
        assert_eq!(*minimal.finals.lock().unwrap(), vec![MessageStatus::Done]);
    }

    #[test]
    fn gap_read_only_tool_failure_feedback_covers_every_arm() {
        let cases = [
            ("web.search", ErrorKind::Auth, "搜索服务认证失败", "authentication error"),
            ("web.search", ErrorKind::RateLimit, "搜索请求过于频繁", "rate-limited"),
            ("web.search", ErrorKind::Network, "搜索请求网络异常", "network error"),
            ("web.search", ErrorKind::Invalid, "bad query", "rejected the request"),
            ("web.search", ErrorKind::Provider, "联网检索暂时不可用", "provider returned an error"),
            ("web.fetch", ErrorKind::Network, "网页抓取网络异常", "Web fetch failed"),
            ("web.fetch", ErrorKind::Invalid, "bad query", "Web fetch failed"),
            ("web.fetch", ErrorKind::Provider, "无法读取该网页正文", "Web fetch failed"),
            ("web.browse", ErrorKind::Auth, "人机验证", "Internal browser retrieval failed"),
            ("web.browse", ErrorKind::Network, "内部浏览器读取网络异常", "Internal browser retrieval failed"),
            ("web.browse", ErrorKind::Invalid, "bad query", "Internal browser retrieval failed"),
            ("web.browse", ErrorKind::Provider, "内部浏览器未能读取", "Internal browser retrieval failed"),
            ("python.exec", ErrorKind::Internal, "bad query", "Isolated Python execution failed"),
            ("attachment.read_authorized", ErrorKind::NotFound, "找不到指定的已授权附件", "Authorized attachment read failed"),
            ("attachment.read_authorized", ErrorKind::Invalid, "bad query", "Authorized attachment read failed"),
            ("conversation.search", ErrorKind::Invalid, "bad query", "Conversation history search failed"),
            ("conversation.read", ErrorKind::NotFound, "找不到指定的历史会话", "Conversation history read failed"),
            ("conversation.read", ErrorKind::Invalid, "bad query", "Conversation history read failed"),
            ("memory.propose", ErrorKind::Invalid, "bad query", "Memory proposal rejected"),
            ("task.plan", ErrorKind::Invalid, "bad query", "Task plan rejected"),
            ("task.update", ErrorKind::Invalid, "bad query", "Task update rejected"),
            ("artifact.list", ErrorKind::NotFound, "找不到要查看的作品", "Failed to read local artifact"),
            ("artifact.list", ErrorKind::Invalid, "暂时无法读取作品", "Failed to read local artifact"),
            ("artifact.read", ErrorKind::NotFound, "找不到要查看的作品", "Failed to read local artifact"),
            ("artifact.read", ErrorKind::Invalid, "暂时无法读取作品", "Failed to read local artifact"),
            ("unknown.tool", ErrorKind::Internal, "工具执行失败", "Read-only tool failed"),
        ];
        for (tool, kind, summary_part, model_part) in cases {
            let error = AppError::new(kind, "bad query");
            let (summary, model) = read_only_tool_failure_feedback(tool, &error);
            assert!(
                summary.contains(summary_part),
                "{tool} {kind:?}: {summary}"
            );
            assert!(model.contains(model_part), "{tool} {kind:?}: {model}");
        }
        let error = AppError::new(ErrorKind::Invalid, "bad query");
        assert_eq!(
            read_only_tool_failure_feedback("web.search", &error).0,
            "bad query"
        );
        assert_eq!(safe_summary("\u{0007}"), "Tool completed");
        assert_eq!(safe_summary("a\u{0001}b"), "ab");
        assert_eq!(safe_summary(&"z".repeat(300)).chars().count(), MAX_TOOL_SUMMARY_CHARS);
    }

    #[test]
    fn gap_approval_presentation_covers_all_tool_kinds_and_titles() {
        let dir = std::env::temp_dir().join(format!("mc-approval-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "会话标题").unwrap();
        let archived = repo::conversation::create(&conn, "归档会话").unwrap();
        repo::conversation::set_archived(&conn, &archived.id, true).unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "季度报告",
            "# 标题\n正文",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));

        let (_, p) = approval_presentation(
            &gap_descriptor("artifact.create"),
            &json!({"title": "新作品"}),
            None,
            None,
        );
        assert_eq!(p.headline.as_deref(), Some("创建作品《新作品》？"));

        let (_, p) = approval_presentation(
            &gap_descriptor("artifact.update"),
            &json!({"artifactId": doc.id, "title": "忽略"}),
            None,
            Some(&db),
        );
        assert_eq!(p.headline.as_deref(), Some("更新《季度报告》并保留上一版？"));

        let (_, p) = approval_presentation(
            &gap_descriptor("artifact.patch"),
            &json!({"title": "标题回退"}),
            None,
            None,
        );
        assert_eq!(p.headline.as_deref(), Some("更新《标题回退》并保留上一版？"));

        let (_, p) = approval_presentation(
            &gap_descriptor("artifact.read"),
            &json!({"artifactId": doc.id}),
            None,
            Some(&db),
        );
        assert_eq!(p.headline.as_deref(), Some("读取作品《季度报告》？"));
        let (_, p) = approval_presentation(&gap_descriptor("artifact.read"), &json!({}), None, None);
        assert_eq!(p.headline.as_deref(), Some("读取作品《指定作品》？"));

        let (_, p) = approval_presentation(&gap_descriptor("artifact.list"), &json!({}), None, None);
        assert_eq!(p.headline.as_deref(), Some("查看当前会话的作品列表？"));

        let (_, p) = approval_presentation(
            &gap_descriptor("web.fetch"),
            &json!({"url": "https://example.com/a"}),
            None,
            None,
        );
        assert_eq!(p.recipient.as_deref(), Some("https://example.com/a"));

        let (d, p) = approval_presentation(
            &gap_descriptor("web.browse"),
            &json!({"query": "  rust async  ", "engine": "duckduckgo"}),
            None,
            None,
        );
        assert_eq!(d.target, "内部浏览器搜索 (duckduckgo)");
        assert_eq!(p.headline.as_deref(), Some("使用内部浏览器按关键词检索？"));
        let (d, _) = approval_presentation(
            &gap_descriptor("web.browse"),
            &json!({"query": "rust"}),
            None,
            None,
        );
        assert_eq!(d.target, "内部浏览器搜索 (bing)");
        let (d, _) = approval_presentation(
            &gap_descriptor("web.browse"),
            &json!({"query": "   ", "url": "https://example.com"}),
            None,
            None,
        );
        assert_eq!(d.target, "https://example.com");

        let (_, p) = approval_presentation(
            &gap_descriptor("python.exec"),
            &json!({"code": "print(1)", "inputLabel": "data"}),
            None,
            None,
        );
        assert!(p.outbound_preview.unwrap().contains("data"));

        let (_, p) = approval_presentation(
            &gap_descriptor("attachment.read_authorized"),
            &json!({"assetId": "asset-9"}),
            None,
            None,
        );
        assert_eq!(p.outbound_preview.as_deref(), Some("附件 ID：asset-9"));
        let (_, p) = approval_presentation(
            &gap_descriptor("attachment.read_authorized"),
            &json!({}),
            None,
            None,
        );
        assert_eq!(p.outbound_preview.as_deref(), Some("附件 ID：指定附件"));

        let (_, p) = approval_presentation(
            &gap_descriptor("conversation.search"),
            &json!({"query": "topic", "scope": "project", "includeArchived": false}),
            None,
            None,
        );
        let preview = p.outbound_preview.unwrap();
        assert!(preview.contains("仅当前项目"));
        assert!(preview.contains("仅活跃会话"));

        let (_, p) = approval_presentation(
            &gap_descriptor("conversation.read"),
            &json!({"conversationId": conv.id, "limit": 5}),
            None,
            Some(&db),
        );
        assert!(p.headline.unwrap().contains("《会话标题》"));
        let (_, p) = approval_presentation(
            &gap_descriptor("conversation.read"),
            &json!({"conversationId": archived.id}),
            None,
            Some(&db),
        );
        assert!(p.headline.unwrap().contains("（已归档）"));
        let (_, p) = approval_presentation(
            &gap_descriptor("conversation.read"),
            &json!({"conversationId": "missing"}),
            None,
            Some(&db),
        );
        assert!(p.headline.unwrap().contains("指定历史会话"));
        assert!(p.outbound_preview.unwrap().contains("最多 12 条消息"));

        for (name, expected) in [
            ("memory.propose", "生成待确认的记忆建议？"),
            ("task.plan", "创建任务进度清单？"),
            ("task.update", "更新任务进度状态？"),
        ] {
            let (_, p) = approval_presentation(&gap_descriptor(name), &json!({}), None, None);
            assert_eq!(p.headline.as_deref(), Some(expected));
        }
        let (_, p) = approval_presentation(&gap_descriptor("mcp.srv.echo"), &json!({}), None, None);
        assert_eq!(p.headline.as_deref(), Some("调用外部工具「mcp.srv.echo」？"));
        assert_eq!(p.recipient.as_deref(), Some("target"));
        let (_, p) = approval_presentation(
            &gap_descriptor("mcp.srv.publish"),
            &json!({
                "destination": "team-reports",
                "body": "Quarterly report for review",
                "credentials": {"apiKey": "mcp-test-key-never-display"},
                "options": [{"authorization": "Bearer mcp-token-never-display", "enabled": true}],
                "callback": "https://example.test/notify?token=callback-never-display"
            }),
            None,
            None,
        );
        let preview = p.outbound_preview.unwrap();
        assert!(preview.contains("team-reports"));
        assert!(preview.contains("Quarterly report for review"));
        assert!(preview.contains("true"));
        assert!(preview.contains("已脱敏"));
        assert!(!preview.contains("never-display"));
        assert!(p.risk_note.unwrap().contains("实际副作用未知"));

        let (_, p) = approval_presentation(&gap_descriptor("unknown.tool"), &json!({}), None, None);
        assert!(p.headline.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_tool_helper_branches() {
        assert!(stages_draft("artifact.patch", &json!({})));
        assert!(stages_draft(
            "artifact.create",
            &json!({"type": "composition", "content": r#"{"schemaVersion":2}"#})
        ));
        assert!(!stages_draft(
            "artifact.create",
            &json!({"type": "composition", "content": r#"{"schemaVersion":1}"#})
        ));
        assert!(stages_draft(
            "artifact.create",
            &json!({"type": "composition", "content": "not-json"})
        ));
        assert!(!stages_draft(
            "artifact.create",
            &json!({"type": "markdown", "content": "{}"})
        ));
        assert!(!stages_draft("web.search", &json!({})));

        let err = AppError::invalid("bad");
        for (cat, label) in [
            (ToolFailureCategory::JsonParse, "JSON 格式有误"),
            (ToolFailureCategory::UnknownTool, "请求了当前不可用的工具"),
            (ToolFailureCategory::PrecheckRejected, "前置条件未满足"),
            (ToolFailureCategory::SchemaValidation, "工具参数不符合要求"),
        ] {
            let (got, hint) = non_artifact_validation_feedback("demo.tool", cat, &err);
            assert!(got.contains(label));
            assert!(hint.contains(cat.as_str()));
        }

        let provider_err = AppError::new(ErrorKind::Provider, "tools are not supported");
        assert!(decorate_tool_rejection_error(provider_err.clone(), false)
            .message
            .contains("not supported"));
        assert!(decorate_tool_rejection_error(provider_err.clone(), true)
            .message
            .contains("原始错误"));
        let other_kind = AppError::new(ErrorKind::Invalid, "tools are not supported");
        assert_eq!(
            decorate_tool_rejection_error(other_kind.clone(), true),
            other_kind
        );
        let no_tool = AppError::new(ErrorKind::Provider, "server exploded");
        assert_eq!(decorate_tool_rejection_error(no_tool.clone(), true), no_tool);
        assert!(looks_like_tool_param_rejection("function calling is unsupported"));
        assert!(looks_like_tool_param_rejection("functions not allowed"));
        assert!(looks_like_tool_param_rejection("该端点不支持工具"));
        assert!(looks_like_tool_param_rejection("unknown field: tools"));
        assert!(!looks_like_tool_param_rejection("tool output too long"));
        assert!(!looks_like_tool_param_rejection("unrelated failure"));

        let r = Usage {
            reasoning_tokens: Some(2),
            ..usage(1, 1)
        };
        let r2 = Usage {
            reasoning_tokens: Some(3),
            ..usage(1, 1)
        };
        assert_eq!(add_usage(Some(r.clone()), r2).reasoning_tokens, Some(5));
        assert_eq!(
            add_usage(Some(r.clone()), usage(1, 1)).reasoning_tokens,
            Some(2)
        );
        assert_eq!(add_usage(None, r2.clone()).reasoning_tokens, Some(3));
        assert_eq!(add_usage(None, usage(1, 1)).reasoning_tokens, None);

        let mut fast = usage(1, 10);
        attach_generation_metrics(&mut fast, Duration::from_millis(5));
        assert_eq!(fast.duration_ms, None);
        assert_eq!(fast.tps, None);
        let mut zero_out = usage(1, 0);
        attach_generation_metrics(&mut zero_out, Duration::from_millis(100));
        assert_eq!(zero_out.duration_ms, Some(100));
        assert_eq!(zero_out.tps, None);
        let mut measured = usage(1, 10);
        attach_generation_metrics(&mut measured, Duration::from_millis(100));
        assert_eq!(measured.tps, Some(100.0));

        let mut blocks = Vec::new();
        assert!(append_thinking_block(&mut blocks, "a"));
        assert!(!append_thinking_block(&mut blocks, "b"));
        assert_eq!(
            blocks,
            vec![MessageBlock::Thinking { text: "ab".into() }]
        );
        append_text_block(&mut blocks, "x");
        append_text_block(&mut blocks, "y");
        assert_eq!(
            blocks.last(),
            Some(&MessageBlock::Text { text: "xy".into() })
        );
        append_tool_call_block(&mut blocks, "c1");
        append_tool_call_block(&mut blocks, "c1");
        assert_eq!(
            blocks
                .iter()
                .filter(|b| matches!(b, MessageBlock::ToolCall { call_id } if call_id == "c1"))
                .count(),
            1
        );

        let mut mcp_desc = gap_descriptor("mcp.srv.echo");
        mcp_desc.target = "  Echo Server  ".into();
        assert_eq!(tool_display_name(&mcp_desc).as_deref(), Some("Echo Server"));
        mcp_desc.target = "   ".into();
        assert_eq!(tool_display_name(&mcp_desc), None);
        assert_eq!(tool_display_name(&gap_descriptor("web.search")), None);

        assert!(!tool_requires_approval_in_ask("artifact.guide"));
        assert!(!tool_requires_approval_in_ask("memory.propose"));
        assert!(!tool_requires_approval_in_ask("task.plan"));
        assert!(!tool_requires_approval_in_ask("task.update"));
        assert!(tool_requires_approval_in_ask("python.exec"));

        assert_eq!(
            tool_preparing_summary("python.exec", ToolApprovalPolicy::Ask),
            "正在准备调用参数，稍后确认授权"
        );
        assert_eq!(
            tool_preparing_summary("artifact.guide", ToolApprovalPolicy::Ask),
            "正在阅读作品使用指南…"
        );
        assert_eq!(
            tool_preparing_summary("memory.propose", ToolApprovalPolicy::Ask),
            "正在整理记忆建议…"
        );
        assert_eq!(
            tool_preparing_summary("task.plan", ToolApprovalPolicy::Ask),
            "正在规划任务步骤…"
        );
        assert_eq!(
            tool_preparing_summary("task.update", ToolApprovalPolicy::Ask),
            "正在更新任务进度…"
        );
        for (name, expected) in [
            ("artifact.create", "正在编写作品内容…"),
            ("artifact.patch", "正在编排作品修改…"),
            ("artifact.update", "正在编写作品更新…"),
            ("artifact.read", "正在准备读取作品…"),
            ("artifact.list", "正在准备查看作品列表…"),
            ("artifact.guide", "正在阅读作品使用指南…"),
            ("web.search", "正在准备联网检索…"),
            ("web.fetch", "正在准备读取网页…"),
            ("web.browse", "正在准备使用内部浏览器…"),
            ("python.exec", "正在编写 Python 计算代码…"),
            ("memory.propose", "正在整理记忆建议…"),
            ("task.plan", "正在规划任务步骤…"),
            ("task.update", "正在更新任务进度…"),
            ("attachment.read_authorized", "正在准备读取附件…"),
            ("conversation.search", "正在准备检索历史会话…"),
            ("conversation.read", "正在准备读取历史会话…"),
            ("mcp.srv.echo", "正在准备调用外部工具…"),
            ("other", "正在准备调用参数…"),
        ] {
            assert_eq!(
                tool_preparing_summary(name, ToolApprovalPolicy::Allow),
                expected,
                "{name}"
            );
        }
        for (name, expected) in [
            ("artifact.create", "正在创建作品…"),
            ("artifact.patch", "正在编排作品草稿…"),
            ("artifact.update", "正在更新作品…"),
            ("artifact.read", "正在读取作品内容…"),
            ("artifact.list", "正在查看作品列表…"),
            ("artifact.guide", "正在阅读作品使用指南…"),
            ("web.search", "正在检索相关网页…"),
            ("web.fetch", "正在读取网页正文…"),
            ("web.browse", "正在使用内部浏览器读取网页…"),
            ("python.exec", "正在隔离沙箱中运行计算…"),
            ("memory.propose", "正在整理待确认的记忆建议…"),
            ("task.plan", "正在规划任务步骤…"),
            ("task.update", "正在更新任务进度…"),
            ("attachment.read_authorized", "正在读取已授权附件…"),
            ("conversation.search", "正在检索历史会话…"),
            ("conversation.read", "正在读取历史会话…"),
            ("mcp.srv.echo", "正在调用外部工具…"),
            ("other", "正在执行…"),
        ] {
            assert_eq!(tool_running_summary(name), expected, "{name}");
        }

        // Tool summary persistence, finalize skip and event emission.
        let store = RecordingStore::default();
        let mut calls = Vec::new();
        persist_tool_summary(
            &store,
            "m",
            &mut calls,
            gap_summary("c1", "web.search", ToolCallStatus::Running),
        )
        .unwrap();
        let mut updated = gap_summary("c1", "web.search", ToolCallStatus::Completed);
        updated.summary = "done".into();
        persist_tool_summary(&store, "m", &mut calls, updated.clone()).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].status, ToolCallStatus::Completed);
        assert_eq!(store.tool_calls.lock().unwrap().len(), 1);

        let mut events = Vec::new();
        finalize_announced_calls(
            &mut |e| events.push(e),
            &[
                ("c1".into(), "web.search".into(), None),
                ("c2".into(), "mcp.x".into(), Some("X".into())),
            ],
            &HashSet::from(["c1".to_owned()]),
            ToolCallStatus::Failed,
            "interrupted",
        );
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            ChatEvent::ToolStatus { call_id, status: ToolCallStatus::Failed, .. } if call_id == "c2"
        ));
        let mut emitted = Vec::new();
        emit_tool_status(&mut |e| emitted.push(e), &updated);
        assert_eq!(emitted.len(), 1);

        // Proposal event edge branches.
        let mut propose = crate::tools::ToolOutput {
            content: json!({"proposalId": ""}).to_string(),
            summary: "s".into(),
            side_effect_committed: false,
            artifact_id: Some("a".into()),
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: Some("propose".into()),
            compute_result: None,
        };
        assert!(proposal_created_event("conv", &propose).is_none());
        propose.content = json!({"proposalId": "p1"}).to_string();
        assert!(proposal_created_event("conv", &propose).is_none());

        // Prepared tool call history mapping and tool result message.
        let call = ToolCall {
            id: "call-1".into(),
            name: "demo".into(),
            arguments: "{}".into(),
        };
        let prepared = vec![PreparedToolCall::Unknown {
            call: call.clone(),
            requested_name: "demo".into(),
        }];
        assert_eq!(turn_calls_for_history(&prepared), vec![call.clone()]);
        let result = tool_result_message(&call, "out");
        assert_eq!(result.role, MessageRole::Tool);
        assert_eq!(result.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(result.tool_call_name.as_deref(), Some("demo"));
    }

    #[test]
    fn gap_append_active_artifact_context_branches() {
        let dir = std::env::temp_dir().join(format!("mc-active-art-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Active artifact").unwrap();
        let other = repo::conversation::create(&conn, "Other").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "作品标题",
            "# 标题\n正文",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let ctx = crate::contract::ActiveArtifactContext {
            artifact_id: doc.id.clone(),
            displayed_version_id: Some("old-version".into()),
        };
        let mut request = req();
        append_active_artifact_context(&conn, &mut request, &conv.id, None, &["artifact.read".into()]);
        assert!(request.system.is_none());
        append_active_artifact_context(&conn, &mut request, &conv.id, Some(&ctx), &[]);
        assert!(request.system.is_none());
        let missing = crate::contract::ActiveArtifactContext {
            artifact_id: "missing".into(),
            displayed_version_id: None,
        };
        append_active_artifact_context(&conn, &mut request, &conv.id, Some(&missing), &["artifact.read".into()]);
        assert!(request.system.is_none());
        append_active_artifact_context(&conn, &mut request, &other.id, Some(&ctx), &["artifact.read".into()]);
        assert!(request.system.is_none());

        append_active_artifact_context(&conn, &mut request, &conv.id, Some(&ctx), &["artifact.read".into()]);
        let system = request.system.as_deref().unwrap();
        assert!(system.contains("Active workspace artifact reference"));
        assert!(system.contains("作品标题"));
        assert!(system.contains("\"viewingHistorical\":true"));
        assert!(system.contains("\"versionNumber\":1"));

        request.system = Some("BASE".into());
        let current = crate::contract::ActiveArtifactContext {
            artifact_id: doc.id,
            displayed_version_id: Some(doc.version_id.clone()),
        };
        append_active_artifact_context(&conn, &mut request, &conv.id, Some(&current), &["artifact.read".into()]);
        assert!(request.system.as_deref().unwrap().starts_with("BASE\n\n"));
        assert!(request.system.as_deref().unwrap().contains("\"viewingHistorical\":false"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_resolve_stored_edit_target_note_for_user_all_outcomes() {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-stored-user-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "Stored edit").unwrap();
        let other = repo::conversation::create(&conn, "Other").unwrap();
        let tools = vec!["artifact.read".to_owned(), "artifact.update".to_owned()];

        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, "missing", &tools)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        let user = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &other.id, &user.id, &tools)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        let assistant = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "ok",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &assistant.id, &tools)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &user.id, &tools)
                .unwrap(),
            (None, false)
        );
        repo::message::set_edit_target_json(&conn, &user.id, Some("   ")).unwrap();
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &user.id, &tools)
                .unwrap(),
            (None, false)
        );
        repo::message::set_edit_target_json(&conn, &user.id, Some("{bad-json")).unwrap();
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &user.id, &tools)
                .unwrap(),
            (None, true)
        );

        // Valid stored target resolves to Some((target, note)).
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "报告",
            "# 标题\n\n正文",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let target = crate::contract::ArtifactEditTarget {
            kind: crate::contract::ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            &target,
        )
        .unwrap();
        let reference = crate::contract::ArtifactEditTargetRef {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target: target.clone(),
            original_hash: located.original_hash.clone(),
            original_fragment: located.original_fragment.clone(),
        };
        repo::message::set_edit_target_json(
            &conn,
            &user.id,
            Some(&serde_json::to_string(&reference).unwrap()),
        )
        .unwrap();
        let (resolved, stale) =
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &user.id, &tools)
                .unwrap();
        assert!(!stale);
        let (resolved_ref, note) = resolved.unwrap();
        assert_eq!(resolved_ref, reference);
        assert!(note.contains("Targeted edit target selected by the user"));

        // Artifact version mismatch makes the stored target stale.
        repo::artifact::update(
            &conn,
            &dir,
            &doc.id,
            &doc.version_id,
            "# 标题\n\n正文（更新）",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            resolve_stored_edit_target_note_for_user(&conn, &dir, &conv.id, &user.id, &tools)
                .unwrap(),
            (None, true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_persist_web_fetch_sources_labels_and_emits() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Sources").unwrap();
        let assistant = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "answer",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let snap = |origin_prefix: &str, provider: Option<&str>| {
            crate::tools::web_fetch::WebFetchSnapshotData {
                title: "Page".into(),
                final_url: "https://example.com/final".into(),
                canonical_url: "https://example.com/canonical".into(),
                domain: "example.com".into(),
                snippet: "snippet".into(),
                snippet_basis: crate::contract::SnippetBasis::WebPageBody,
                retrieved_at: 10,
                content_version: "v1".into(),
                truncated: false,
                next_cursor: None,
                warnings: vec![],
                block_count: 1,
                table_count: 0,
                provider_display_name: provider.map(str::to_owned),
                origin_prefix: origin_prefix.into(),
                query_text: None,
            }
        };
        let mut events = Vec::new();
        let labels = persist_web_fetch_sources_and_emit(
            &db,
            &assistant.id,
            &[snap("", None), snap("web_fetch", Some("ProviderX"))],
            &mut |e| events.push(e),
        );
        assert_eq!(labels, vec!["B1".to_owned(), "B2".to_owned()]);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            ChatEvent::SourcesUpdated { message_id, sources } if message_id == &assistant.id && sources.len() == 2
        ));

        // Second call continues numbering from existing B2 -> B3.
        let mut events2 = Vec::new();
        let labels2 = persist_web_fetch_sources_and_emit(
            &db,
            &assistant.id,
            &[snap("web_fetch", None)],
            &mut |e| events2.push(e),
        );
        assert_eq!(labels2, vec!["B3".to_owned()]);
        assert_eq!(events2.len(), 1);

        let mut events3 = Vec::new();
        assert!(persist_web_fetch_sources_and_emit(&db, &assistant.id, &[], &mut |e| events3.push(e)).is_empty());
        assert!(events3.is_empty());
    }

    #[test]
    fn gap_system_instruction_gate_and_research_skill_selection() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let openai = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&openai.id, "sk-test").unwrap();
        let embedding = repo::model::add(
            &conn,
            &openai.id,
            "text-embedding-3-large",
            "Embedding",
        )
        .unwrap();
        let gateway = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Gateway".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://gateway.example/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&gateway.id, "sk-gw").unwrap();
        let unknown = repo::model::add(&conn, &gateway.id, "custom-x", "Custom X").unwrap();

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                global_instructions: Some("GLOBAL_RULE".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let conv = repo::conversation::create(&conn, "Gate").unwrap();
        let target_embedding = resolve_target(&conn, &creds, &embedding.id).unwrap();
        let err = begin_send(&conn, &conv.id, &target_embedding, "hello").unwrap_err();
        assert!(err.message.contains("当前模型不支持系统指令"));
        assert!(err.message.contains("全局指令"));

        let target_unknown = resolve_target(&conn, &creds, &unknown.id).unwrap();
        let err = begin_send(&conn, &conv.id, &target_unknown, "hello").unwrap_err();
        assert!(err.message.contains("尚未验证"));
        assert!(err.message.contains("全局指令"));

        // Project layer with a real project name appears in the gate message.
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                global_instructions: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        let project = crate::projects::repo::create(&conn, "项目甲", None, Some("PROJECT_RULE"))
            .unwrap();
        let proj_conv = repo::conversation::create(&conn, "Project gate").unwrap();
        crate::projects::repo::move_conversation(&conn, &proj_conv.id, Some(&project.id))
            .unwrap();
        let err = begin_send(&conn, &proj_conv.id, &target_unknown, "hello").unwrap_err();
        assert!(err.message.contains("项目「项目甲」指令"));

        let skills = select_research_skills("对比 营收 报告");
        assert_eq!(skills.len(), 4);
        let qa = select_research_skills("普通问题");
        assert_eq!(qa.len(), 2);

        // web.fetch skill is attached when enabled.
        let supported_provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI Supported".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&supported_provider.id, "sk-ok").unwrap();
        let supported = repo::model::add(&conn, &supported_provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target_supported = resolve_target(&conn, &creds, &supported.id).unwrap();
        let conv2 = repo::conversation::create(&conn, "Web fetch skill").unwrap();
        let prepared = begin_send_with_effective_tools(
            &conn,
            &conv2.id,
            &target_supported,
            "读取网页",
            None,
            Some(&["web.fetch".to_owned(), "web.browse".to_owned()]),
        )
        .unwrap();
        assert!(prepared.request.system.unwrap().contains("web.fetch"));
    }

    #[test]
    fn gap_retry_edit_resend_and_rollback_error_branches() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&provider.id, "sk-test").unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = resolve_target(&conn, &creds, &model.id).unwrap();
        let dir = std::env::temp_dir().join(format!("mc-retry-branches-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = ModelMetaCache::new();

        // Retry: done reply rejected.
        let conv = repo::conversation::create(&conn, "Retry").unwrap();
        let u1 = repo::message::insert(&conn, &conv.id, MessageRole::User, "q", MessageStatus::Done, None).unwrap();
        let done = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "ok", MessageStatus::Done, Some(&model.id)).unwrap();
        let err = begin_retry_with_caches(&conn, &done.id, &target, None, None, Some(&cache)).unwrap_err();
        assert!(err.message.contains("only failed or cancelled"));

        // Retry: committed tool call rejected.
        let a_tool = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "", MessageStatus::Error, Some(&model.id)).unwrap();
        let mut committed = gap_summary("c1", "web.fetch", ToolCallStatus::Completed);
        committed.side_effect_committed = true;
        repo::message::update_tool_calls(&conn, &a_tool.id, &[committed]).unwrap();
        let err = begin_retry(&conn, &a_tool.id, &target).unwrap_err();
        assert!(err.message.contains("committed or uncertain"));
        repo::message::delete(&conn, &a_tool.id).unwrap();

        // Retry: only latest reply can be retried.
        let failed = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "", MessageStatus::Error, Some(&model.id)).unwrap();
        let u2 = repo::message::insert(&conn, &conv.id, MessageRole::User, "later", MessageStatus::Done, None).unwrap();
        let err = begin_retry(&conn, &failed.id, &target).unwrap_err();
        assert!(err.message.contains("only the latest reply"));
        repo::message::delete(&conn, &u2.id).unwrap();
        repo::message::delete(&conn, &failed.id).unwrap();

        // Retry: no preceding user message.
        let conv_no_user = repo::conversation::create(&conn, "No user").unwrap();
        let orphan = repo::message::insert(&conn, &conv_no_user.id, MessageRole::Assistant, "", MessageStatus::Error, Some(&model.id)).unwrap();
        let err = begin_retry(&conn, &orphan.id, &target).unwrap_err();
        assert!(err.message.contains("no user message"));

        // Retry: summary + task directive + project instruction ref with cached metadata.
        let project = crate::projects::repo::create(&conn, "项目", None, Some("PROJECT_RULE")).unwrap();
        let conv2 = repo::conversation::create(&conn, "Retry rich").unwrap();
        crate::projects::repo::move_conversation(&conn, &conv2.id, Some(&project.id)).unwrap();
        let user2 = repo::message::insert(&conn, &conv2.id, MessageRole::User, "question", MessageStatus::Done, None).unwrap();
        let failed2 = repo::message::insert(&conn, &conv2.id, MessageRole::Assistant, "", MessageStatus::Error, Some(&model.id)).unwrap();
        conn.execute(
            "INSERT INTO context_summaries (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, 3, 'SUMMARY_TEXT', NULL, 1)",
            [&conv2.id],
        )
        .unwrap();
        repo::task_progress::create_or_replace_plan(
            &conn,
            &conv2.id,
            Some("req-retry"),
            Some(&failed2.id),
            "Retry task",
            &["step one".into()],
            Some(1),
        )
        .unwrap();
        let prepared = begin_retry_with_caches(&conn, &failed2.id, &target, None, None, Some(&cache)).unwrap();
        let sys = prepared.request.system.unwrap();
        assert!(sys.contains("SUMMARY_TEXT"));
        assert!(sys.contains("Retry task"));
        let new_assistant = repo::message::get(&conn, &prepared.assistant_message_id).unwrap();
        assert_eq!(new_assistant.project_instruction_revision, Some(1));
        assert_eq!(prepared.user_message_id, user2.id);

        // Edit resend errors: missing conversation, blocked budget, missing message, non-user message.
        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn, &dir, "missing-conv", &u1.id, &target, "edit", None, None, Some(&cache), None, false, &crate::clock::SystemClock
            )
            .unwrap_err()
            .message,
            "conversation not found"
        );
        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn, &dir, &conv.id, "missing-msg", &target, "edit", None, None, None, None, false, &crate::clock::SystemClock
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn, &dir, &conv.id, &done.id, &target, "edit", None, None, None, None, false, &crate::clock::SystemClock
            )
            .unwrap_err()
            .message,
            "只能编辑用户消息"
        );
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES ('ci-huge-edit', ?1, 'huge', 'message', 1, 0, 9999999, 2)",
            [&conv.id],
        )
        .unwrap();
        assert_eq!(
            begin_edit_resend_with_notes_and_clock(
                &conn, &dir, &conv.id, &u1.id, &target, "edit", None, None, None, None, false, &crate::clock::SystemClock
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        conn.execute("DELETE FROM conversation_context_items WHERE id = 'ci-huge-edit'", [])
            .unwrap();

        // Edit resend: notes merge, summary/task injection, auto-title and project ref.
        let conv3 = repo::conversation::create(&conn, DEFAULT_TITLE).unwrap();
        crate::projects::repo::move_conversation(&conn, &conv3.id, Some(&project.id)).unwrap();
        let user3 = repo::message::insert(&conn, &conv3.id, MessageRole::User, "old", MessageStatus::Done, None).unwrap();
        conn.execute(
            "INSERT INTO context_summaries (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, 4, 'EDIT_SUMMARY', NULL, 1)",
            [&conv3.id],
        )
        .unwrap();
        repo::task_progress::create_or_replace_plan(
            &conn,
            &conv3.id,
            Some("req-edit"),
            Some(&user3.id),
            "Edit task",
            &["edit step".into()],
            Some(1),
        )
        .unwrap();
        let prepared = begin_edit_resend_with_notes_and_clock(
            &conn,
            &dir,
            &conv3.id,
            &user3.id,
            &target,
            "全新标题内容",
            None,
            None,
            Some(&cache),
            Some("NOTES"),
            false,
            &crate::clock::SystemClock,
        )
        .unwrap();
        let sys = prepared.request.system.unwrap();
        assert!(sys.contains("EDIT_SUMMARY"));
        assert!(sys.contains("Edit task"));
        assert!(prepared.request.messages[0].content.contains("NOTES"));
        let new_assistant = repo::message::get(&conn, &prepared.assistant_message_id).unwrap();
        assert_eq!(new_assistant.project_instruction_revision, Some(1));
        let renamed = repo::conversation::get(&conn, &conv3.id).unwrap();
        assert_eq!(renamed.title, "全新标题内容");

        // Notes-only edit with empty content does not add a separator.
        let user3b = repo::message::insert(&conn, &conv3.id, MessageRole::User, "", MessageStatus::Done, None).unwrap();
        let prepared_notes = begin_edit_resend_with_notes_and_clock(
            &conn,
            &dir,
            &conv3.id,
            &user3b.id,
            &target,
            "",
            None,
            None,
            None,
            Some("ONLY_NOTES"),
            false,
            &crate::clock::SystemClock,
        )
        .unwrap();
        assert_eq!(prepared_notes.request.messages.last().unwrap().content, "ONLY_NOTES");

        // Rollback: missing conversation and restored edit target (fresh vs stale vs malformed).
        assert_eq!(
            rollback_to_user_message(&conn, &dir, "missing-conv", &u1.id)
                .unwrap_err()
                .message,
            "conversation not found"
        );
        let (removed, cancelled) = truncate_conversation_tail_tx(&conn, &conv.id, &[]).unwrap();
        assert!(removed.is_empty());
        assert_eq!(cancelled, 0);

        let conv4 = repo::conversation::create(&conn, "Rollback edit").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv4.id,
            crate::contract::ArtifactType::Markdown,
            "回退作品",
            "# 标题\n\n正文",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let target_ref = crate::contract::ArtifactEditTarget {
            kind: crate::contract::ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &conn, &dir, &conv4.id, &doc.id, &doc.version_id, &target_ref
        )
        .unwrap();
        let reference = crate::contract::ArtifactEditTargetRef {
            conversation_id: conv4.id.clone(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target: target_ref,
            original_hash: located.original_hash.clone(),
            original_fragment: located.original_fragment.clone(),
        };
        let user4 = repo::message::insert(&conn, &conv4.id, MessageRole::User, "改", MessageStatus::Done, None).unwrap();
        repo::message::set_edit_target_json(
            &conn,
            &user4.id,
            Some(&serde_json::to_string(&reference).unwrap()),
        )
        .unwrap();
        let rolled = rollback_to_user_message(&conn, &dir, &conv4.id, &user4.id).unwrap();
        assert_eq!(rolled.restored_edit_target, Some(reference.clone()));

        let user5 = repo::message::insert(&conn, &conv4.id, MessageRole::User, "改2", MessageStatus::Done, None).unwrap();
        repo::message::set_edit_target_json(&conn, &user5.id, Some("{bad")).unwrap();
        let rolled_bad = rollback_to_user_message(&conn, &dir, &conv4.id, &user5.id).unwrap();
        assert!(rolled_bad.restored_edit_target.is_none());

        let user6 = repo::message::insert(&conn, &conv4.id, MessageRole::User, "改3", MessageStatus::Done, None).unwrap();
        let mut stale = reference;
        stale.version_id = "old-version".into();
        repo::message::set_edit_target_json(
            &conn,
            &user6.id,
            Some(&serde_json::to_string(&stale).unwrap()),
        )
        .unwrap();
        let rolled_stale = rollback_to_user_message(&conn, &dir, &conv4.id, &user6.id).unwrap();
        assert!(rolled_stale.restored_edit_target.is_none());

        // Running research run blocks rollback and edit resend.
        let conv5 = repo::conversation::create(&conn, "Research busy").unwrap();
        let user7 = repo::message::insert(&conn, &conv5.id, MessageRole::User, "hi", MessageStatus::Done, None).unwrap();
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, created_at, updated_at)
             VALUES ('rr-1', ?1, 'research', 'searching', 1, 1)",
            [&conv5.id],
        )
        .unwrap();
        let err = rollback_to_user_message(&conn, &dir, &conv5.id, &user7.id).unwrap_err();
        assert!(err.message.contains("专题研究"));
        let err = begin_edit_resend_with_notes_and_clock(
            &conn, &dir, &conv5.id, &user7.id, &target, "edit", None, None, None, None, false, &crate::clock::SystemClock
        )
        .unwrap_err();
        assert!(err.message.contains("专题研究"));


        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------------------ runtime tool-loop gap helpers

    #[derive(Clone)]
    enum GapToolOutcome {
        Output(crate::tools::ToolOutput),
        Error(AppError),
        SleepThenOutput(Duration, crate::tools::ToolOutput),
        CancelThenOutput(CancellationToken, crate::tools::ToolOutput),
    }

    struct GapTool {
        descriptor: ToolDescriptor,
        outcome: GapToolOutcome,
        precheck_failures: Arc<AtomicUsize>,
        precheck_error: AppError,
        execute_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl crate::tools::AgentTool for GapTool {
        fn descriptor(&self) -> ToolDescriptor {
            self.descriptor.clone()
        }

        fn precheck(&self, _context: &ToolContext, _arguments: &Value) -> AppResult<()> {
            let remaining = self.precheck_failures.load(Ordering::SeqCst);
            if remaining > 0 {
                self.precheck_failures.fetch_sub(1, Ordering::SeqCst);
                return Err(self.precheck_error.clone());
            }
            Ok(())
        }

        async fn execute(
            &self,
            _context: ToolContext,
            _arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<crate::tools::ToolOutput> {
            self.execute_calls.fetch_add(1, Ordering::SeqCst);
            match &self.outcome {
                GapToolOutcome::Output(output) => Ok(output.clone()),
                GapToolOutcome::Error(error) => Err(error.clone()),
                GapToolOutcome::SleepThenOutput(delay, output) => {
                    tokio::time::sleep(*delay).await;
                    Ok(output.clone())
                }
                GapToolOutcome::CancelThenOutput(cancel, output) => {
                    cancel.cancel();
                    Ok(output.clone())
                }
            }
        }
    }

    fn gap_output(content: &str, summary: &str) -> crate::tools::ToolOutput {
        crate::tools::ToolOutput {
            content: content.into(),
            summary: summary.into(),
            side_effect_committed: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        }
    }

    fn gap_tool(
        name: &str,
        schema: Value,
        timeout: Duration,
        max_result_bytes: usize,
        outcome: GapToolOutcome,
    ) -> GapTool {
        GapTool {
            descriptor: ToolDescriptor {
                name: name.into(),
                description: format!("gap test tool {name}"),
                input_schema: schema,
                permission: "test".into(),
                target: "local test".into(),
                outbound_fields: vec![],
                result_destination: "model".into(),
                timeout,
                max_result_bytes,
            },
            outcome,
            precheck_failures: Arc::new(AtomicUsize::new(0)),
            precheck_error: AppError::invalid("precheck rejected"),
            execute_calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn gap_permissive_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string"},
                "cursor": {"type": "string"},
                "query": {"type": "string"},
                "engine": {"type": "string"},
                "artifactId": {"type": "string"},
                "operations": {"type": "array"}
            },
            "additionalProperties": true
        })
    }

    fn gap_runtime(
        registry: Arc<ToolRegistry>,
        enabled_tools: Vec<String>,
        approval_policy: ToolApprovalPolicy,
    ) -> ToolRunContext {
        ToolRunContext {
            request_id: "req-gap".into(),
            conversation_id: "conv-gap".into(),
            enabled_tools,
            context_budget_tokens: 24_000,
            registry,
            approvals: Arc::new(ToolApprovalManager::new()),
            approval_policy,
            pinned_search: None,
            browser: None,
            fetch_pipeline: None,
            db: None,
            attachment_excerpts: vec![],
        }
    }

    fn gap_tool_request(registry: &ToolRegistry, enabled: &[String]) -> ChatRequest {
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "question".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        request.tools = registry.definitions_for(enabled).unwrap();
        request
    }

    fn gap_call_script(call_id: &str, name: &str, arguments: &str) -> Vec<Vec<Step>> {
        vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: call_id.into(),
                    name: name.into(),
                    arguments: arguments.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                delta("done"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]
    }

    async fn gap_run_tools<F>(
        store: &RecordingStore,
        adapter: &dyn ProviderAdapter,
        assistant_id: &str,
        request: ChatRequest,
        cancel: CancellationToken,
        runtime: ToolRunContext,
        mut on_prompt: F,
    ) -> (StreamOutcome, Vec<ChatEvent>)
    where
        F: FnMut(&ChatEvent, &Arc<ToolApprovalManager>, &CancellationToken) -> Option<ToolApprovalDecision>,
    {
        let approvals = runtime.approvals.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let run_cancel = cancel.clone();
        let run = run_stream_with_tools_retry(
            store,
            adapter,
            assistant_id,
            request,
            run_cancel,
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            Some(runtime),
            move |event| {
                let _ = sender.send(event);
            },
        );
        tokio::pin!(run);
        let mut events = Vec::new();
        let outcome = loop {
            tokio::select! {
                outcome = &mut run => break outcome,
                event = receiver.recv() => {
                    let Some(event) = event else { continue };
                    if let ChatEvent::ToolApprovalRequired { request_id, call_id, approval_id, .. } = &event {
                        if let Some(decision) = on_prompt(&event, &approvals, &cancel) {
                            approvals.resolve(request_id, call_id, approval_id, decision).unwrap();
                        }
                    }
                    events.push(event);
                }
            }
        };
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        (outcome, events)
    }

    #[test]
    fn gap_model_supports_task_fallback_and_target_helpers() {
        let conn = repo::test_conn();
        let creds = InMemoryCredentialStore::new();
        let openai = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&openai.id, "sk-openai").unwrap();
        let chat = repo::model::add(&conn, &openai.id, "gpt-4o", "GPT-4o").unwrap();
        let embed =
            repo::model::add(&conn, &openai.id, "text-embedding-3-large", "Embedding").unwrap();
        let deepseek = repo::provider::create(
            &conn,
            &NewProvider {
                name: "DeepSeek".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.deepseek.com/v1".into(),
                preset_id: Some("deepseek".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&deepseek.id, "sk-ds").unwrap();
        let no_tools =
            repo::model::add(&conn, &deepseek.id, "deepseek-v3.2-speciale", "Speciale").unwrap();
        let backup = repo::model::add(&conn, &openai.id, "gpt-4o-mini", "GPT-4o mini").unwrap();
        let cache = ModelMetaCache::new();

        assert!(model_supports_task(&conn, &chat.id, "writing", Some(&cache), false).unwrap());
        assert!(!model_supports_task(&conn, &embed.id, "writing", None, false).unwrap());
        assert!(!model_supports_task(&conn, &no_tools.id, "coding", None, true).unwrap());
        assert!(!model_supports_task(&conn, &chat.id, "   ", None, false).unwrap());

        assert!(resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &chat.id,
            "  ",
            None,
            false
        )
        .unwrap()
        .is_none());
        repo::settings::set_strict_offline(&conn, true).unwrap();
        assert!(resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &chat.id,
            "writing",
            None,
            false
        )
        .unwrap()
        .is_none());
        repo::settings::set_strict_offline(&conn, false).unwrap();

        conn.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES ('writing', ?1, ?2, 1, 1)",
            rusqlite::params![
                chat.id,
                serde_json::to_string(&vec![
                    chat.id.clone(),
                    "missing-model".to_owned(),
                    backup.id.clone(),
                ])
                .unwrap(),
            ],
        )
        .unwrap();
        let selected = resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &chat.id,
            "writing",
            Some(&cache),
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.model.id, backup.id);

        assert_eq!(
            resolve_target(&conn, &creds, "missing-model").unwrap_err().message,
            "model not found"
        );
        let same = AppError::new(ErrorKind::Invalid, "keep me");
        assert_eq!(not_found_as(same.clone(), "ignored"), same);
        let nf = not_found_as(AppError::not_found("x"), "rewritten");
        assert_eq!(nf.kind, ErrorKind::NotFound);
        assert_eq!(nf.message, "rewritten");
    }

    #[tokio::test]
    async fn gap_stream_reasoning_empty_and_reasoning_progress_branches() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![
            Step::Chunk(StreamChunk::ReasoningDelta(String::new())),
            delta("a"),
            Step::Sleep(PERSIST_INTERVAL + Duration::from_millis(30)),
            Step::Chunk(StreamChunk::ReasoningDelta("thought".into())),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
        ]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "a");
        assert!(events.iter().any(
            |e| matches!(e, ChatEvent::ReasoningDelta { text } if text == "thought")
        ));
        assert!(store.writes.lock().unwrap().iter().any(|w| matches!(
            w,
            Write::Final(c, MessageStatus::Done, _, _) if c == "a"
        )));
    }

    #[tokio::test]
    async fn gap_auth_retry_with_multimodal_images_uses_refreshed_stream_multimodal() {
        struct InitialAuthFail;
        #[async_trait]
        impl ProviderAdapter for InitialAuthFail {
            async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: ChatRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                Err(AppError::new(ErrorKind::Auth, "expired"))
            }
            async fn stream_multimodal(
                &self,
                _req: ChatRequest,
                _message_images: Vec<crate::provider::MessageImages>,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                Err(AppError::new(ErrorKind::Auth, "expired"))
            }
        }
        struct RefreshedMultimodal;
        #[async_trait]
        impl ProviderAdapter for RefreshedMultimodal {
            async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: ChatRequest,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                Err(AppError::internal("expected multimodal"))
            }
            async fn stream_multimodal(
                &self,
                _req: ChatRequest,
                message_images: Vec<crate::provider::MessageImages>,
                _cancel: CancellationToken,
            ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
                assert_eq!(message_images.len(), 1);
                Ok(Box::pin(stream::iter(vec![
                    Ok(StreamChunk::Delta("seen".into())),
                    Ok(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
                ])))
            }
        }
        let store = RecordingStore::default();
        let mut request = req();
        request.messages.push(ChatMessage {
            role: MessageRole::User,
            content: "look".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        });
        let images = vec![crate::provider::MessageImages {
            message_index: 0,
            images: vec![crate::provider::ImagePart {
                mime_type: "image/png".into(),
                base64_data: "iVBORw0KGgo=".into(),
                detail: None,
                asset_id: None,
            }],
        }];
        let outcome = run_stream_with_tools_and_images(
            &store,
            &InitialAuthFail,
            "assistant-auth",
            request,
            images,
            CancellationToken::new(),
            Some(|| {
                std::future::ready(Ok(
                    Box::new(RefreshedMultimodal) as Box<dyn ProviderAdapter>
                ))
            }),
            None,
            |_| {},
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "seen");
    }

    #[tokio::test]
    async fn gap_tool_call_start_filters_ids_and_missing_runtime_contexts() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];
        let long_id = "x".repeat(257);
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: String::new(),
                    name: "test.lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: long_id,
                    name: "test.lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "dup".into(),
                    name: "test.lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "dup".into(),
                    name: "test.lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "call1".into(),
                    name: "test.lookup".into(),
                }),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "call1".into(),
                    name: "test.lookup".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![
                Step::Chunk(StreamChunk::ToolCallStart {
                    id: "call1".into(),
                    name: "test.lookup".into(),
                }),
                delta("done"),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
            ],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        let preparing: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::ToolStatus {
                    call_id, status, ..
                } if *status == ToolCallStatus::Preparing => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(preparing, vec!["dup".to_owned(), "call1".to_owned()]);

        // request.tools empty -> ToolCallStart ignored.
        let adapter_empty = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCallStart {
                id: "c".into(),
                name: "test.lookup".into(),
            }),
            delta("ok"),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
        ]]);
        let outcome = run_stream_with_retry(
            &store,
            &adapter_empty,
            "assistant-empty-tools",
            req(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            |_| {},
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // request.tools non-empty but tool_runtime None -> ToolCallStart ignored.
        let adapter_no_runtime = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCallStart {
                id: "c".into(),
                name: "test.lookup".into(),
            }),
            delta("ok"),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
        ]]);
        let request_with_tools = gap_tool_request(&registry, &enabled);
        let outcome = run_stream_with_retry(
            &store,
            &adapter_no_runtime,
            "assistant-no-runtime",
            request_with_tools,
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            |_| {},
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
    }

    #[tokio::test]
    async fn gap_protocol_errors_for_finish_reason_missing_tools_and_invalid_ids() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];

        // Tool calls with a Stop finish reason are rejected and the announced call is finalized.
        let adapter = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCallStart {
                id: "c1".into(),
                name: "test.lookup".into(),
            }),
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: "c1".into(),
                name: "test.lookup".into(),
                arguments: "{}".into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop)),
        ]]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("without a complete tool-call finish reason"));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { call_id, status: ToolCallStatus::Failed, summary, .. }
                if call_id == "c1" && summary.contains("未完整结束")
        )));

        // Tool call when request.tools is empty -> hard protocol error.
        let adapter = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: "c2".into(),
                name: "test.lookup".into(),
                arguments: "{}".into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
        ]]);
        let outcome = run_stream_with_retry(
            &store,
            &adapter,
            "assistant-no-tools",
            req(),
            CancellationToken::new(),
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            |_| {},
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("not enabled"));

        // Invalid tool-call id (empty and oversized) -> protocol error.
        for bad_id in [String::new(), "z".repeat(257)] {
            let adapter = ScriptedAdapter::new(vec![vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: bad_id,
                    name: "test.lookup".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ]]);
            let request = gap_tool_request(&registry, &enabled);
            let runtime =
                gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
            let (outcome, _) = gap_run_tools(
                &store,
                &adapter,
                "assistant-gap",
                request,
                CancellationToken::new(),
                runtime,
                |_, _, _| None,
            )
            .await;
            assert_eq!(outcome.status, MessageStatus::Error);
            assert!(outcome
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("invalid tool-call id"));
        }

        // Empty arguments string is normalized to {} and executes.
        let registry2 = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        let calls = tool.execute_calls.clone();
        tool.precheck_failures = Arc::new(AtomicUsize::new(0));
        registry2.register(Arc::new(tool)).unwrap();
        let enabled2 = vec!["test.lookup".to_owned()];
        let adapter = ScriptedAdapter::new(gap_call_script("c-empty", "test.lookup", ""));
        let request = gap_tool_request(&registry2, &enabled2);
        let runtime = gap_runtime(registry2.clone(), enabled2.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gap_unknown_tool_reasoning_oversized_args_and_repeat_circuits() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ReasoningDelta("thinking".into())),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "u1".into(),
                    name: "missing.tool".into(),
                    arguments: "{".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        let requests = adapter.seen.lock().unwrap();
        assert!(requests[1]
            .messages
            .iter()
            .any(|m| m.role == MessageRole::Tool && m.content.contains("not available")));

        // Repeated identical unknown tool calls hit the identical-retry circuit breaker.
        let scripts = (0..4)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("u-{i}"),
                        name: "missing.tool".into(),
                        arguments: "{}".into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(scripts);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("模型多次请求不可用的工具"));
        assert_eq!(adapter.seen.lock().unwrap().len(), 4);

        // Consecutive distinct unknown tool failures hit the validation-failure circuit breaker.
        let scripts = (0..5)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("d-{i}"),
                        name: format!("missing.tool{i}"),
                        arguments: "{}".into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(scripts);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("连续多次工具调用未通过检查"));
        assert_eq!(adapter.seen.lock().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn gap_oversized_artifact_and_unknown_arguments_are_rejected_without_execution() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "artifact.create",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        let calls = tool.execute_calls.clone();
        tool.precheck_failures = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["artifact.create".to_owned()];
        let huge = json!({"content": "x".repeat(70_000)}).to_string();
        let adapter = ScriptedAdapter::new(gap_call_script("c-big", "artifact.create", &huge));
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { summary, .. } if summary.contains("内容太多")
        )));
    }

    #[tokio::test]
    async fn gap_validation_and_precheck_repeat_circuits_and_unfinished_patch() {
        let store = RecordingStore::default();

        // Stateful precheck fails once, then repeated identical rejected input loops.
        let registry = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        tool.precheck_failures = Arc::new(AtomicUsize::new(1));
        let calls = tool.execute_calls.clone();
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];
        let scripts = (0..4)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("r-{i}"),
                        name: "test.lookup".into(),
                        arguments: "{}".into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(scripts);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("同一内容多次未通过检查"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Consecutive precheck failures on a read-only builtin hit the circuit breaker and
        // use read-only failure feedback.
        let registry = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "conversation.search",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        tool.precheck_failures = Arc::new(AtomicUsize::new(100));
        tool.precheck_error = AppError::new(ErrorKind::Invalid, "bad precheck");
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["conversation.search".to_owned()];
        let scripts = (0..5)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("p-{i}"),
                        name: "conversation.search".into(),
                        arguments: format!(r#"{{"query":"q{i}"}}"#),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(scripts);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("连续多次工具调用未通过前置检查"));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { summary, .. } if summary == "bad precheck"
        )));

        // artifact.patch precheck failure marks unfinished edit, blocking final Done.
        let registry = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "artifact.patch",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        tool.precheck_failures = Arc::new(AtomicUsize::new(100));
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["artifact.patch".to_owned()];
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "patch-bad".into(),
                    name: "artifact.patch".into(),
                    arguments: r#"{"artifactId":"a1"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("还没整理好"));
    }

    #[tokio::test]
    async fn gap_special_tool_summaries_and_memory_task_events() {
        let store = RecordingStore::default();

        // Deny policy still allows artifact.guide and uses its reading summary.
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "artifact.guide",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Output(gap_output("guide", "guide")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["artifact.guide".to_owned()];
        let adapter = ScriptedAdapter::new(gap_call_script("g1", "artifact.guide", "{}"));
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Deny);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Running, summary, .. }
                if summary == "正在阅读作品使用指南"
        )));

        // Ask policy: memory.propose and task.plan skip approval and emit their events.
        let registry = Arc::new(ToolRegistry::new());
        let proposal = crate::contract::MemoryProposal {
            id: "mp1".into(),
            conversation_id: "conv-gap".into(),
            message_id: None,
            category: crate::contract::MemoryCategory::Preference,
            proposed_content: "prefers concise output".into(),
            existing_memory_id: None,
            existing_content: None,
            status: crate::contract::MemoryProposalStatus::Pending,
            created_at: 1,
            resolved_at: None,
        };
        let proposal_content =
            json!({"proposal": serde_json::to_value(&proposal).unwrap()}).to_string();
        let task = crate::contract::ConversationTask {
            id: "task-1".into(),
            conversation_id: "conv-gap".into(),
            title: "Plan".into(),
            status: crate::contract::TaskStepStatus::Running,
            request_id: Some("req-gap".into()),
            assistant_message_id: Some("assistant-gap".into()),
            completed_count: 0,
            total_count: 1,
            steps: vec![crate::contract::TaskProgressStep {
                id: "step-1".into(),
                seq: 1,
                title: "Step".into(),
                status: crate::contract::TaskStepStatus::Running,
                detail: None,
                tool_call_id: None,
                side_effect_committed: false,
                revision: 1,
                checkpoint: None,
                attempt: 0,
                output_version_id: None,
                updated_at: 1,
            }],
            created_at: 1,
            updated_at: 1,
        };
        let task_content = json!({"task": serde_json::to_value(&task).unwrap()}).to_string();
        let tool_mem = gap_tool(
            "memory.propose",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Output(gap_output(&proposal_content, "proposal")),
        );
        let tool_task = gap_tool(
            "task.plan",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Output(gap_output(&task_content, "task")),
        );
        registry.register(Arc::new(tool_mem)).unwrap();
        registry.register(Arc::new(tool_task)).unwrap();
        let enabled = vec!["memory.propose".to_owned(), "task.plan".to_owned()];
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "m1".into(),
                    name: "memory.propose".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "t1".into(),
                    name: "task.plan".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Ask);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::MemoryProposalCreated { proposal } if proposal.id == "mp1"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::TaskProgressUpdated { task } if task.id == "task-1"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Running, summary, .. }
                if summary == "正在整理待确认的记忆建议"
        )));
    }

    #[tokio::test]
    async fn gap_artifact_execution_errors_guide_gate_and_unfinished_edit() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "artifact.patch",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Error(AppError::invalid("guide required for patch")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["artifact.patch".to_owned()];
        let adapter = ScriptedAdapter::new(gap_call_script(
            "p1",
            "artifact.patch",
            r#"{"artifactId":"a1"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("还没整理好"));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary.contains("指南")
        )));
    }

    #[tokio::test]
    async fn gap_general_and_mcp_error_feedback_and_result_size_limits() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool_general = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            5,
            GapToolOutcome::Output(gap_output("this content is far too long", "ok")),
        );
        let tool_mcp = gap_tool(
            "mcp.srv.echo",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Error(AppError::new(ErrorKind::Network, "mcp\u{0007}boom")),
        );
        let tool_ro = gap_tool(
            "conversation.search",
            gap_permissive_schema(),
            Duration::from_secs(2),
            5,
            GapToolOutcome::Output(gap_output("this content is far too long", "ok")),
        );
        let tool_error = gap_tool(
            "test.error",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Error(AppError::new(ErrorKind::Network, "network boom")),
        );
        registry.register(Arc::new(tool_general)).unwrap();
        registry.register(Arc::new(tool_mcp)).unwrap();
        registry.register(Arc::new(tool_ro)).unwrap();
        registry.register(Arc::new(tool_error)).unwrap();
        let enabled = vec![
            "test.lookup".to_owned(),
            "test.error".to_owned(),
            "mcp.srv.echo".to_owned(),
            "conversation.search".to_owned(),
        ];
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "g1".into(),
                    name: "test.lookup".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "e1".into(),
                    name: "test.error".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "m1".into(),
                    name: "mcp.srv.echo".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "r1".into(),
                    name: "conversation.search".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        let requests = adapter.seen.lock().unwrap();
        assert!(requests[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("External MCP tool reported an error")
        }));
        assert!(requests[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("Tool failed; do not assume")
        }));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary.contains("返回内容超出大小限制")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary.contains("返回内容超出大小限制，结果不确定")
        )));
    }

    #[tokio::test]
    async fn gap_non_readonly_timeout_and_tool_cancel_after_execute() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let mut slow_tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_millis(10),
            1024,
            GapToolOutcome::SleepThenOutput(
                Duration::from_millis(100),
                gap_output("late", "late"),
            ),
        );
        slow_tool.precheck_failures = Arc::new(AtomicUsize::new(0));
        let mut ro_tool = gap_tool(
            "artifact.read",
            gap_permissive_schema(),
            Duration::from_millis(10),
            1024,
            GapToolOutcome::SleepThenOutput(
                Duration::from_millis(100),
                gap_output("late", "late"),
            ),
        );
        ro_tool.precheck_failures = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(slow_tool)).unwrap();
        registry.register(Arc::new(ro_tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned(), "artifact.read".to_owned()];
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "t1".into(),
                    name: "test.lookup".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "t2".into(),
                    name: "artifact.read".into(),
                    arguments: "{}".into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary == "执行超时，结果不确定"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary == "读取作品超时，请稍后再试"
        )));

        // Tool cancels the token before returning -> loop stops cancelled without post-commit.
        let cancel = CancellationToken::new();
        let registry = Arc::new(ToolRegistry::new());
        let mut tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::CancelThenOutput(cancel.clone(), gap_output("ok", "ok")),
        );
        tool.precheck_failures = Arc::new(AtomicUsize::new(0));
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];
        let adapter = ScriptedAdapter::new(vec![vec![
            Step::Chunk(StreamChunk::ToolCall(ToolCall {
                id: "c1".into(),
                name: "test.lookup".into(),
                arguments: "{}".into(),
            })),
            Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
        ]]);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            cancel,
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert!(events.iter().any(|e| matches!(e, ChatEvent::Done)));
    }

    #[tokio::test]
    async fn gap_max_tool_loop_turns_and_task_finish_event() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["test.lookup".to_owned()];
        let scripts = (0..40)
            .map(|i| {
                vec![
                    Step::Chunk(StreamChunk::ToolCall(ToolCall {
                        id: format!("loop-{i}"),
                        name: "test.lookup".into(),
                        arguments: "{}".into(),
                    })),
                    Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
                ]
            })
            .collect::<Vec<_>>();
        let adapter = ScriptedAdapter::new(scripts);
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Error);
        assert!(outcome
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("轮次已达上限"));
        assert_eq!(adapter.seen.lock().unwrap().len(), 40);

        // Task progress finish event when a matching running task exists in the runtime DB.
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Task finish").unwrap();
        let assistant = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();
        repo::task_progress::create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-gap"),
            Some(&assistant.id),
            "Gap task",
            &["step".into()],
            Some(1),
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "test.lookup",
            gap_permissive_schema(),
            Duration::from_secs(2),
            1024,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry.register(Arc::new(tool)).unwrap();
        let adapter = ScriptedAdapter::new(gap_call_script("c1", "test.lookup", "{}"));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.conversation_id = conv.id.clone();
        runtime.db = Some(db);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            &assistant.id,
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events
            .iter()
            .any(|e| matches!(e, ChatEvent::TaskProgressUpdated { .. })));
    }

    // ------------------------------------------------------------ web tool runtime gap helpers

    enum GapRemoteResult {
        Fail(AppError),
        WaitCancel,
    }

    struct GapRemoteAdapter {
        result: GapRemoteResult,
    }

    #[async_trait]
    impl crate::tools::web_fetch_providers::RemoteFetchAdapter for GapRemoteAdapter {
        fn kind(&self) -> crate::contract::FetchProviderKind {
            crate::contract::FetchProviderKind::Tavily
        }
        fn display_name(&self) -> &str {
            "GapRemote"
        }
        fn endpoint_url(&self) -> &str {
            "https://remote.example/fetch"
        }
        async fn fetch_markdown(
            &self,
            _url: &str,
            _options: &crate::tools::web_fetch_providers::RemoteFetchOptions,
            cancel: CancellationToken,
        ) -> AppResult<crate::tools::web_fetch_providers::RemoteFetchedPage> {
            match &self.result {
                GapRemoteResult::Fail(error) => Err(error.clone()),
                GapRemoteResult::WaitCancel => {
                    cancel.cancelled().await;
                    Err(AppError::new(ErrorKind::Network, "cancelled"))
                }
            }
        }
    }

    struct GapBrowser {
        delay: Duration,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl crate::tools::web_browser::BrowserBackend for GapBrowser {
        async fn load_page(
            &self,
            request: crate::tools::web_browser::BrowserLoadRequest,
            cancel: CancellationToken,
        ) -> AppResult<crate::tools::web_browser::BrowserRenderedPage> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if !self.delay.is_zero() {
                tokio::select! {
                    _ = cancel.cancelled() => return Err(AppError::new(ErrorKind::Network, "cancelled")),
                    _ = tokio::time::sleep(self.delay) => {}
                }
            }
            Ok(crate::tools::web_browser::BrowserRenderedPage {
                requested_url: request.url.clone(),
                final_url: request.url,
                title: "Gap Page".into(),
                html: "<html><head><title>Gap Page</title></head><body><p>This is a sufficiently long rendered page body with plenty of meaningful text for extraction and citation testing in the runtime gap suite.</p></body></html>".into(),
                inner_text: "This is a sufficiently long rendered page body with plenty of meaningful text for extraction and citation testing in the runtime gap suite.".into(),
                search_hits: vec![],
                challenge_detected: None,
                retrieved_at: 1,
            })
        }
    }

    struct GapSlowSearch {
        delay: Duration,
    }

    #[async_trait]
    impl SearchProvider for GapSlowSearch {
        fn id(&self) -> &'static str {
            "gap-slow"
        }
        async fn search(
            &self,
            query: &web_search::SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<crate::contract::WebSearchResult> {
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            Ok(crate::contract::WebSearchResult {
                provider: "gap".into(),
                search_depth: "basic".into(),
                retrieved_at: 0,
                sources: vec![],
                provider_id: None,
                provider_name: None,
                provider_revision: None,
                query: Some(query.query.clone()),
                unsupported_filters: vec![],
            })
        }
    }

    fn gap_fetch_step(
        id: &str,
        display_name: &str,
        cost_tier: crate::contract::FetchCostTier,
        is_local_endpoint: bool,
        executor: crate::tools::web_fetch_pipeline::ResolvedFetchExecutor,
    ) -> crate::tools::web_fetch_pipeline::ResolvedFetchStep {
        crate::tools::web_fetch_pipeline::ResolvedFetchStep {
            id: id.into(),
            target: crate::contract::FetchStepTarget::LocalHttp,
            display_name: display_name.into(),
            source_label: "Gap".into(),
            cost_tier,
            endpoint_display: "https://endpoint.example".into(),
            is_local_endpoint,
            cost_note: "gap cost note".into(),
            adapter_kind: None,
            executor,
        }
    }

    fn gap_pipeline(
        steps: Vec<crate::tools::web_fetch_pipeline::ResolvedFetchStep>,
    ) -> crate::tools::web_fetch_pipeline::ResolvedFetchPipeline {
        crate::tools::web_fetch_pipeline::ResolvedFetchPipeline {
            paid_fallback_policy: crate::contract::FetchPaidFallbackPolicy::AskBeforePaid,
            steps,
        }
    }

    #[tokio::test]
    async fn gap_web_search_isolation_revision_no_pin_and_timeout() {
        let store = RecordingStore::default();
        let registry = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "web.search",
            gap_permissive_schema(),
            Duration::from_secs(2),
            4096,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        let calls = tool.execute_calls.clone();
        registry.register(Arc::new(tool)).unwrap();
        let enabled = vec!["web.search".to_owned()];

        // Query containing attachment excerpt is blocked before any network execution.
        let excerpt = "a very long secret excerpt that should be blocked";
        let adapter = ScriptedAdapter::new(gap_call_script(
            "s1",
            "web.search",
            &json!({"query": format!("please search {excerpt}")}).to_string(),
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.attachment_excerpts = vec![excerpt.into()];
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(adapter.seen.lock().unwrap()[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("安全拦截")
        }));

        // Pinned provider revision changed after approval -> rejected.
        let conn = repo::test_conn();
        let sp = repo::search::create(
            &conn,
            crate::contract::SearchProviderKind::Tavily,
            "Tavily",
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "s2",
            "web.search",
            r#"{"query":"weather"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.db = Some(db);
        runtime.pinned_search = Some((
            PinnedSearchProvider {
                id: sp.id,
                kind: sp.kind,
                name: sp.name,
                revision: sp.revision + 1,
                credential_ref: sp.credential_ref,
            },
            Arc::new(GapSlowSearch {
                delay: Duration::ZERO,
            }),
        ));
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(adapter.seen.lock().unwrap()[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("搜索服务配置已变更")
        }));

        // No pinned provider -> refuse rather than falling back to a default.
        let adapter = ScriptedAdapter::new(gap_call_script(
            "s3",
            "web.search",
            r#"{"query":"weather"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(adapter.seen.lock().unwrap()[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("未绑定搜索服务商")
        }));

        // Search timeout hits the read-only timeout feedback path.
        let registry2 = Arc::new(ToolRegistry::new());
        let tool = gap_tool(
            "web.search",
            gap_permissive_schema(),
            Duration::from_millis(10),
            4096,
            GapToolOutcome::Output(gap_output("ok", "ok")),
        );
        registry2.register(Arc::new(tool)).unwrap();
        let adapter = ScriptedAdapter::new(gap_call_script(
            "s4",
            "web.search",
            r#"{"query":"weather"}"#,
        ));
        let request = gap_tool_request(&registry2, &enabled);
        let mut runtime =
            gap_runtime(registry2.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.pinned_search = Some((
            PinnedSearchProvider {
                id: "sp-timeout".into(),
                kind: crate::contract::SearchProviderKind::Tavily,
                name: "Slow".into(),
                revision: 1,
                credential_ref: "ref".into(),
            },
            Arc::new(GapSlowSearch {
                delay: Duration::from_millis(100),
            }),
        ));
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary == "联网检索超时，请稍后再试"
        )));
    }

    #[tokio::test]
    async fn gap_web_fetch_parse_cursor_pipeline_skip_timeout_and_fallback_paths() {
        let store = RecordingStore::default();
        let enabled = vec!["web.fetch".to_owned()];
        let run_fetch = |_registry: Arc<ToolRegistry>,
                         adapter: ScriptedAdapter,
                         request: ChatRequest,
                         runtime: ToolRunContext| {
            let store = &store;
            async move {
                gap_run_tools(
                    store,
                    &adapter,
                    "assistant-gap",
                    request,
                    CancellationToken::new(),
                    runtime,
                    |_, _, _| None,
                )
                .await
            }
        };
        let make_registry = |timeout: Duration| {
            let registry = Arc::new(ToolRegistry::new());
            let tool = gap_tool(
                "web.fetch",
                gap_permissive_schema(),
                timeout,
                4096,
                GapToolOutcome::Output(gap_output("ok", "ok")),
            );
            registry.register(Arc::new(tool)).unwrap();
            registry
        };

        // Parse error.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script("f1", "web.fetch", "{}"));
        let request = gap_tool_request(&registry, &enabled);
        let runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Cursor pinned to a missing/disabled step.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f2",
            "web.fetch",
            r#"{"url":"https://example.com","cursor":"s:missing|1:0"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(crate::tools::web_fetch_pipeline::ResolvedFetchPipeline::default_local());
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Empty pipeline.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f3",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![]));
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Local browser step skipped when browser disabled -> no nodes.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f4",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![gap_fetch_step(
            "browser",
            "Browser",
            crate::contract::FetchCostTier::FreeLocal,
            true,
            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalBrowser,
        )]));
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Ineligible step skipped due to private target + non-local endpoint.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f5",
            "web.fetch",
            r#"{"url":"http://127.0.0.1/private"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![gap_fetch_step(
            "paid",
            "Paid",
            crate::contract::FetchCostTier::PaidApi,
            false,
            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalHttp,
        )]));
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Skipped note + single non-continuable error -> "后续已跳过" error.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f6",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![
            gap_fetch_step(
                "browser",
                "Browser",
                crate::contract::FetchCostTier::FreeLocal,
                true,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalBrowser,
            ),
            gap_fetch_step(
                "remote",
                "RemoteBadUrl",
                crate::contract::FetchCostTier::FreeLocal,
                false,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                    GapRemoteAdapter {
                        result: GapRemoteResult::Fail(AppError::invalid("URL 格式无效")),
                    },
                )),
            ),
        ]));
        let (outcome, _) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);

        // Two failing remote steps aggregate errors and report fallback running status.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f7",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![
            gap_fetch_step(
                "r1",
                "FirstRemote",
                crate::contract::FetchCostTier::FreeLocal,
                false,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                    GapRemoteAdapter {
                        result: GapRemoteResult::Fail(AppError::new(
                            ErrorKind::Network,
                            "first fail",
                        )),
                    },
                )),
            ),
            gap_fetch_step(
                "r2",
                "SecondRemote",
                crate::contract::FetchCostTier::FreeLocal,
                false,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                    GapRemoteAdapter {
                        result: GapRemoteResult::Fail(AppError::new(
                            ErrorKind::Network,
                            "second fail",
                        )),
                    },
                )),
            ),
        ]));
        let (outcome, events) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Running, summary, .. }
                if summary.contains("上一步失败，正在使用 SecondRemote 重试")
        )));

        // Local HTTP timeout produces a timeout error through the pipeline.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_millis(200)).await;
                drop(stream);
            }
        });
        let registry = make_registry(Duration::from_millis(30));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f8",
            "web.fetch",
            &json!({"url": format!("http://{addr}/slow")}).to_string(),
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![gap_fetch_step(
            "local",
            "LocalHttp",
            crate::contract::FetchCostTier::FreeLocal,
            true,
            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::LocalHttp,
        )]));
        let (outcome, events) = run_fetch(registry, adapter, request, runtime).await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary == "网页抓取网络异常，请稍后再试"
        )));
        server.abort();

        // Fallback approval cancelled after first step failure.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f9",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Ask);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![
            gap_fetch_step(
                "r1",
                "FirstRemote",
                crate::contract::FetchCostTier::FreeLocal,
                false,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                    GapRemoteAdapter {
                        result: GapRemoteResult::Fail(AppError::new(
                            ErrorKind::Network,
                            "first fail",
                        )),
                    },
                )),
            ),
            gap_fetch_step(
                "r2",
                "PaidFallback",
                crate::contract::FetchCostTier::PaidApi,
                false,
                crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                    GapRemoteAdapter {
                        result: GapRemoteResult::Fail(AppError::new(
                            ErrorKind::Network,
                            "never reached",
                        )),
                    },
                )),
            ),
        ]));
        let cancel = CancellationToken::new();
        let mut prompts = 0usize;
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            cancel.clone(),
            runtime,
            |_, _, cancel| {
                prompts += 1;
                if prompts == 1 {
                    Some(ToolApprovalDecision::AllowOnce)
                } else {
                    cancel.cancel();
                    None
                }
            },
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Cancelled, summary, .. }
                if summary == "等待回退授权期间已取消"
        )));

        // Cancellation while a fetch step is executing reports uncertain cancellation.
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "f10",
            "web.fetch",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.fetch_pipeline = Some(gap_pipeline(vec![gap_fetch_step(
            "wait",
            "WaitRemote",
            crate::contract::FetchCostTier::FreeLocal,
            false,
            crate::tools::web_fetch_pipeline::ResolvedFetchExecutor::Remote(Arc::new(
                GapRemoteAdapter {
                    result: GapRemoteResult::WaitCancel,
                },
            )),
        )]));
        let cancel = CancellationToken::new();
        let canceller = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            canceller.cancel();
        });
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            cancel,
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Cancelled, summary, .. }
                if summary == "执行期间已取消，结果不确定"
        )));
    }

    #[tokio::test]
    async fn gap_web_browse_success_sources_errors_isolation_and_timeout() {
        let store = RecordingStore::default();
        let enabled = vec!["web.browse".to_owned()];
        let make_registry = |timeout: Duration| {
            let registry = Arc::new(ToolRegistry::new());
            let tool = gap_tool(
                "web.browse",
                gap_permissive_schema(),
                timeout,
                4096,
                GapToolOutcome::Output(gap_output("ok", "ok")),
            );
            registry.register(Arc::new(tool)).unwrap();
            registry
        };

        // URL-mode success persists fetched sources and prefixes the response.
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Browse").unwrap();
        let assistant = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = make_registry(Duration::from_secs(2));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "b1",
            "web.browse",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let browser_calls = Arc::new(AtomicUsize::new(0));
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.browser = Some(Arc::new(GapBrowser {
            delay: Duration::ZERO,
            calls: browser_calls.clone(),
        }));
        runtime.db = Some(db);
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            &assistant.id,
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(browser_calls.load(Ordering::SeqCst), 1);
        assert!(events
            .iter()
            .any(|e| matches!(e, ChatEvent::SourcesUpdated { .. })));
        assert!(adapter.seen.lock().unwrap()[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("[来源标记: B1]")
        }));

        // Query isolation error and missing browser backend.
        let registry = make_registry(Duration::from_secs(2));
        let excerpt = "another very long secret excerpt for browsing isolation";
        let adapter = ScriptedAdapter::new(vec![
            vec![
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "b2".into(),
                    name: "web.browse".into(),
                    arguments: json!({"query": format!("browse {excerpt}")}).to_string(),
                })),
                Step::Chunk(StreamChunk::ToolCall(ToolCall {
                    id: "b3".into(),
                    name: "web.browse".into(),
                    arguments: r#"{"url":"https://example.com"}"#.into(),
                })),
                Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::ToolCalls)),
            ],
            vec![delta("done"), Step::Chunk(StreamChunk::TurnComplete(TurnFinishReason::Stop))],
        ]);
        let request = gap_tool_request(&registry, &enabled);
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.attachment_excerpts = vec![excerpt.into()];
        let (outcome, _) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        let requests = adapter.seen.lock().unwrap();
        assert!(requests[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool && m.content.contains("安全拦截")
        }));
        assert!(requests[1].messages.iter().any(|m| {
            m.role == MessageRole::Tool
                && m.content.contains("当前运行环境未启用内部浏览器引擎")
        }));

        // Browser timeout hits read-only timeout branch.
        let registry = make_registry(Duration::from_millis(10));
        let adapter = ScriptedAdapter::new(gap_call_script(
            "b4",
            "web.browse",
            r#"{"url":"https://example.com"}"#,
        ));
        let request = gap_tool_request(&registry, &enabled);
        let browser_calls = Arc::new(AtomicUsize::new(0));
        let mut runtime = gap_runtime(registry.clone(), enabled.clone(), ToolApprovalPolicy::Allow);
        runtime.browser = Some(Arc::new(GapBrowser {
            delay: Duration::from_millis(100),
            calls: browser_calls,
        }));
        let (outcome, events) = gap_run_tools(
            &store,
            &adapter,
            "assistant-gap",
            request,
            CancellationToken::new(),
            runtime,
            |_, _, _| None,
        )
        .await;
        assert_eq!(outcome.status, MessageStatus::Done);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ToolStatus { status: ToolCallStatus::Failed, summary, .. }
                if summary == "内部浏览器读取超时，请稍后再试"
        )));
    }

    #[test]
    fn gap_inject_edit_target_non_object_and_stored_edit_early_returns() {
        let target = edit_target_fixture();
        let mut args = json!("not-an-object");
        inject_edit_target(&mut args, "artifact.update", Some(&target));
        assert_eq!(args, json!("not-an-object"));

        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-edit-missing-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "Missing artifact").unwrap();
        let tools = vec!["artifact.read".to_owned()];
        let missing_ref = crate::contract::ArtifactEditTargetRef {
            conversation_id: conv.id.clone(),
            artifact_id: "missing-artifact".into(),
            version_id: "v1".into(),
            artifact_title: "Missing".into(),
            artifact_type: crate::contract::ArtifactType::Markdown,
            target: target.target.clone(),
            original_hash: "h".into(),
            original_fragment: "f".into(),
        };
        let err = resolve_edit_target_note(&conn, &dir, &conv.id, &missing_ref, &tools).unwrap_err();
        assert!(err.message.contains("不存在"));

        let user = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        assert!(resolve_stored_edit_target_note(&conn, &dir, &user.id, &tools)
            .unwrap()
            .is_none());
        let done = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "ok",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        assert!(resolve_stored_edit_target_note(&conn, &dir, &done.id, &tools)
            .unwrap()
            .is_none());

        let conv2 = repo::conversation::create(&conn, "No user").unwrap();
        let orphan = repo::message::insert(
            &conn,
            &conv2.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Error,
            Some("m"),
        )
        .unwrap();
        assert!(resolve_stored_edit_target_note(&conn, &dir, &orphan.id, &tools)
            .unwrap()
            .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod f06 {
    use super::*;
    use crate::contract::{CredentialStore, NewProvider, Protocol};
    use crate::repo::test_conn;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub(super) struct MemCreds(Mutex<HashMap<String, String>>);
    impl CredentialStore for MemCreds {
        fn get(&self, key: &str) -> AppResult<Option<String>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> AppResult<()> {
            self.0.lock().unwrap().insert(key.to_owned(), value.to_owned());
            Ok(())
        }
        fn delete(&self, key: &str) -> AppResult<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn gap_strict_offline_blocks_resolve_target_and_records_sanitized_outbound_audit() {
        let conn = test_conn();
        let creds = MemCreds::default();
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OfflineCheck".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&prov.id, "sk-test-never-log").unwrap();
        let model = repo::model::add(&conn, &prov.id, "gpt-test", "GPT Test").unwrap();

        // 严格离线审计表须存在
        let audit_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='outbound_audit_logs')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            audit_exists,
            "RF06 gap: 缺少 outbound_audit_logs 表（记录时间/目的地主机/类别/字节数/结果，严禁正文与凭据）"
        );

        // 启用严格离线后 resolve_target 须阻止远端调用
        repo::settings::set(&conn, "privacy.strict_offline", "true").unwrap();
        let res = resolve_target(&conn, &creds, &model.id);
        assert!(
            res.is_err(),
            "RF06 gap: 严格离线开启后 resolve_target 仍放行远端模型请求，应明确拒绝"
        );
        // 校验审计记录仅存主机与元数据，不包含密钥/路径/正文
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].destination, "api.example.invalid");
        assert_eq!(logs[0].category, "model");
        assert_eq!(logs[0].outcome, "blocked_offline");
        assert_eq!(logs[0].bytes, 0);
        let serialized = serde_json::to_string(&logs[0]).unwrap();
        assert!(!serialized.contains("sk-test-never-log"));
        assert!(!serialized.contains("/v1"));
    }

    #[tokio::test]
    async fn f06_strict_offline_blocks_oauth_refresh_with_zero_http_hits() {
        use axum::{routing::post, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let app = Router::new().route(
            "/oauth/token",
            post(move || {
                let h = hits_clone.clone();
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    r#"{"access_token":"new-tok","expires_in":3600}"#
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let conn = test_conn();
        let creds = Arc::new(MemCreds::default());
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "CodexOffline".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: format!("http://{addr}/v1"),
                preset_id: None,
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        repo::provider::set_account_meta(
            &conn,
            &prov.id,
            Some(&crate::contract::AccountMeta {
                email: Some("test@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: Some("acct-1".into()),
                expires_at: Some(1), // already expired -> would refresh if allowed
            }),
        )
        .unwrap();
        creds
            .set(&crate::auth::codex::codex_refresh_key(&prov.id), "rt-secret")
            .unwrap();
        repo::settings::set_strict_offline(&conn, true).unwrap();
        struct ResetStrictOffline;
        impl Drop for ResetStrictOffline {
            fn drop(&mut self) {
                crate::runtime::set_strict_offline_active(false);
            }
        }
        let _guard = ResetStrictOffline;

        let state = crate::AppState::new(conn, creds);
        let cfg = crate::auth::codex::CodexOAuthConfig {
            token_url: format!("http://{addr}/oauth/token"),
            ..crate::auth::codex::CodexOAuthConfig::default()
        };
        let res = crate::auth::codex::ensure_valid_codex_token(&state, &cfg, &prov.id, true).await;
        server.abort();
        assert!(
            res.is_err(),
            "Q02-01 RED: 严格离线模式必须拦截 Codex OAuth 刷新，不得发网"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "Q02-01 RED: 严格离线模式下 OAuth 刷新端点必须零命中"
        );
    }

    #[test]
    fn f06_strict_offline_strips_network_and_mcp_tools_from_effective_tools() {
        let conn = test_conn();
        let creds = MemCreds::default();
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "ToolsOffline".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &prov.id, "gpt-4o", "GPT-4o").unwrap();
        let sp = repo::search::create(
            &conn,
            crate::contract::SearchProviderKind::Tavily,
            "Tavily",
        )
        .unwrap();
        creds.set(&sp.credential_ref, "tvly-secret").unwrap();
        repo::settings::set(&conn, "web.search.mode", "model").unwrap();
        repo::settings::set(&conn, "web.search.default_provider_id", &sp.id).unwrap();
        repo::settings::set_strict_offline(&conn, true).unwrap();
        struct ResetStrictOffline;
        impl Drop for ResetStrictOffline {
            fn drop(&mut self) {
                crate::runtime::set_strict_offline_active(false);
            }
        }
        let _guard = ResetStrictOffline;

        let reg = crate::tools::ToolRegistry::new();
        crate::tools::web_search::register_unpinned(&reg).unwrap();
        crate::tools::web_fetch::register(&reg).unwrap();
        crate::tools::web_browser::register_unpinned(&reg).unwrap();

        let avail = resolve_effective_tools_with_options(
            &conn,
            &creds,
            None,
            &reg,
            None,
            &model.id,
            None,
            Some(true),
            Some(ToolApprovalPolicy::Allow),
        )
        .unwrap();

        assert!(
            !avail.effective_tools.iter().any(|t| t == "web.search" || t == "web.fetch" || t == "web.browse" || t.starts_with("mcp.")),
            "Q02-01 RED: 严格离线模式下 resolve_effective_tools_with_options 不得暴露任何联网或 MCP 工具，实得：{:?}",
            avail.effective_tools
        );
        assert!(
            avail.blockers.iter().any(|b| b.code == "strict_offline"),
            "Q02-01 RED: 严格离线模式应返回 strict_offline blocker"
        );
    }

    #[tokio::test]
    async fn f06_q02r2_01_strict_offline_blocks_fetch_reused_cancels_codex_and_disables_http_redirects() {
        use axum::{http::StatusCode, routing::get, Router};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        struct OfflineGuard;
        impl Drop for OfflineGuard {
            fn drop(&mut self) {
                set_strict_offline_active(false);
            }
        }
        let _guard = OfflineGuard;

        // 1. AppState.http MUST NOT follow HTTP 302 redirects
        let target_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = target_hits.clone();
        let app = Router::new()
            .route(
                "/redir",
                get(|| async {
                    (StatusCode::FOUND, [("location", "/final")], "")
                }),
            )
            .route(
                "/final",
                get(move || {
                    let h = hits_clone.clone();
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        "should-not-follow"
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let conn = test_conn();
        let creds = Arc::new(MemCreds::default());
        let state = crate::AppState::new(conn, creds.clone());
        let resp = state
            .http
            .get(format!("http://{addr}/redir"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FOUND, "AppState.http 不得自动跟随 302 重定向");
        assert_eq!(target_hits.load(Ordering::SeqCst), 0);
        server.abort();

        // 2. Online audit helper writes sanitized host + real byte count + allowed outcome
        record_outbound_audit_db(
            state.db.as_ref(),
            "https://api.example.com/v1/chat?secret=sk-leak",
            "model",
            4321,
            "allowed",
            Some("conv-1"),
            Some("req-1"),
        );
        let logs = {
            let conn = state.db.lock().unwrap();
            repo::settings::list_outbound_audit(&conn, Some(10)).unwrap()
        };
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].destination, "api.example.com");
        assert_eq!(logs[0].bytes, 4321);
        assert_eq!(logs[0].outcome, "allowed");

        // 3. Switching to strict offline cancels pending codex_logins token & inflight_searches
        let login_cancel = tokio_util::sync::CancellationToken::new();
        {
            let mut logins = state.codex_logins.lock().unwrap();
            logins.insert(
                "login-1".into(),
                crate::auth::codex::PendingLogin {
                    login_id: "login-1".into(),
                    provider_id: None,
                    state_param: "st".into(),
                    code_verifier: "cv".into(),
                    redirect_uri: "http://localhost:1455/auth/callback".into(),
                    config: crate::auth::codex::CodexOAuthConfig::default(),
                    status: crate::contract::CodexAuthState::Pending,
                    provider: None,
                    error: None,
                    cancel: login_cancel.clone(),
                },
            );
        }
        {
            let conn = state.db.lock().unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        crate::commands::settings::apply_strict_offline_runtime(&state, true).await;
        assert!(login_cancel.is_cancelled(), "切换严格离线必须取消待决 OAuth loopback 监听器");
        assert!(state.codex_logins.lock().unwrap().is_empty());

        // 4. fetch_reused_test_inner MUST be blocked under strict offline
        let search_rec = {
            let conn = state.db.lock().unwrap();
            let rec = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "T1").unwrap();
            creds.set(&rec.credential_ref, "tvly-key").unwrap();
            rec
        };
        let err = crate::commands::web_fetch::fetch_reused_test_inner(
            &state,
            crate::contract::FetchStepTarget::ReusedSearchProvider {
                search_provider_id: search_rec.id,
                adapter_kind: crate::contract::FetchProviderKind::Tavily,
            },
        )
        .await
        .expect_err("严格离线必须阻断 fetch_reused_test");
        assert!(err.message.contains("离线"), "实得错误：{:?}", err);
    }
}

#[cfg(test)]
mod b07 {
    use super::*;
    use crate::contract::{Message, MessageRole, MessageStatus, NewProvider, Protocol};
    use crate::repo::test_conn;

    #[test]
    fn b07_redacted_preview_masks_bearer_jwt_api_keys_emails_and_private_keys() {
        let secret_jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0In0.sigXYZ";
        let secret_sk = "sk-proj-abc1234567890secret";
        let secret_ghp = "ghp_1234567890abcdef123456";
        let secret_email = "creator.private@example.com";
        let secret_pem = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\n-----END PRIVATE KEY-----";
        let msg = Message {
            id: "m-b07".into(),
            conversation_id: "ephemeral-1".into(),
            role: MessageRole::User,
            content: format!(
                "Authorization: Bearer {secret_jwt}\nkey={secret_sk} token={secret_ghp}\ncontact: {secret_email}\n{secret_pem}"
            ),
            reasoning_content: None,
            status: MessageStatus::Done,
            model_id: None,
            usage: None,
            error: None,
            tool_calls: Vec::new(),
            blocks: Vec::new(),
            sources: Vec::new(),
            attachments: Vec::new(),
            project_instruction_revision_id: None,
            project_instruction_revision: None,
            favorite: false,
            parent_message_id: None,
            variant_id: None,
            created_at: 1,
        };
        let preview = build_redacted_request_preview("ephemeral-1", "m1", &[msg], true);
        let serialized = serde_json::to_string(&preview.redacted_preview).unwrap();
        assert!(!serialized.contains(secret_jwt), "Q02-03 RED: Bearer JWT 未脱敏！输出：{serialized}");
        assert!(!serialized.contains(secret_sk), "Q02-03 RED: sk- 密钥未脱敏！输出：{serialized}");
        assert!(!serialized.contains(secret_ghp), "Q02-03 RED: ghp_ 令牌未脱敏！输出：{serialized}");
        assert!(!serialized.contains(secret_email), "Q02-03 RED: 邮箱未脱敏！输出：{serialized}");
        assert!(!serialized.contains("MIIEvQIBADAN"), "Q02-03 RED: 私钥块未脱敏！输出：{serialized}");
        assert!(preview.redacted_segments >= 5);
        assert!(preview.ephemeral);

        // Q02R2-02: JSON-quoted "Authorization": "Bearer eyJ..." MUST also be redacted!
        let json_payload = format!(r#"{{"headers": {{"Authorization": "Bearer {secret_jwt}", "X-Api-Key": "{secret_sk}"}}}}"#);
        let (clean_json, redactions) = redact_sensitive_text(&json_payload);
        assert!(!clean_json.contains(secret_jwt), "Q02R2-02 RED: JSON 引号内 Bearer JWT 泄漏！输出：{clean_json}");
        assert!(!clean_json.contains(secret_sk), "Q02R2-02 RED: JSON 引号内 API Key 泄漏！输出：{clean_json}");
        assert!(redactions >= 2);
    }

    #[tokio::test]
    async fn b07_ephemeral_chat_streams_in_memory_and_leaves_zero_db_rows_on_close() {
        use axum::{routing::post, Router};
        use std::sync::Arc;

        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                (
                    [("content-type", "text/event-stream")],
                    "data: {\"choices\":[{\"delta\":{\"content\":\"ephemeral-ok\"}}]}\n\ndata: [DONE]\n\n",
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let conn = test_conn();
        let creds = Arc::new(crate::runtime::f06::MemCreds::default());
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "EphemeralLoop".into(),
                protocol: Protocol::OpenAiChat,
                base_url: format!("http://{addr}/v1"),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&prov.id, "sk-ephemeral-test").unwrap();
        let model = repo::model::add(&conn, &prov.id, "gpt-test", "GPT Test").unwrap();

        let state = crate::AppState::new(conn, creds);
        let conv = crate::commands::workspace_b::ephemeral_session_create(None).unwrap();
        assert!(conv.ephemeral);

        let mut received = String::new();
        let res = crate::commands::chat::execute_ephemeral_turn(
            &state,
            &conv.id,
            &model.id,
            "sensitive-prompt-never-persist",
            None,
            |ev| {
                if let crate::contract::ChatEvent::Delta { text, .. } = ev {
                    received.push_str(&text);
                }
            },
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(received, "ephemeral-ok");
        assert!(!res.assistant_message_id.is_empty());

        // In-memory history has both user and assistant messages
        let mem_msgs = crate::commands::workspace_b::get_ephemeral_messages(&conv.id).unwrap();
        assert_eq!(mem_msgs.len(), 2);

        // SQLite MUST contain ZERO rows for ephemeral session
        {
            let conn = state.db.lock().unwrap();
            let conv_count: i64 = conn.query_row("SELECT COUNT(*) FROM conversations", [], |r| r.get(0)).unwrap();
            let msg_count: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
            let audit_count: i64 = conn.query_row("SELECT COUNT(*) FROM outbound_audit_logs", [], |r| r.get(0)).unwrap();
            assert_eq!(conv_count, 0, "临时会话不得写入 conversations 表");
            assert_eq!(msg_count, 0, "临时会话不得写入 messages 表");
            assert_eq!(audit_count, 0, "临时会话不得写入 outbound_audit_logs 表");
        }

        // Closing wipes memory completely
        assert!(crate::commands::workspace_b::ephemeral_session_close(conv.id.clone()).unwrap());
        assert!(crate::commands::workspace_b::get_ephemeral_messages(&conv.id).is_none());
    }
}

#[cfg(test)]
mod d01 {
    use super::*;
    use crate::contract::{NewProvider, Protocol, TaskRoutingRule};
    use crate::repo::test_conn;

    #[test]
    fn d01_rate_limit_fallback_resolves_only_consented_enabled_model_and_preserves_manual() {
        let conn = test_conn();
        let creds = crate::runtime::f06::MemCreds::default();
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "RouteProv".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&prov.id, "sk-route-test").unwrap();
        let m_primary = repo::model::add(&conn, &prov.id, "gpt-primary", "Primary").unwrap();
        let m_backup = repo::model::add(&conn, &prov.id, "gpt-backup", "Backup").unwrap();
        repo::settings::set(&conn, "model.manual_id", &m_primary.id).unwrap();

        // Without consent, fallback MUST NOT switch
        let rule_no_consent = TaskRoutingRule {
            task_kind: "writing".into(),
            primary_id: Some(m_primary.id.clone()),
            allowed_fallbacks: vec![m_backup.id.clone()],
            consent: false,
            updated_at: 1,
        };
        conn.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES (?1, ?2, ?3, 0, 1)",
            rusqlite::params![
                rule_no_consent.task_kind,
                rule_no_consent.primary_id,
                serde_json::to_string(&rule_no_consent.allowed_fallbacks).unwrap(),
            ],
        )
        .unwrap();
        assert!(
            resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "writing", None, false)
                .unwrap()
                .is_none()
        );

        // With consent, 429 switches to m_backup without modifying model.manual_id
        conn.execute(
            "UPDATE task_routing_rules SET consent = 1 WHERE task_kind = 'writing'",
            [],
        )
        .unwrap();
        let fallback = resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &m_primary.id,
            "writing",
            None,
            false,
        )
        .unwrap()
        .expect("consented fallback target");
        assert_eq!(fallback.model.id, m_backup.id);
        assert_eq!(
            repo::settings::get(&conn, "model.manual_id").unwrap().as_deref(),
            Some(m_primary.id.as_str())
        );
    }

    #[test]
    fn q02r5_d01_fallback_requires_exact_task_kind_capability_enabled_provider_and_credentials() {
        let conn = test_conn();
        let creds = crate::runtime::f06::MemCreds::default();
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Main".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&prov.id, "sk-main").unwrap();
        let m_primary = repo::model::add(&conn, &prov.id, "gpt-primary", "Primary").unwrap();
        let m_writing = repo::model::add(&conn, &prov.id, "gpt-writing", "Writing").unwrap();
        let m_coding = repo::model::add(&conn, &prov.id, "gpt-coding", "Coding").unwrap();
        // OpenAI preset embedding model: resolves to is_chat_model=Unsupported.
        let openai = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&openai.id, "sk-openai").unwrap();
        let m_embed = repo::model::add(&conn, &openai.id, "text-embedding-3-large", "Embedding").unwrap();
        // Disabled provider candidate
        let disabled_prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Disabled".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://disabled.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&disabled_prov.id, "sk-disabled").unwrap();
        conn.execute("UPDATE providers SET enabled = 0 WHERE id = ?1", [&disabled_prov.id]).unwrap();
        let m_disabled = repo::model::add(&conn, &disabled_prov.id, "gpt-disabled", "Disabled").unwrap();
        // Enabled provider with missing credentials
        let nocred_prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "NoCred".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://nocred.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let m_nocred = repo::model::add(&conn, &nocred_prov.id, "gpt-nocred", "NoCred").unwrap();
        repo::settings::set(&conn, "model.manual_id", &m_primary.id).unwrap();

        // Two task kinds with same primary but different allowed fallbacks; exact kind must win.
        conn.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES ('writing', ?1, ?2, 1, 1), ('coding', ?1, ?3, 1, 1)",
            rusqlite::params![
                m_primary.id,
                serde_json::to_string(&vec![m_writing.id.clone(), m_embed.id.clone(), m_disabled.id.clone(), m_nocred.id.clone()]).unwrap(),
                serde_json::to_string(&vec![m_coding.id.clone()]).unwrap(),
            ],
        )
        .unwrap();
        let writing = resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &m_primary.id,
            "writing",
            None,
            false,
        )
        .unwrap()
        .expect("writing fallback");
        assert_eq!(writing.model.id, m_writing.id, "must pick first compatible enabled+credentialed fallback");

        let coding = resolve_rate_limit_fallback_target(
            &conn,
            &creds,
            &m_primary.id,
            "coding",
            None,
            false,
        )
        .unwrap()
        .expect("coding fallback");
        assert_eq!(coding.model.id, m_coding.id, "must select exact task_kind rule, not first primary_id match");

        // Unknown task kind must not reuse any primary matching rule.
        assert!(resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "analysis", None, false)
            .unwrap()
            .is_none());

        // Only incompatible/disabled/missing-credential candidates -> no fallback.
        conn.execute(
            "UPDATE task_routing_rules SET allowed_fallbacks_json = ?1 WHERE task_kind = 'writing'",
            [serde_json::to_string(&vec![m_embed.id.clone()]).unwrap()],
        )
        .unwrap();
        assert!(resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "writing", None, false)
            .unwrap()
            .is_none(), "embedding model must be rejected as incompatible");
        conn.execute(
            "UPDATE task_routing_rules SET allowed_fallbacks_json = ?1 WHERE task_kind = 'writing'",
            [serde_json::to_string(&vec![m_disabled.id.clone()]).unwrap()],
        )
        .unwrap();
        assert!(resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "writing", None, false)
            .unwrap()
            .is_none(), "disabled provider must be rejected");
        conn.execute(
            "UPDATE task_routing_rules SET allowed_fallbacks_json = ?1 WHERE task_kind = 'writing'",
            [serde_json::to_string(&vec![m_nocred.id.clone()]).unwrap()],
        )
        .unwrap();
        assert!(resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "writing", None, false)
            .unwrap()
            .is_none(), "missing credentials must be rejected");

        // Rule with primary_id NULL consent must never hijack.
        conn.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES ('analysis', NULL, ?1, 1, 1)",
            [serde_json::to_string(&vec![m_writing.id.clone()]).unwrap()],
        )
        .unwrap();
        assert!(resolve_rate_limit_fallback_target(&conn, &creds, &m_primary.id, "analysis", None, false)
            .unwrap()
            .is_none());

        // Global manual model selection is untouched.
        assert_eq!(
            repo::settings::get(&conn, "model.manual_id").unwrap().as_deref(),
            Some(m_primary.id.as_str())
        );
    }

    #[test]
    fn b02_and_b06_runtime_begin_send_filters_branches_excludes_items_injects_summary_and_blocks_overbudget_pins() {
        let conn = test_conn();
        let creds = crate::runtime::f06::MemCreds::default();
        let prov = repo::provider::create(
            &conn,
            &NewProvider {
                name: "CtxProv".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.example.invalid/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&prov.id, "sk-ctx-test").unwrap();
        let model = repo::model::add(&conn, &prov.id, "gpt-ctx", "Ctx").unwrap();
        let conv = repo::conversation::create(&conn, "ctx-branch-conv").unwrap();
        let u1 = repo::message::insert(&conn, &conv.id, MessageRole::User, "问题1", MessageStatus::Done, None).unwrap();
        let a_excluded = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "被排除的敏感旧答复", MessageStatus::Done, Some(&model.id)).unwrap();
        // Add two sibling variants under u1
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, model_id, parent_message_id, variant_id, created_at)
             VALUES ('m-v1', ?1, 'assistant', '分支回复A', 'done', ?2, ?3, 'var-a', 100)",
            rusqlite::params![&conv.id, &model.id, &u1.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, model_id, parent_message_id, variant_id, created_at)
             VALUES ('m-v2', ?1, 'assistant', '分支回复B', 'done', ?2, ?3, 'var-b', 200)",
            rusqlite::params![&conv.id, &model.id, &u1.id],
        ).unwrap();
        repo::settings::set(&conn, &format!("branch.active.{}.{}", conv.id, u1.id), "var-a").unwrap();

        // Exclude a_excluded & add editable context summary
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES ('ci-1', ?1, ?2, 'message', 1, 1, 50, 1)",
            rusqlite::params![&conv.id, &a_excluded.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO context_summaries (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, 2, '用户偏好极简排版', NULL, 1)",
            [&conv.id],
        ).unwrap();

        let target = resolve_target(&conn, &creds, &model.id).unwrap();
        let prepared = begin_send_with_notes_and_clock(
            &conn,
            &conv.id,
            &target,
            "继续提问",
            None,
            None,
            &[],
            None,
            None,
            &crate::clock::SystemClock,
        )
        .unwrap();
        let joined_msgs: String = prepared
            .request
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined_msgs.contains("分支回复A"), "B02: 续聊须沿选中分支 var-a 装配");
        assert!(!joined_msgs.contains("分支回复B"), "B02: 未选中兄弟分支 var-b 不得进入上下文");
        assert!(!joined_msgs.contains("被排除的敏感旧答复"), "B06: 排除项不得进入请求");
        assert!(
            prepared.request.system.as_deref().unwrap_or("").contains("用户偏好极简排版"),
            "B06: 已确认上下文摘要须注入请求系统说明"
        );

        // Now add a pinned item exceeding context budget -> begin_send MUST block!
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES ('ci-huge', ?1, 'huge-pin', 'message', 1, 0, 9999999, 2)",
            [&conv.id],
        ).unwrap();
        let blocked = begin_send_with_notes_and_clock(
            &conn,
            &conv.id,
            &target,
            "超限应被阻断",
            None,
            None,
            &[],
            None,
            None,
            &crate::clock::SystemClock,
        );
        assert!(blocked.is_err(), "B06: 固定项单独超预算时必须阻止发送");
    }
}

#[cfg(test)]
mod d02 {
    use crate::repo::test_conn;

    #[test]
    fn gap_parallel_compare_runs_and_atomic_budget_reservation_table() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='parallel_compare_runs')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RD02 gap: 缺少 parallel_compare_runs 表以支持多模型并行比较、综合与原子预算预留释放"
        );
    }
}

#[cfg(test)]
mod web_redirect_approval_tests {
    use super::*;
    use crate::tools::web_fetch_pipeline::should_continue_pipeline_fallback;

    fn test_runtime(policy: ToolApprovalPolicy) -> ToolRunContext {
        ToolRunContext {
            request_id: "req-redirect".into(),
            conversation_id: "conv-redirect".into(),
            enabled_tools: vec!["web.fetch".into()],
            context_budget_tokens: 8_000,
            registry: Arc::new(ToolRegistry::new()),
            approvals: Arc::new(ToolApprovalManager::new()),
            approval_policy: policy,
            pinned_search: None,
            browser: None,
            fetch_pipeline: None,
            db: None,
            attachment_excerpts: vec![],
        }
    }

    fn test_context() -> ToolContext {
        ToolContext {
            conversation_id: "conv-redirect".into(),
            assistant_message_id: "msg-redirect".into(),
            request_id: "req-redirect".into(),
            call_id: "call-redirect".into(),
        }
    }

    fn test_descriptor() -> ToolDescriptor {
        ToolDescriptor {
            name: "web.fetch".into(),
            description: "读取指定网页正文".into(),
            input_schema: serde_json::json!({ "type": "object" }),
            permission: "network.fetch".into(),
            target: "https://a.example/1".into(),
            outbound_fields: vec!["url".into()],
            result_destination: "model".into(),
            timeout: Duration::from_secs(5),
            max_result_bytes: 32 * 1024,
        }
    }

    #[tokio::test]
    async fn execute_with_web_redirect_approval_covers_policies_pause_and_cancel() {
        let context = test_context();
        let descriptor = test_descriptor();

        // 1. Allow policy auto-approves cross-origin redirect without emitting approval request.
        let allow_rt = test_runtime(ToolApprovalPolicy::Allow);
        let mut events = Vec::new();
        let mut emit = |ev: ChatEvent| events.push(ev);
        let res = execute_with_web_redirect_approval(
            &allow_rt,
            &context,
            &descriptor,
            Duration::from_secs(2),
            &CancellationToken::new(),
            &mut emit,
            |guard| async move {
                guard("https://a.example/1".into(), "https://b.example/2".into()).await?;
                Ok("ok-allow")
            },
        )
        .await;
        assert_eq!(res.unwrap().unwrap().unwrap(), "ok-allow");
        assert!(events.is_empty());

        // 2. Deny policy rejects with ErrorKind::Invalid so pipeline fallback is blocked.
        let deny_rt = test_runtime(ToolApprovalPolicy::Deny);
        let cancel = CancellationToken::new();
        let mut events = Vec::new();
        let mut emit = |ev: ChatEvent| events.push(ev);
        let err = execute_with_web_redirect_approval(
            &deny_rt,
            &context,
            &descriptor,
            Duration::from_secs(2),
            &cancel,
            &mut emit,
            |guard| async move {
                guard("https://a.example/1".into(), "https://b.example/2".into()).await?;
                Ok("unreachable")
            },
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("https://b.example"));
        assert!(!should_continue_pipeline_fallback(&err, &cancel));

        // 3. Ask policy pauses step_timeout while awaiting user approval, then succeeds on AllowOnce.
        let ask_rt = test_runtime(ToolApprovalPolicy::Ask);
        let approvals_allow = Arc::clone(&ask_rt.approvals);
        let (approval_tx, approval_rx) = tokio::sync::oneshot::channel::<String>();
        let mut approval_tx = Some(approval_tx);
        let mut emit = |ev: ChatEvent| {
            if let ChatEvent::ToolApprovalRequired { approval_id, .. } = ev {
                if let Some(tx) = approval_tx.take() {
                    let _ = tx.send(approval_id);
                }
            }
        };
        let resolver = tokio::spawn(async move {
            let approval_id = approval_rx.await.unwrap();
            tokio::time::sleep(Duration::from_millis(80)).await;
            approvals_allow
                .resolve(
                    "req-redirect",
                    "call-redirect",
                    &approval_id,
                    ToolApprovalDecision::AllowOnce,
                )
                .unwrap();
        });
        let res = execute_with_web_redirect_approval(
            &ask_rt,
            &context,
            &descriptor,
            Duration::from_millis(40),
            &CancellationToken::new(),
            &mut emit,
            |guard| async move {
                guard("https://a.example/1".into(), "https://b.example/2".into()).await?;
                Ok("ok-ask-allow")
            },
        )
        .await;
        resolver.await.unwrap();
        assert_eq!(res.unwrap().unwrap().unwrap(), "ok-ask-allow");

        // 4. Ask policy returns ErrorKind::Invalid on Deny and blocks pipeline fallback.
        let ask_deny_rt = test_runtime(ToolApprovalPolicy::Ask);
        let approvals_deny = Arc::clone(&ask_deny_rt.approvals);
        let (approval_tx, approval_rx) = tokio::sync::oneshot::channel::<String>();
        let mut approval_tx = Some(approval_tx);
        let mut emit = |ev: ChatEvent| {
            if let ChatEvent::ToolApprovalRequired { approval_id, .. } = ev {
                if let Some(tx) = approval_tx.take() {
                    let _ = tx.send(approval_id);
                }
            }
        };
        let resolver = tokio::spawn(async move {
            let approval_id = approval_rx.await.unwrap();
            approvals_deny
                .resolve(
                    "req-redirect",
                    "call-redirect",
                    &approval_id,
                    ToolApprovalDecision::Deny,
                )
                .unwrap();
        });
        let cancel = CancellationToken::new();
        let err = execute_with_web_redirect_approval(
            &ask_deny_rt,
            &context,
            &descriptor,
            Duration::from_secs(2),
            &cancel,
            &mut emit,
            |guard| async move {
                guard("https://a.example/1".into(), "https://c.example/3".into()).await?;
                Ok("unreachable")
            },
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
        resolver.await.unwrap();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("https://c.example"));
        assert!(!should_continue_pipeline_fallback(&err, &cancel));

        // 5. Cancellation while awaiting approval returns None promptly.
        let cancel_rt = test_runtime(ToolApprovalPolicy::Ask);
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let mut emit = |ev: ChatEvent| {
            if let ChatEvent::ToolApprovalRequired { .. } = ev {
                cancel_clone.cancel();
            }
        };
        let res = execute_with_web_redirect_approval(
            &cancel_rt,
            &context,
            &descriptor,
            Duration::from_secs(2),
            &cancel,
            &mut emit,
            |guard| async move {
                guard("https://a.example/1".into(), "https://d.example/4".into()).await?;
                Ok("unreachable")
            },
        )
        .await;
        assert!(res.is_none());

        // 6. Step timeout without pending approval returns Some(Err(())).
        let timeout_rt = test_runtime(ToolApprovalPolicy::Allow);
        let mut emit = |_ev: ChatEvent| {};
        let res: Option<AppResult<&str>> = execute_with_web_redirect_approval(
            &timeout_rt,
            &context,
            &descriptor,
            Duration::from_millis(25),
            &CancellationToken::new(),
            &mut emit,
            |_guard| async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Ok("late")
            },
        )
        .await
        .map(|r| r.unwrap_or_else(|()| Err(AppError::new(ErrorKind::Network, "timeout"))));
        assert!(res.unwrap().is_err());
    }
}
