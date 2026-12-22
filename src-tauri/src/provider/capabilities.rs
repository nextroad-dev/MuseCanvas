//! Unified Model Capability Resolver.
//!
//! Separates four independent concerns:
//! 1. Model identity (wire ID preserved; normalized ID used only for strict rule matching)
//! 2. Channel / endpoint identity (official API vs Codex OAuth vs custom/gateway)
//! 3. Protocol adapter capability (what the wire adapter can serialize and parse)
//! 4. Capability source (official rule, provider metadata, third-party catalog,
//!    protocol default, or unknown)
//!
//! A preset label or model-list response is never treated as proof of tool calling.
//! Custom/gateway endpoints never inherit official rules merely by matching a model name.

use crate::contract::{
    AppError, AppResult, AuthMode, CapabilityDetail, CapabilitySource, CapabilityState,
    ModelCapabilities, ModelCapabilityDetails, ModelSyncSource, ModelSyncStatus, Protocol,
    ProviderRecord, RemoteModel, ThinkingOption, ThinkingSetting,
};
use crate::repo;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::sync::Mutex;

pub const RULE_VERSION: &str = "2026-12-19.2";
const CHECKED_AT: &str = "2026-12-19";
/// Metadata older than 7 days is still displayed but flagged as stale.
pub const METADATA_STALE_AFTER_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Validated remote metadata snapshot isolated by provider, endpoint, protocol, auth mode,
/// account identity, and raw wire model ID. Never stores secrets or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedModelMetadata {
    pub remote_model_id: String,
    pub display_name: Option<String>,
    pub context_tokens: Option<u32>,
    pub max_input_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub reasoning_levels: Vec<String>,
    pub is_chat_model: Option<bool>,
    pub source: String,
    pub rule_version: String,
    pub fetched_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MetaScopeKey {
    provider_id: String,
    endpoint: String,
    protocol: String,
    auth_mode: String,
    account_id: String,
}

fn scope_key(provider: &ProviderRecord) -> MetaScopeKey {
    let account_id = if provider.auth_mode == AuthMode::CodexOAuth {
        provider
            .account_meta
            .as_ref()
            .and_then(|m| m.account_id.as_deref())
            .map(str::trim)
            .unwrap_or("")
            .to_owned()
    } else {
        String::new()
    };
    MetaScopeKey {
        provider_id: provider.id.clone(),
        endpoint: normalize_base_url(&provider.base_url),
        protocol: provider.protocol.as_str().to_owned(),
        auth_mode: provider.auth_mode.as_str().to_owned(),
        account_id,
    }
}

fn uses_session_only_cache(provider: &ProviderRecord) -> bool {
    provider.auth_mode == AuthMode::CodexOAuth
        && provider
            .account_meta
            .as_ref()
            .and_then(|m| m.account_id.as_deref())
            .is_none_or(|s| s.trim().is_empty())
}

/// Process-local fallback cache for Codex sessions lacking a stable `account_id`.
#[derive(Default)]
pub struct ModelMetaCache {
    entries: Mutex<HashMap<(MetaScopeKey, String), CachedModelMetadata>>,
    sync_states: Mutex<HashMap<MetaScopeKey, ModelSyncStatus>>,
}

impl ModelMetaCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store_scope(
        &self,
        provider: &ProviderRecord,
        models: &[RemoteModel],
        fetched_at: i64,
    ) {
        let scope = scope_key(provider);
        if let Ok(mut map) = self.entries.lock() {
            map.retain(|(k, _), _| k != &scope);
            for m in models {
                map.insert(
                    (scope.clone(), m.remote_id.clone()),
                    CachedModelMetadata {
                        remote_model_id: m.remote_id.clone(),
                        display_name: Some(m.name.clone()),
                        context_tokens: m.context_tokens,
                        max_input_tokens: m.max_input_tokens,
                        max_output_tokens: m.max_output_tokens,
                        reasoning_levels: m.reasoning_levels.clone(),
                        is_chat_model: m.is_chat_model,
                        source: "sessionCache".to_owned(),
                        rule_version: RULE_VERSION.to_owned(),
                        fetched_at,
                    },
                );
            }
        }
        if let Ok(mut syncs) = self.sync_states.lock() {
            syncs.insert(
                scope,
                ModelSyncStatus {
                    last_synced_at: Some(fetched_at),
                    last_attempt_at: Some(fetched_at),
                    source: ModelSyncSource::Remote,
                    stale: false,
                    last_error: None,
                },
            );
        }
    }

    pub fn record_sync_failure(&self, provider: &ProviderRecord, attempt_at: i64, error: &str) {
        let scope = scope_key(provider);
        if let Ok(mut syncs) = self.sync_states.lock() {
            let entry = syncs.entry(scope).or_insert(ModelSyncStatus {
                last_synced_at: None,
                last_attempt_at: Some(attempt_at),
                source: ModelSyncSource::Unknown,
                stale: true,
                last_error: None,
            });
            entry.last_attempt_at = Some(attempt_at);
            entry.last_error = Some(error.chars().take(240).collect());
        }
    }

    pub fn get(&self, provider: &ProviderRecord, remote_model_id: &str) -> Option<CachedModelMetadata> {
        let scope = scope_key(provider);
        self.entries
            .lock()
            .ok()
            .and_then(|map| map.get(&(scope, remote_model_id.to_owned())).cloned())
    }

    pub fn get_sync_status(&self, provider: &ProviderRecord) -> Option<ModelSyncStatus> {
        let scope = scope_key(provider);
        self.sync_states.lock().ok().and_then(|m| m.get(&scope).cloned())
    }

    pub fn clear_provider(&self, provider_id: &str) {
        if let Ok(mut map) = self.entries.lock() {
            map.retain(|(k, _), _| k.provider_id != provider_id);
        }
        if let Ok(mut syncs) = self.sync_states.lock() {
            syncs.retain(|k, _| k.provider_id != provider_id);
        }
    }

    pub fn clear_all(&self) {
        if let Ok(mut map) = self.entries.lock() {
            map.clear();
        }
        if let Ok(mut syncs) = self.sync_states.lock() {
            syncs.clear();
        }
    }
}

/// Persists validated remote model metadata for ALL returned models (including already-added
/// and preseeded models) without touching `models` rows or overwriting user-customized names.
/// Falls back to in-memory `session_cache` when a Codex OAuth session has no stable `account_id`.
pub fn store_remote_metadata(
    conn: &Connection,
    session_cache: &ModelMetaCache,
    provider: &ProviderRecord,
    models: &[RemoteModel],
    fetched_at: i64,
) -> AppResult<ModelSyncStatus> {
    if uses_session_only_cache(provider) {
        session_cache.store_scope(provider, models, fetched_at);
        return Ok(ModelSyncStatus {
            last_synced_at: Some(fetched_at),
            last_attempt_at: Some(fetched_at),
            source: ModelSyncSource::Remote,
            stale: false,
            last_error: None,
        });
    }

    let scope = scope_key(provider);
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM model_capability_cache
         WHERE provider_id = ?1 AND endpoint = ?2 AND protocol = ?3 AND auth_mode = ?4 AND account_id = ?5",
        params![
            scope.provider_id,
            scope.endpoint,
            scope.protocol,
            scope.auth_mode,
            scope.account_id
        ],
    )?;
    for m in models {
        let reasoning_json = serde_json::to_string(&m.reasoning_levels)?;
        let is_chat = m.is_chat_model.map(|b| if b { 1i64 } else { 0i64 });
        tx.execute(
            "INSERT INTO model_capability_cache (
                provider_id, endpoint, protocol, auth_mode, account_id, remote_model_id,
                display_name, context_tokens, max_input_tokens, max_output_tokens,
                reasoning_levels, is_chat_model, source, rule_version, fetched_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'remote', ?13, ?14)",
            params![
                scope.provider_id,
                scope.endpoint,
                scope.protocol,
                scope.auth_mode,
                scope.account_id,
                m.remote_id,
                m.name,
                m.context_tokens.map(i64::from),
                m.max_input_tokens.map(i64::from),
                m.max_output_tokens.map(i64::from),
                reasoning_json,
                is_chat,
                RULE_VERSION,
                fetched_at,
            ],
        )?;
    }
    tx.execute(
        "INSERT INTO model_sync_state (
            provider_id, endpoint, protocol, auth_mode, account_id,
            last_synced_at, last_attempt_at, source, last_error
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 'remote', NULL)
         ON CONFLICT(provider_id, endpoint, protocol, auth_mode, account_id) DO UPDATE SET
            last_synced_at = excluded.last_synced_at,
            last_attempt_at = excluded.last_attempt_at,
            source = 'remote',
            last_error = NULL",
        params![
            scope.provider_id,
            scope.endpoint,
            scope.protocol,
            scope.auth_mode,
            scope.account_id,
            fetched_at
        ],
    )?;
    tx.commit()?;
    Ok(ModelSyncStatus {
        last_synced_at: Some(fetched_at),
        last_attempt_at: Some(fetched_at),
        source: ModelSyncSource::Remote,
        stale: false,
        last_error: None,
    })
}

pub fn record_preset_sync(
    conn: &Connection,
    provider: &ProviderRecord,
    attempt_at: i64,
    error: Option<&str>,
) -> AppResult<()> {
    if uses_session_only_cache(provider) {
        return Ok(());
    }
    let scope = scope_key(provider);
    let truncated = error.map(|s| s.chars().take(240).collect::<String>());
    conn.execute(
        "INSERT INTO model_sync_state (
            provider_id, endpoint, protocol, auth_mode, account_id,
            last_synced_at, last_attempt_at, source, last_error
         ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 'preset', ?7)
         ON CONFLICT(provider_id, endpoint, protocol, auth_mode, account_id) DO UPDATE SET
            last_attempt_at = excluded.last_attempt_at,
            last_error = excluded.last_error",
        params![
            scope.provider_id,
            scope.endpoint,
            scope.protocol,
            scope.auth_mode,
            scope.account_id,
            attempt_at,
            truncated,
        ],
    )?;
    Ok(())
}

pub fn record_sync_failure(
    conn: &Connection,
    session_cache: &ModelMetaCache,
    provider: &ProviderRecord,
    attempt_at: i64,
    error: &str,
) -> AppResult<()> {
    let truncated: String = error.chars().filter(|c| !c.is_control()).take(240).collect();
    if uses_session_only_cache(provider) {
        session_cache.record_sync_failure(provider, attempt_at, &truncated);
        return Ok(());
    }
    let scope = scope_key(provider);
    conn.execute(
        "INSERT INTO model_sync_state (
            provider_id, endpoint, protocol, auth_mode, account_id,
            last_synced_at, last_attempt_at, source, last_error
         ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 'unknown', ?7)
         ON CONFLICT(provider_id, endpoint, protocol, auth_mode, account_id) DO UPDATE SET
            last_attempt_at = excluded.last_attempt_at,
            last_error = excluded.last_error",
        params![
            scope.provider_id,
            scope.endpoint,
            scope.protocol,
            scope.auth_mode,
            scope.account_id,
            attempt_at,
            truncated,
        ],
    )?;
    Ok(())
}

pub fn get_sync_status(
    conn: &Connection,
    session_cache: &ModelMetaCache,
    provider: &ProviderRecord,
) -> AppResult<ModelSyncStatus> {
    let now = repo::now_ms();
    if uses_session_only_cache(provider) {
        let mut status = session_cache
            .get_sync_status(provider)
            .unwrap_or(ModelSyncStatus {
                last_synced_at: None,
                last_attempt_at: None,
                source: ModelSyncSource::Unknown,
                stale: false,
                last_error: None,
            });
        status.stale = status
            .last_synced_at
            .is_some_and(|t| now.saturating_sub(t) > METADATA_STALE_AFTER_MS)
            || status.last_error.is_some();
        return Ok(status);
    }
    let scope = scope_key(provider);
    let row: Option<(Option<i64>, Option<i64>, String, Option<String>)> = conn
        .query_row(
            "SELECT last_synced_at, last_attempt_at, source, last_error
             FROM model_sync_state
             WHERE provider_id = ?1 AND endpoint = ?2 AND protocol = ?3 AND auth_mode = ?4 AND account_id = ?5",
            params![
                scope.provider_id,
                scope.endpoint,
                scope.protocol,
                scope.auth_mode,
                scope.account_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((last_synced_at, last_attempt_at, source_raw, last_error)) = row else {
        return Ok(ModelSyncStatus {
            last_synced_at: None,
            last_attempt_at: None,
            source: if provider.auth_mode == AuthMode::CodexOAuth {
                ModelSyncSource::Preset
            } else {
                ModelSyncSource::Unknown
            },
            stale: false,
            last_error: None,
        });
    };
    let source = source_raw
        .parse::<ModelSyncSource>()
        .unwrap_or(ModelSyncSource::Unknown);
    let stale = last_synced_at.is_some_and(|t| now.saturating_sub(t) > METADATA_STALE_AFTER_MS)
        || last_error.is_some();
    Ok(ModelSyncStatus {
        last_synced_at,
        last_attempt_at,
        source,
        stale,
        last_error,
    })
}

pub fn get_cached_metadata(
    conn: &Connection,
    session_cache: &ModelMetaCache,
    provider: &ProviderRecord,
    remote_model_id: &str,
) -> AppResult<Option<CachedModelMetadata>> {
    if uses_session_only_cache(provider) {
        return Ok(session_cache.get(provider, remote_model_id));
    }
    let scope = scope_key(provider);
    let row: Option<(
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        String,
        Option<i64>,
        String,
        String,
        i64,
    )> = conn
        .query_row(
            "SELECT display_name, context_tokens, max_input_tokens, max_output_tokens,
                    reasoning_levels, is_chat_model, source, rule_version, fetched_at
             FROM model_capability_cache
             WHERE provider_id = ?1 AND endpoint = ?2 AND protocol = ?3
               AND auth_mode = ?4 AND account_id = ?5 AND remote_model_id = ?6",
            params![
                scope.provider_id,
                scope.endpoint,
                scope.protocol,
                scope.auth_mode,
                scope.account_id,
                remote_model_id
            ],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()?;
    let Some((
        display_name,
        context_tokens,
        max_input_tokens,
        max_output_tokens,
        reasoning_raw,
        is_chat_raw,
        source,
        rule_version,
        fetched_at,
    )) = row
    else {
        return Ok(None);
    };
    let reasoning_levels = serde_json::from_str::<Vec<String>>(&reasoning_raw).unwrap_or_default();
    Ok(Some(CachedModelMetadata {
        remote_model_id: remote_model_id.to_owned(),
        display_name,
        context_tokens: context_tokens.and_then(|v| u32::try_from(v).ok()),
        max_input_tokens: max_input_tokens.and_then(|v| u32::try_from(v).ok()),
        max_output_tokens: max_output_tokens.and_then(|v| u32::try_from(v).ok()),
        reasoning_levels,
        is_chat_model: is_chat_raw.map(|v| v != 0),
        source,
        rule_version,
        fetched_at,
    }))
}

pub fn clear_metadata_for_provider(
    conn: &Connection,
    session_cache: &ModelMetaCache,
    provider_id: &str,
) -> AppResult<()> {
    session_cache.clear_provider(provider_id);
    conn.execute(
        "DELETE FROM model_capability_cache WHERE provider_id = ?1",
        [provider_id],
    )?;
    conn.execute(
        "DELETE FROM model_sync_state WHERE provider_id = ?1",
        [provider_id],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    OfficialOpenAiApi,
    OfficialCodexOAuth,
    OfficialAnthropicApi,
    OfficialGeminiApi,
    OfficialDeepSeekApi,
    CustomOrGateway,
}

pub fn normalize_base_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

pub fn normalize_model_id(raw: &str) -> String {
    raw.trim()
        .strip_prefix("models/")
        .unwrap_or(raw.trim())
        .to_ascii_lowercase()
}

fn classify_channel(provider: &ProviderRecord) -> ChannelKind {
    let base = normalize_base_url(&provider.base_url);
    match provider.auth_mode {
        AuthMode::CodexOAuth => {
            if base == "https://chatgpt.com/backend-api/codex" {
                ChannelKind::OfficialCodexOAuth
            } else {
                ChannelKind::CustomOrGateway
            }
        }
        AuthMode::ApiKey => match (provider.preset_id.as_deref(), provider.protocol) {
            (Some("openai"), Protocol::OpenAiChat | Protocol::OpenAiResponses)
                if base == "https://api.openai.com/v1" =>
            {
                ChannelKind::OfficialOpenAiApi
            }
            (Some("anthropic"), Protocol::Anthropic) if base == "https://api.anthropic.com/v1" => {
                ChannelKind::OfficialAnthropicApi
            }
            (Some("gemini"), Protocol::Gemini)
                if base == "https://generativelanguage.googleapis.com/v1beta" =>
            {
                ChannelKind::OfficialGeminiApi
            }
            (Some("deepseek"), Protocol::OpenAiChat)
                if base == "https://api.deepseek.com/v1" || base == "https://api.deepseek.com" =>
            {
                ChannelKind::OfficialDeepSeekApi
            }
            _ => ChannelKind::CustomOrGateway,
        },
    }
}

/// Strictly matches a canonical model name, its `-latest` / `-preview` / `-exp` alias,
/// or an explicit date snapshot suffix (`-YYYY-MM-DD`, `-YYYYMMDD`, `-MM-DD`, `-MMDD`,
/// or `-preview-MM-DD` / `-exp-MM-DD`). Arbitrary unknown suffixes like `-no-tools-eval`
/// do NOT match.
fn matches_canonical_or_snapshot(model: &str, canonical: &str) -> bool {
    if model == canonical {
        return true;
    }
    let Some(suffix) = model
        .strip_prefix(canonical)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    suffix == "latest"
        || suffix == "preview"
        || suffix == "exp"
        || is_date_snapshot(suffix)
        || suffix.strip_prefix("preview-").is_some_and(is_date_snapshot)
        || suffix.strip_prefix("exp-").is_some_and(is_date_snapshot)
}

fn is_date_snapshot(s: &str) -> bool {
    let bytes = s.as_bytes();
    // YYYY-MM-DD
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    // MM-DD (e.g. Gemini preview-05-06 / exp-03-25)
    if bytes.len() == 5
        && bytes[2] == b'-'
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[3..5].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    // YYYYMMDD or MMDD
    (bytes.len() == 8 || bytes.len() == 4) && bytes.iter().all(u8::is_ascii_digit)
}

/// Identifies known non-chat models (embeddings, audio, image, moderation).
/// These stay visible in model lists, marked clearly as non-chat.
pub fn is_non_chat_model(raw_model_id: &str) -> bool {
    let m = normalize_model_id(raw_model_id);
    [
        "embedding-",
        "text-embedding-",
        "gemini-embedding-",
        "whisper-",
        "tts-",
        "dall-e-",
        "gpt-image-",
        "moderation-",
        "omni-moderation-",
        "text-moderation-",
        "rerank-",
        "imagen-",
        "veo-",
        "babbage-",
        "davinci-",
    ]
    .iter()
    .any(|prefix| m.starts_with(prefix))
        || m.contains("-tts")
        || m.contains("-embedding")
        || m.ends_with("-image")
}

pub fn is_openai_reasoning_model(raw_model_id: &str) -> bool {
    let m = normalize_model_id(raw_model_id);
    is_openai_o_series_reasoning(&m) || is_openai_gpt5_series(&m)
}

fn is_openai_o_series_reasoning(m: &str) -> bool {
    ["o1", "o1-pro", "o3", "o3-mini", "o3-pro", "o4-mini"]
        .iter()
        .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_openai_gpt5_series(m: &str) -> bool {
    [
        "gpt-5",
        "gpt-5-mini",
        "gpt-5-nano",
        "gpt-5.1",
        "gpt-5.2",
        "gpt-5.3",
        "gpt-5.4",
        "gpt-5.3-codex",
        "gpt-5.2-codex",
        "gpt-5.1-codex",
        "gpt-5.1-codex-mini",
        "codex-mini",
    ]
    .iter()
    .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_openai_standard_chat_model(m: &str) -> bool {
    ["gpt-4o", "gpt-4o-mini", "gpt-4.1", "gpt-4.1-mini", "gpt-4.1-nano"]
        .iter()
        .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_anthropic_adaptive_model(m: &str) -> bool {
    [
        "claude-opus-4-6",
        "claude-opus-4.6",
        "claude-sonnet-4-6",
        "claude-sonnet-4.6",
        "claude-opus-4-5",
        "claude-opus-4.5",
        "claude-sonnet-4-5",
        "claude-sonnet-4.5",
    ]
    .iter()
    .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_anthropic_standard_tool_model(m: &str) -> bool {
    [
        "claude-sonnet-4",
        "claude-opus-4",
        "claude-3-7-sonnet",
        "claude-3.7-sonnet",
        "claude-haiku-4-5",
        "claude-haiku-4.5",
    ]
    .iter()
    .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_gemini_25_chat_model(m: &str) -> bool {
    ["gemini-2.5-pro", "gemini-2.5-flash", "gemini-2.5-flash-lite"]
        .iter()
        .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_gemini_3_chat_model(m: &str) -> bool {
    [
        "gemini-3-pro",
        "gemini-3-flash",
        "gemini-3.0-pro",
        "gemini-3.0-flash",
        "gemini-3.1-pro",
        "gemini-3.1-flash",
        "gemini-3.1-flash-lite",
    ]
    .iter()
    .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_deepseek_speciale(m: &str) -> bool {
    matches_canonical_or_snapshot(m, "deepseek-v3.2-speciale")
}

fn is_deepseek_tool_model(m: &str) -> bool {
    ["deepseek-chat", "deepseek-v3.2"]
        .iter()
        .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn is_deepseek_reasoner(m: &str) -> bool {
    ["deepseek-reasoner", "deepseek-r1"]
        .iter()
        .any(|canonical| matches_canonical_or_snapshot(m, canonical))
}

fn detail(state: CapabilityState, source: CapabilitySource, reason: impl Into<String>) -> CapabilityDetail {
    CapabilityDetail {
        state,
        source,
        reason: reason.into(),
    }
}

pub fn for_model(conn: &Connection, model_id: &str) -> AppResult<ModelCapabilities> {
    let model = repo::model::get(conn, model_id)?;
    let provider = repo::provider::get(conn, &model.provider_id)?;
    let catalog_entry = super::catalog::lookup_model(conn, &provider, &model.remote_id)
        .ok()
        .flatten();
    Ok(resolve_with_sources(
        &provider,
        &model.remote_id,
        None,
        catalog_entry.as_ref(),
    ))
}

pub fn for_model_with_caches(
    conn: &Connection,
    model_meta_cache: &ModelMetaCache,
    model_id: &str,
) -> AppResult<ModelCapabilities> {
    let model = repo::model::get(conn, model_id)?;
    let provider = repo::provider::get(conn, &model.provider_id)?;
    let meta = get_cached_metadata(conn, model_meta_cache, &provider, &model.remote_id)?;
    let sync = get_sync_status(conn, model_meta_cache, &provider).ok();
    let catalog_entry = super::catalog::lookup_model(conn, &provider, &model.remote_id)
        .ok()
        .flatten();
    let mut caps = resolve_with_sources(
        &provider,
        &model.remote_id,
        meta.as_ref(),
        catalog_entry.as_ref(),
    );
    if let Some(s) = sync {
        if caps.metadata_fetched_at.is_none() {
            caps.metadata_fetched_at = s.last_synced_at;
        }
        caps.metadata_stale = caps.metadata_stale || s.stale;
        caps.refresh_error = s.last_error;
        if caps.metadata_source.is_none() && s.source == ModelSyncSource::Preset {
            caps.metadata_source = Some("preset".to_owned());
        }
    }
    Ok(caps)
}

pub fn resolve(provider: &ProviderRecord, remote_model_id: &str) -> ModelCapabilities {
    resolve_with_metadata(provider, remote_model_id, None)
}

pub fn resolve_with_metadata(
    provider: &ProviderRecord,
    remote_model_id: &str,
    metadata: Option<&CachedModelMetadata>,
) -> ModelCapabilities {
    resolve_with_sources(provider, remote_model_id, metadata, None)
}

pub fn resolve_with_sources(
    provider: &ProviderRecord,
    remote_model_id: &str,
    metadata: Option<&CachedModelMetadata>,
    catalog: Option<&super::catalog::CatalogModelEntry>,
) -> ModelCapabilities {
    let normalized = normalize_model_id(remote_model_id);
    let channel = classify_channel(provider);
    let now = repo::now_ms();
    let metadata_stale = metadata
        .is_some_and(|m| now.saturating_sub(m.fetched_at) > METADATA_STALE_AFTER_MS);
    let metadata_fetched_at = metadata.map(|m| m.fetched_at);
    let metadata_source = metadata.map(|m| m.source.clone());

    if is_non_chat_model(&normalized) {
        let non_chat_reason = "该模型标识属于嵌入、语音、图像或审核模型，不适合对话或工具调用。";
        let streaming = detail(CapabilityState::Unknown, CapabilitySource::OfficialRule, non_chat_reason);
        let system_instruction = detail(CapabilityState::Unsupported, CapabilitySource::OfficialRule, non_chat_reason);
        let tool_calling = detail(CapabilityState::Unsupported, CapabilitySource::OfficialRule, non_chat_reason);
        let temperature = detail(CapabilityState::Unsupported, CapabilitySource::OfficialRule, non_chat_reason);
        let thinking = detail(CapabilityState::Unsupported, CapabilitySource::OfficialRule, non_chat_reason);
        let vision = detail(CapabilityState::Unsupported, CapabilitySource::OfficialRule, non_chat_reason);
        return ModelCapabilities {
            streaming: streaming.state,
            system_instruction: system_instruction.state,
            tool_calling: tool_calling.state,
            temperature: temperature.state,
            vision: vision.state,
            thinking_options: Vec::new(),
            context_tokens: metadata.and_then(|m| m.context_tokens),
            max_input_tokens: metadata.and_then(|m| m.max_input_tokens),
            max_output_tokens: metadata.and_then(|m| m.max_output_tokens),
            evidence: non_chat_reason.to_owned(),
            checked_at: CHECKED_AT.to_owned(),
            rule_version: RULE_VERSION.to_owned(),
            normalized_model_id: normalized,
            is_chat_model: CapabilityState::Unsupported,
            details: ModelCapabilityDetails {
                streaming,
                system_instruction,
                tool_calling,
                temperature,
                thinking,
                vision,
            },
            metadata_fetched_at,
            metadata_source,
            metadata_stale,
            refresh_error: None,
        };
    }

    let streaming = detail(
        CapabilityState::Supported,
        CapabilitySource::ProtocolDefault,
        "适配器默认使用 SSE 流式请求；如远端网关不支持流式将返回明确错误。",
    );
    let mut vision = resolve_vision(channel, &normalized);

    let (
        system_instruction,
        mut tool_calling,
        mut temperature,
        mut thinking_options,
        mut thinking_detail,
        evidence,
    ) =
        match channel {
            ChannelKind::OfficialOpenAiApi => resolve_openai_api(provider.protocol, &normalized),
            ChannelKind::OfficialCodexOAuth => resolve_codex_oauth(&normalized, metadata),
            ChannelKind::OfficialAnthropicApi => resolve_anthropic_api(&normalized),
            ChannelKind::OfficialGeminiApi => resolve_gemini_api(&normalized),
            ChannelKind::OfficialDeepSeekApi => resolve_deepseek_api(&normalized),
            ChannelKind::CustomOrGateway => (
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "自定义或网关端点不继承官方模型规则；基础聊天可用，系统指令遵循效果未知。",
                ),
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "自定义或网关端点工具能力未知；开启并授权工具后可在对话中直接尝试，或更新模型能力库。",
                ),
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "自定义或网关端点温度参数兼容性未知。",
                ),
                Vec::new(),
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "自定义或网关端点思考等级控制未知。",
                ),
                "自定义/网关或本地端点：保留基础对话，可结合第三方模型能力库识别高级能力。".to_owned(),
            ),
        };

    // Enrich `Unknown` capabilities from the local third-party catalog cache (`models.dev`),
    // never overriding explicit official rules.
    if let Some(cat) = catalog {
        if tool_calling.state == CapabilityState::Unknown {
            if let Some(supported) = cat.tool_call {
                tool_calling = detail(
                    if supported {
                        CapabilityState::Supported
                    } else {
                        CapabilityState::Unsupported
                    },
                    CapabilitySource::ThirdPartyCatalog,
                    format!(
                        "来自本地缓存的第三方模型能力库（{} · {}/{}）。",
                        cat.catalog_source, cat.provider_key, cat.model_id
                    ),
                );
            }
        }
        if vision.state == CapabilityState::Unknown && channel != ChannelKind::OfficialCodexOAuth {
            if let Some(supported) = cat.vision {
                vision = detail(
                    if supported {
                        CapabilityState::Supported
                    } else {
                        CapabilityState::Unsupported
                    },
                    CapabilitySource::ThirdPartyCatalog,
                    format!(
                        "来自本地缓存的第三方模型能力库（{} · {}/{}）。",
                        cat.catalog_source, cat.provider_key, cat.model_id
                    ),
                );
            }
        }
        if temperature.state == CapabilityState::Unknown {
            if let Some(supported) = cat.temperature {
                temperature = detail(
                    if supported {
                        CapabilityState::Supported
                    } else {
                        CapabilityState::Unsupported
                    },
                    CapabilitySource::ThirdPartyCatalog,
                    format!(
                        "来自本地缓存的第三方模型能力库（{} · {}/{}）。",
                        cat.catalog_source, cat.provider_key, cat.model_id
                    ),
                );
            }
        }
        if thinking_detail.state == CapabilityState::Unknown {
            if let Some(supported) = cat.reasoning {
                if supported {
                    if thinking_options.is_empty() {
                        thinking_options =
                            default_thinking_options_for_catalog(provider.protocol, &normalized);
                    }
                    let reason = if thinking_options.is_empty() {
                        format!(
                            "来自本地缓存的第三方模型能力库（{} · {}/{}）：该模型内置思考能力。",
                            cat.catalog_source, cat.provider_key, cat.model_id
                        )
                    } else {
                        format!(
                            "来自本地缓存的第三方模型能力库（{} · {}/{}）：支持思考等级控制。",
                            cat.catalog_source, cat.provider_key, cat.model_id
                        )
                    };
                    thinking_detail = detail(
                        CapabilityState::Supported,
                        CapabilitySource::ThirdPartyCatalog,
                        reason,
                    );
                } else {
                    thinking_detail = detail(
                        CapabilityState::Unsupported,
                        CapabilitySource::ThirdPartyCatalog,
                        format!(
                            "来自本地缓存的第三方模型能力库（{} · {}/{}）：非思考模型。",
                            cat.catalog_source, cat.provider_key, cat.model_id
                        ),
                    );
                }
            }
        }
    }

    ModelCapabilities {
        streaming: streaming.state,
        system_instruction: system_instruction.state,
        tool_calling: tool_calling.state,
        temperature: temperature.state,
        vision: vision.state,
        thinking_options,
        context_tokens: metadata
            .and_then(|m| m.context_tokens)
            .or_else(|| catalog.and_then(|c| c.context_tokens)),
        max_input_tokens: metadata
            .and_then(|m| m.max_input_tokens)
            .or_else(|| catalog.and_then(|c| c.max_input_tokens)),
        max_output_tokens: metadata
            .and_then(|m| m.max_output_tokens)
            .or_else(|| catalog.and_then(|c| c.max_output_tokens)),
        evidence,
        checked_at: CHECKED_AT.to_owned(),
        rule_version: RULE_VERSION.to_owned(),
        normalized_model_id: normalized,
        is_chat_model: CapabilityState::Supported,
        details: ModelCapabilityDetails {
            streaming,
            system_instruction,
            tool_calling,
            temperature,
            thinking: thinking_detail,
            vision,
        },
        metadata_fetched_at,
        metadata_source,
        metadata_stale,
        refresh_error: None,
    }
}

/// Resolves image-input (`vision`) support strictly from official endpoint + model rules.
/// Codex OAuth, custom/gateway endpoints, and unmatched model IDs remain strictly `Unknown`
/// so callers never claim an image was read without verified channel support.
fn resolve_vision(channel: ChannelKind, m: &str) -> CapabilityDetail {
    match channel {
        ChannelKind::OfficialOpenAiApi => {
            let vision_ok = [
                "gpt-4o",
                "gpt-4o-mini",
                "gpt-4.1",
                "gpt-4.1-mini",
                "gpt-4.1-nano",
                "gpt-5",
                "gpt-5-mini",
                "gpt-5-nano",
                "gpt-5.1",
                "gpt-5.2",
                "gpt-5.3",
                "gpt-5.4",
                "o1",
                "o1-pro",
                "o3",
                "o3-pro",
                "o4-mini",
            ]
            .iter()
            .any(|canonical| matches_canonical_or_snapshot(m, canonical));
            if vision_ok {
                detail(
                    CapabilityState::Supported,
                    CapabilitySource::OfficialRule,
                    "OpenAI 官方 API 规则：该型号支持图像输入。",
                )
            } else {
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "未命中已核验的 OpenAI 视觉型号规则；默认不发送图像。",
                )
            }
        }
        ChannelKind::OfficialCodexOAuth => detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "ChatGPT / Codex 订阅通道尚未验证图像输入协议，不继承 OpenAI API 规则；请切换已验证视觉模型。",
        ),
        ChannelKind::OfficialAnthropicApi => {
            if is_anthropic_adaptive_model(m) || is_anthropic_standard_tool_model(m) {
                detail(
                    CapabilityState::Supported,
                    CapabilitySource::OfficialRule,
                    "Anthropic 官方 Messages API 规则：Claude 3.7 / 4 / 4.5 / 4.6 支持图像输入。",
                )
            } else {
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "未命中已核验的 Claude 视觉型号规则；默认不发送图像。",
                )
            }
        }
        ChannelKind::OfficialGeminiApi => {
            if is_gemini_25_chat_model(m) || is_gemini_3_chat_model(m) {
                detail(
                    CapabilityState::Supported,
                    CapabilitySource::OfficialRule,
                    "Google Gemini 官方 API 规则：Gemini 2.5 / 3 对话型号支持图像输入。",
                )
            } else {
                detail(
                    CapabilityState::Unknown,
                    CapabilitySource::Unknown,
                    "未命中已核验的 Gemini 视觉型号规则；默认不发送图像。",
                )
            }
        }
        ChannelKind::OfficialDeepSeekApi => detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "DeepSeek 官方文本对话端点未确认支持图像输入；默认不发送图像。",
        ),
        ChannelKind::CustomOrGateway => detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "自定义或网关端点不继承官方视觉规则；未验证前不发送图像。",
        ),
    }
}

fn resolve_openai_api(
    protocol: Protocol,
    m: &str,
) -> (
    CapabilityDetail,
    CapabilityDetail,
    CapabilityDetail,
    Vec<ThinkingOption>,
    CapabilityDetail,
    String,
) {
    let sys = detail(
        CapabilityState::Supported,
        CapabilitySource::OfficialRule,
        match protocol {
            Protocol::OpenAiResponses => "OpenAI Responses API 原生支持 instructions 字段。",
            _ => "OpenAI Chat Completions 支持 system / developer 消息角色。",
        },
    );

    if is_openai_standard_chat_model(m) {
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "OpenAI 官方标准对话模型规则匹配（支持 function calling）。",
            ),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "OpenAI GPT-4o / GPT-4.1 系列支持 temperature 参数。",
            ),
            Vec::new(),
            detail(
                CapabilityState::Unsupported,
                CapabilitySource::OfficialRule,
                "非推理模型，无 reasoning.effort 档位。",
            ),
            "OpenAI 官方 API 规则：匹配标准对话型号或严格日期快照。".to_owned(),
        );
    }

    if is_openai_o_series_reasoning(m) {
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "OpenAI 官方 o3 / o4-mini 推理模型支持原生 function calling。",
            ),
            detail(
                CapabilityState::Unsupported,
                CapabilitySource::OfficialRule,
                "OpenAI 推理模型不支持 temperature 参数；请使用思考强度控制。",
            ),
            effort_options(&[("low", "低"), ("medium", "中"), ("high", "高")]),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 low / medium / high 思考强度。",
            ),
            "OpenAI 官方 API 规则：匹配 o 系列推理型号（禁用 temperature）。".to_owned(),
        );
    }

    if is_openai_gpt5_series(m) {
        let tools = if protocol == Protocol::OpenAiResponses {
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "OpenAI 官方 Responses API GPT-5 / Codex 型号规则匹配（支持 function_call）。",
            )
        } else {
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "Chat Completions 路径尚未确认该型号的工具调用能力；开启工具后可在对话中直接尝试，或切换至 Responses 协议。",
            )
        };
        return (
            sys,
            tools,
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "GPT-5 / Codex 系列未确认支持自定义 temperature。",
            ),
            effort_options(&[
                ("low", "低"),
                ("medium", "中"),
                ("high", "高"),
                ("xhigh", "极高"),
            ]),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 low / medium / high / xhigh 思考强度。",
            ),
            "OpenAI 官方 API 规则：匹配 GPT-5 / Codex 型号或严格日期快照。".to_owned(),
        );
    }

    (
        sys,
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "未命中已知型号或日期快照规则；工具能力未知，开启工具后可在对话中直接尝试。",
        ),
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "未命中型号级规则，默认不发送 temperature。",
        ),
        Vec::new(),
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "未命中型号级规则，默认不发送思考控制字段。",
        ),
        "OpenAI 官方端点：未匹配具体型号规则（任意未知后缀不继承能力）。".to_owned(),
    )
}

fn effort_label(effort: &str) -> &'static str {
    match effort {
        "none" => "关闭",
        "minimal" => "极低",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        _ => "默认",
    }
}

fn resolve_codex_oauth(
    _m: &str,
    metadata: Option<&CachedModelMetadata>,
) -> (
    CapabilityDetail,
    CapabilityDetail,
    CapabilityDetail,
    Vec<ThinkingOption>,
    CapabilityDetail,
    String,
) {
    let (thinking_options, thinking_detail, meta_evidence) = match metadata {
        Some(meta) if !meta.reasoning_levels.is_empty() => {
            let options: Vec<ThinkingOption> = meta
                .reasoning_levels
                .iter()
                .map(|level| ThinkingOption {
                    id: level.clone(),
                    label: effort_label(level).to_owned(),
                    setting: ThinkingSetting::Effort {
                        value: level.clone(),
                    },
                })
                .collect();
            let list = meta.reasoning_levels.join(" / ");
            let source_label = if meta.source == "sessionCache" {
                "会话缓存的账户模型元数据"
            } else {
                "账户模型列表元数据"
            };
            (
                options,
                detail(
                    CapabilityState::Supported,
                    CapabilitySource::ProviderMetadata,
                    format!("根据{source_label}支持 {list} 思考档位；默认不发送 reasoning.effort。"),
                ),
                format!("已从账户同步元数据（{source_label}），思考档位：{list}。"),
            )
        }
        Some(_) => (
            Vec::new(),
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "已同步模型列表，但该型号未返回 supported_reasoning_levels；默认不发送思考控制字段。",
            ),
            "已从账户同步元数据，但该型号未包含思考档位字段。".to_owned(),
        ),
        None => (
            Vec::new(),
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "尚未从账户刷新该型号的能力元数据；请在厂商详情页点击「刷新模型与能力」。",
            ),
            "尚未获取账户模型元数据，未套用 API Key 规则。".to_owned(),
        ),
    };

    (
        detail(
            CapabilityState::Supported,
            CapabilitySource::ProtocolDefault,
            "Codex Responses 请求体必填 instructions 字段（可发送；遵循效果未对订阅端点实测）。",
        ),
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "当前订阅模型的工具能力尚未确认；开启并授权工具后可在对话中直接尝试（不根据思考档位推断）。",
        ),
        detail(
            CapabilityState::Unsupported,
            CapabilitySource::ProtocolDefault,
            "Codex 订阅端点不发送 temperature 参数。",
        ),
        thinking_options,
        thinking_detail,
        format!("ChatGPT / Codex 订阅 OAuth 通道独立管理。{meta_evidence}"),
    )
}

fn resolve_anthropic_api(m: &str) -> (
    CapabilityDetail,
    CapabilityDetail,
    CapabilityDetail,
    Vec<ThinkingOption>,
    CapabilityDetail,
    String,
) {
    let sys = detail(
        CapabilityState::Supported,
        CapabilitySource::OfficialRule,
        "Anthropic Messages API 支持顶层 system 字段。",
    );

    if is_anthropic_adaptive_model(m) {
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "Anthropic 官方 Claude 4.5 / 4.6 型号支持 tool_use / tool_result。",
            ),
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "启用 adaptive thinking / effort 时温度控制可能受限，默认省略。",
            ),
            effort_options(&[("low", "低"), ("medium", "中"), ("high", "高")]),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 adaptive thinking 与 low / medium / high effort。",
            ),
            "Anthropic 官方 API 规则：匹配 Claude 4.5 / 4.6 或严格日期快照。".to_owned(),
        );
    }

    if is_anthropic_standard_tool_model(m) {
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "Anthropic 官方 Claude 型号支持 tool_use / tool_result。",
            ),
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "启用 extended thinking 时温度参数受限，默认省略。",
            ),
            budget_options(&[2048, 4096, 8192, 16384]),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 extended thinking（budget_tokens 思考预算控制）。",
            ),
            "Anthropic 官方 API 规则：匹配 Claude 3.7 / 4 / Haiku 4.5 型号或严格日期快照。".to_owned(),
        );
    }

    (
        sys,
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "未命中已核验的 Claude 型号或日期快照规则。",
        ),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送 temperature。"),
        Vec::new(),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送思考控制字段。"),
        "Anthropic 官方端点：未匹配具体型号规则。".to_owned(),
    )
}

fn resolve_gemini_api(m: &str) -> (
    CapabilityDetail,
    CapabilityDetail,
    CapabilityDetail,
    Vec<ThinkingOption>,
    CapabilityDetail,
    String,
) {
    let sys = detail(
        CapabilityState::Supported,
        CapabilitySource::OfficialRule,
        "Gemini generateContent 支持 systemInstruction 字段。",
    );

    if is_gemini_3_chat_model(m) {
        let levels = ["MINIMAL", "LOW", "MEDIUM", "HIGH"]
            .into_iter()
            .map(|level| ThinkingOption {
                id: format!("level:{level}"),
                label: match level {
                    "MINIMAL" => "极低",
                    "LOW" => "低",
                    "MEDIUM" => "中",
                    _ => "高",
                }
                .to_owned(),
                setting: ThinkingSetting::Level {
                    value: level.to_owned(),
                },
            })
            .collect();
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "Gemini 3 官方对话型号支持 function calling。",
            ),
            detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不覆盖 temperature。"),
            levels,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 thinkingLevel（MINIMAL / LOW / MEDIUM / HIGH）。",
            ),
            "Google Gemini 官方 API 规则：匹配 Gemini 3 对话型号或严格日期快照。".to_owned(),
        );
    }

    if is_gemini_25_chat_model(m) {
        let budgets = [1024, 4096, 8192, 16384]
            .into_iter()
            .map(|tokens| ThinkingOption {
                id: format!("budget:{tokens}"),
                label: format!("预算 {tokens} tokens"),
                setting: ThinkingSetting::Budget { tokens },
            })
            .collect();
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "Gemini 2.5 官方对话型号支持 function calling。",
            ),
            detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不覆盖 temperature。"),
            budgets,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "支持 thinkingBudget（token 预算，不与 thinkingLevel 混用）。",
            ),
            "Google Gemini 官方 API 规则：匹配 Gemini 2.5 对话型号或严格日期快照。".to_owned(),
        );
    }

    (
        sys,
        detail(
            CapabilityState::Unknown,
            CapabilitySource::Unknown,
            "未命中已核验的 Gemini 对话型号规则。",
        ),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送 temperature。"),
        Vec::new(),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送思考控制字段。"),
        "Google Gemini 官方端点：未匹配具体型号规则。".to_owned(),
    )
}

fn resolve_deepseek_api(m: &str) -> (
    CapabilityDetail,
    CapabilityDetail,
    CapabilityDetail,
    Vec<ThinkingOption>,
    CapabilityDetail,
    String,
) {
    let sys = detail(
        CapabilityState::Supported,
        CapabilitySource::OfficialRule,
        "DeepSeek API 支持 system 消息角色。",
    );

    if is_deepseek_speciale(m) {
        return (
            sys,
            detail(
                CapabilityState::Unsupported,
                CapabilitySource::OfficialRule,
                "deepseek-v3.2-speciale 不支持工具调用。",
            ),
            detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送 temperature。"),
            Vec::new(),
            detail(CapabilityState::Unknown, CapabilitySource::Unknown, "当前未开放可选思考档位。"),
            "DeepSeek 官方 API 规则：speciale 变体明确不支持工具调用。".to_owned(),
        );
    }

    if is_deepseek_reasoner(m) {
        return (
            sys,
            detail(
                CapabilityState::Unknown,
                CapabilitySource::Unknown,
                "deepseek-reasoner 工具调用能力未知（续轮须回传 reasoning_content）；开启工具后可在对话中直接尝试。",
            ),
            detail(
                CapabilityState::Unsupported,
                CapabilitySource::OfficialRule,
                "deepseek-reasoner 忽略或不支持自定义 temperature。",
            ),
            Vec::new(),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "推理模式默认内置开启（无独立档位控制）。",
            ),
            "DeepSeek 官方 API 规则：deepseek-reasoner / deepseek-r1。".to_owned(),
        );
    }

    if is_deepseek_tool_model(m) {
        return (
            sys,
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "DeepSeek 官方对话型号支持 function calling；工具续轮期间仅在内存保留 reasoning_content。",
            ),
            detail(
                CapabilityState::Supported,
                CapabilitySource::OfficialRule,
                "DeepSeek 对话型号支持 temperature。",
            ),
            Vec::new(),
            detail(CapabilityState::Unknown, CapabilitySource::Unknown, "当前未开放可选思考档位。"),
            "DeepSeek 官方 API 规则：匹配 deepseek-chat / deepseek-v3.2。".to_owned(),
        );
    }

    (
        sys,
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "未命中已核验的 DeepSeek 型号规则。"),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送 temperature。"),
        Vec::new(),
        detail(CapabilityState::Unknown, CapabilitySource::Unknown, "默认不发送思考控制字段。"),
        "DeepSeek 官方端点：未匹配具体型号规则。".to_owned(),
    )
}

pub fn validate_thinking(
    conn: &Connection,
    model_id: &str,
    requested: Option<&ThinkingSetting>,
) -> AppResult<()> {
    let Some(requested) = requested else {
        return Ok(());
    };
    let capabilities = for_model(conn, model_id)?;
    check_thinking_supported(&capabilities, requested)
}

pub fn validate_thinking_with_caches(
    conn: &Connection,
    model_meta_cache: &ModelMetaCache,
    model_id: &str,
    requested: Option<&ThinkingSetting>,
) -> AppResult<()> {
    let Some(requested) = requested else {
        return Ok(());
    };
    let capabilities = for_model_with_caches(conn, model_meta_cache, model_id)?;
    check_thinking_supported(&capabilities, requested)
}

fn check_thinking_supported(
    capabilities: &ModelCapabilities,
    requested: &ThinkingSetting,
) -> AppResult<()> {
    if capabilities
        .thinking_options
        .iter()
        .any(|option| &option.setting == requested)
    {
        Ok(())
    } else {
        Err(AppError::invalid(
            "requested thinking setting is unknown or unsupported for this model; reset it to the provider default",
        ))
    }
}

fn effort_options(values: &[(&str, &str)]) -> Vec<ThinkingOption> {
    values
        .iter()
        .map(|(value, label)| ThinkingOption {
            id: (*value).to_owned(),
            label: (*label).to_owned(),
            setting: ThinkingSetting::Effort {
                value: (*value).to_owned(),
            },
        })
        .collect()
}

fn budget_options(budgets: &[u32]) -> Vec<ThinkingOption> {
    budgets
        .iter()
        .map(|&tokens| ThinkingOption {
            id: format!("budget:{tokens}"),
            label: format!("预算 {tokens} tokens"),
            setting: ThinkingSetting::Budget { tokens },
        })
        .collect()
}

fn gemini_level_options() -> Vec<ThinkingOption> {
    ["MINIMAL", "LOW", "MEDIUM", "HIGH"]
        .into_iter()
        .map(|level| ThinkingOption {
            id: format!("level:{level}"),
            label: match level {
                "MINIMAL" => "极低",
                "LOW" => "低",
                "MEDIUM" => "中",
                _ => "高",
            }
            .to_owned(),
            setting: ThinkingSetting::Level {
                value: level.to_owned(),
            },
        })
        .collect()
}

/// Maps `models.dev` `reasoning: true` entries to protocol-appropriate thinking controls
/// when no explicit official rule or provider metadata already populated `thinking_options`.
fn default_thinking_options_for_catalog(
    protocol: Protocol,
    normalized_model_id: &str,
) -> Vec<ThinkingOption> {
    let base = normalized_model_id
        .rsplit('/')
        .next()
        .unwrap_or(normalized_model_id);
    if base.contains("deepseek-reasoner")
        || base.contains("deepseek-r1")
        || base.starts_with("qwq")
    {
        return Vec::new();
    }
    match protocol {
        Protocol::OpenAiResponses | Protocol::OpenAiChat => {
            if is_openai_gpt5_series(base) {
                effort_options(&[
                    ("low", "低"),
                    ("medium", "中"),
                    ("high", "高"),
                    ("xhigh", "极高"),
                ])
            } else {
                effort_options(&[("low", "低"), ("medium", "中"), ("high", "高")])
            }
        }
        Protocol::Anthropic => {
            if is_anthropic_adaptive_model(base) {
                effort_options(&[("low", "低"), ("medium", "中"), ("high", "高")])
            } else {
                budget_options(&[2048, 4096, 8192, 16384])
            }
        }
        Protocol::Gemini => {
            if is_gemini_3_chat_model(base) || base.starts_with("gemini-3") {
                gemini_level_options()
            } else {
                budget_options(&[1024, 4096, 8192, 16384])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{NewProvider, Protocol};

    fn model(
        preset_id: &str,
        protocol: Protocol,
        base_url: &str,
        auth_mode: AuthMode,
        remote_id: &str,
    ) -> (Connection, String) {
        let conn = crate::repo::test_conn();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: preset_id.to_owned(),
                protocol,
                base_url: base_url.to_owned(),
                preset_id: Some(preset_id.to_owned()),
                api_key: None,
                auth_mode: Some(auth_mode),
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, remote_id, remote_id).unwrap();
        (conn, model.id)
    }

    #[test]
    fn exact_official_rules_expose_only_model_specific_controls() {
        let (conn, id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-5.4",
        );
        let capabilities = for_model(&conn, &id).unwrap();
        assert_eq!(capabilities.streaming, CapabilityState::Supported);
        assert_eq!(capabilities.system_instruction, CapabilityState::Supported);
        assert_eq!(capabilities.tool_calling, CapabilityState::Supported);
        assert_eq!(capabilities.temperature, CapabilityState::Unknown);
        assert_eq!(capabilities.thinking_options.len(), 4);
        assert_eq!(
            capabilities.thinking_options[3].setting,
            ThinkingSetting::Effort {
                value: "xhigh".into()
            }
        );
        validate_thinking(&conn, &id, Some(&capabilities.thinking_options[3].setting)).unwrap();
        assert_eq!(
            validate_thinking(
                &conn,
                &id,
                Some(&ThinkingSetting::Effort {
                    value: "maximum".into()
                })
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );
    }

    #[test]
    fn custom_endpoint_and_arbitrary_suffixes_do_not_inherit_official_rules() {
        let (conn, gateway_id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://gateway.example/v1",
            AuthMode::ApiKey,
            "gpt-5.4",
        );
        let gateway_caps = for_model(&conn, &gateway_id).unwrap();
        assert_eq!(gateway_caps.system_instruction, CapabilityState::Unknown);
        assert!(gateway_caps.thinking_options.is_empty());
        assert_eq!(gateway_caps.tool_calling, CapabilityState::Unknown);

        // Same model ID with arbitrary non-snapshot suffix stays unknown even on official endpoint.
        let (conn, suffix_id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-5.4-eval-no-tools",
        );
        let suffix_caps = for_model(&conn, &suffix_id).unwrap();
        assert_eq!(suffix_caps.tool_calling, CapabilityState::Unknown);
        assert!(suffix_caps.thinking_options.is_empty());

        // Strict ISO date snapshot IS recognized.
        let (conn, snap_id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-5.4-2026-03-05",
        );
        assert_eq!(for_model(&conn, &snap_id).unwrap().tool_calling, CapabilityState::Supported);
    }

    #[test]
    fn codex_oauth_is_separated_from_api_key_rules() {
        let (conn, id) = model(
            "codex",
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            AuthMode::CodexOAuth,
            "gpt-5.4",
        );
        let caps = for_model(&conn, &id).unwrap();
        // Wire instructions field is always sent on Codex Responses, though adherence is noted unverified.
        assert_eq!(caps.system_instruction, CapabilityState::Supported);
        assert_eq!(caps.details.system_instruction.source, CapabilitySource::ProtocolDefault);
        // Without refreshed metadata, Codex OAuth remains unknown for both thinking and tools.
        assert_eq!(caps.tool_calling, CapabilityState::Unknown);
        assert!(caps.thinking_options.is_empty());
        assert_eq!(caps.context_tokens, None);
    }

    #[test]
    fn codex_oauth_metadata_drives_distinct_thinking_and_capacity_without_implying_tools() {
        let conn = crate::repo::test_conn();
        let mut provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "ChatGPT Codex".to_owned(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://chatgpt.com/backend-api/codex".to_owned(),
                preset_id: Some("openai-codex".to_owned()),
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        provider = repo::provider::set_account_meta(
            &conn,
            &provider.id,
            Some(&crate::contract::AccountMeta {
                email: Some("acct1@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: Some("acct-1".into()),
                expires_at: Some(9_999_999_999_999),
            }),
        )
        .unwrap();
        let m1 = repo::model::add(&conn, &provider.id, "gpt-5.4", "GPT-5.4").unwrap();
        let m2 = repo::model::add(&conn, &provider.id, "gpt-5.1-codex-mini", "Codex Mini").unwrap();
        let session_cache = ModelMetaCache::new();

        let remote_payload = vec![
            RemoteModel {
                remote_id: "gpt-5.4".into(),
                name: "GPT-5.4".into(),
                context_tokens: Some(400_000),
                max_input_tokens: Some(272_000),
                max_output_tokens: Some(128_000),
                reasoning_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                is_chat_model: Some(true),
            },
            RemoteModel {
                remote_id: "gpt-5.1-codex-mini".into(),
                name: "Codex Mini".into(),
                context_tokens: Some(200_000),
                max_input_tokens: None,
                max_output_tokens: Some(64_000),
                reasoning_levels: vec!["low".into(), "high".into()],
                is_chat_model: Some(true),
            },
        ];
        store_remote_metadata(&conn, &session_cache, &provider, &remote_payload, repo::now_ms()).unwrap();

        let c1 = for_model_with_caches(&conn, &session_cache, &m1.id).unwrap();
        assert_eq!(c1.context_tokens, Some(400_000));
        assert_eq!(c1.max_input_tokens, Some(272_000));
        assert_eq!(c1.max_output_tokens, Some(128_000));
        assert_eq!(c1.thinking_options.len(), 4);
        assert_eq!(c1.details.thinking.source, CapabilitySource::ProviderMetadata);
        // MUST NOT infer tool calling from reasoning metadata!
        assert_eq!(c1.tool_calling, CapabilityState::Unknown);
        validate_thinking_with_caches(
            &conn,
            &session_cache,
            &m1.id,
            Some(&ThinkingSetting::Effort { value: "xhigh".into() }),
        )
        .unwrap();

        let c2 = for_model_with_caches(&conn, &session_cache, &m2.id).unwrap();
        assert_eq!(c2.context_tokens, Some(200_000));
        assert_eq!(c2.max_output_tokens, Some(64_000));
        assert_eq!(c2.thinking_options.len(), 2);
        assert_eq!(c2.tool_calling, CapabilityState::Unknown);
        assert!(validate_thinking_with_caches(
            &conn,
            &session_cache,
            &m2.id,
            Some(&ThinkingSetting::Effort { value: "xhigh".into() }),
        )
        .is_err());

        // Switching accounts isolates cached metadata immediately.
        let acct2 = repo::provider::set_account_meta(
            &conn,
            &provider.id,
            Some(&crate::contract::AccountMeta {
                email: Some("acct2@example.com".into()),
                plan_type: Some("pro".into()),
                account_id: Some("acct-2".into()),
                expires_at: Some(9_999_999_999_999),
            }),
        )
        .unwrap();
        assert_ne!(acct2.account_meta, provider.account_meta);
        let c1_acct2 = for_model_with_caches(&conn, &session_cache, &m1.id).unwrap();
        assert!(c1_acct2.thinking_options.is_empty());
        assert_eq!(c1_acct2.context_tokens, None);

        // Missing account_id falls back to session-only cache (never SQLite).
        let no_acct = repo::provider::set_account_meta(
            &conn,
            &provider.id,
            Some(&crate::contract::AccountMeta {
                email: Some("anon@example.com".into()),
                plan_type: None,
                account_id: None,
                expires_at: Some(9_999_999_999_999),
            }),
        )
        .unwrap();
        store_remote_metadata(&conn, &session_cache, &no_acct, &remote_payload[..1], repo::now_ms()).unwrap();
        let db_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM model_capability_cache WHERE account_id = ''",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(db_rows, 0);
        let session_caps = for_model_with_caches(&conn, &session_cache, &m1.id).unwrap();
        assert_eq!(session_caps.thinking_options.len(), 4);
        assert_eq!(session_caps.metadata_source.as_deref(), Some("sessionCache"));

        // Logout clears cache across both SQLite and session memory.
        clear_metadata_for_provider(&conn, &session_cache, &provider.id).unwrap();
        let remaining_db: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM model_capability_cache WHERE provider_id = ?1",
                [&provider.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_db, 0);
        assert!(session_cache.get(&no_acct, "gpt-5.4").is_none());
    }

    #[test]
    fn gemini_uses_distinct_level_and_budget_controls() {
        let (conn, model3) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-3.0-pro",
        );
        let levels = for_model(&conn, &model3).unwrap().thinking_options;
        assert!(
            matches!(levels.first().map(|o| &o.setting), Some(ThinkingSetting::Level { value }) if value == "MINIMAL")
        );

        let (conn, model25) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-2.5-flash",
        );
        let budgets = for_model(&conn, &model25).unwrap().thinking_options;
        assert!(matches!(
            budgets.first().map(|o| &o.setting),
            Some(ThinkingSetting::Budget { tokens: 1024 })
        ));
    }

    #[test]
    fn non_chat_models_stay_flagged_unsupported_without_hiding() {
        let (conn, id) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "models/embedding-001",
        );
        let caps = for_model(&conn, &id).unwrap();
        assert_eq!(caps.is_chat_model, CapabilityState::Unsupported);
        assert_eq!(caps.tool_calling, CapabilityState::Unsupported);
    }

    #[test]
    fn tool_calling_and_temperature_rules_are_protocol_and_model_specific() {
        let cases = [
            ("openai", Protocol::OpenAiResponses, "https://api.openai.com/v1", "gpt-4o", CapabilityState::Supported, CapabilityState::Supported),
            ("openai", Protocol::OpenAiChat, "https://api.openai.com/v1", "gpt-4.1-2025-04-14", CapabilityState::Supported, CapabilityState::Supported),
            ("openai", Protocol::OpenAiChat, "https://api.openai.com/v1", "o3-mini", CapabilityState::Supported, CapabilityState::Unsupported),
            ("openai", Protocol::OpenAiResponses, "https://api.openai.com/v1", "gpt-5.3-codex", CapabilityState::Supported, CapabilityState::Unknown),
            ("openai", Protocol::OpenAiChat, "https://api.openai.com/v1", "gpt-5.3-codex", CapabilityState::Unknown, CapabilityState::Unknown),
            ("anthropic", Protocol::Anthropic, "https://api.anthropic.com/v1", "claude-opus-4-6", CapabilityState::Supported, CapabilityState::Unknown),
            ("anthropic", Protocol::Anthropic, "https://api.anthropic.com/v1", "claude-sonnet-4-5-20250929", CapabilityState::Supported, CapabilityState::Unknown),
            ("gemini", Protocol::Gemini, "https://generativelanguage.googleapis.com/v1beta", "models/gemini-2.5-pro", CapabilityState::Supported, CapabilityState::Unknown),
            ("deepseek", Protocol::OpenAiChat, "https://api.deepseek.com/v1", "deepseek-v3.2", CapabilityState::Supported, CapabilityState::Supported),
            ("deepseek", Protocol::OpenAiChat, "https://api.deepseek.com/v1", "deepseek-chat", CapabilityState::Supported, CapabilityState::Supported),
            ("deepseek", Protocol::OpenAiChat, "https://api.deepseek.com/v1", "deepseek-v3.2-speciale", CapabilityState::Unsupported, CapabilityState::Unknown),
            ("deepseek", Protocol::OpenAiChat, "https://api.deepseek.com/v1", "deepseek-reasoner", CapabilityState::Unknown, CapabilityState::Unsupported),
        ];
        for (preset, protocol, endpoint, remote_id, expected_tools, expected_temp) in cases {
            let (conn, id) = model(preset, protocol, endpoint, AuthMode::ApiKey, remote_id);
            let caps = for_model(&conn, &id).unwrap();
            assert_eq!(caps.tool_calling, expected_tools, "tools: {preset}/{protocol:?}/{remote_id}");
            assert_eq!(caps.temperature, expected_temp, "temp: {preset}/{protocol:?}/{remote_id}");
        }
    }

    #[test]
    fn legacy_evidence_rows_are_ignored_and_match_fresh_database() {
        // Fresh database vs database containing legacy `model_capability_evidence` rows
        // (including rows that previously overrode Unknown or third-party catalog Unsupported)
        // MUST resolve identically.
        let fresh_conn = crate::repo::test_conn();
        let legacy_conn = crate::repo::test_conn();

        let catalog_fixture = r#"{
          "custom": {
            "models": {
              "catalog-supported-model": {
                "id": "catalog-supported-model",
                "name": "Catalog Supported",
                "tool_call": true
              },
              "catalog-unsupported-model": {
                "id": "catalog-unsupported-model",
                "name": "Catalog Unsupported",
                "tool_call": false
              }
            }
          }
        }"#;
        let entries =
            super::super::catalog::parse_models_dev_json(catalog_fixture, repo::now_ms()).unwrap();
        for conn in [&fresh_conn, &legacy_conn] {
            super::super::catalog::replace_catalog(
                conn,
                super::super::catalog::CATALOG_SOURCE_MODELS_DEV,
                &entries,
            )
            .unwrap();
        }

        let create_models = |conn: &Connection| {
            let p = repo::provider::create(
                conn,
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
            let m_unknown = repo::model::add(conn, &p.id, "custom-unknown", "Unknown").unwrap();
            let m_cat_ok =
                repo::model::add(conn, &p.id, "catalog-supported-model", "Cat OK").unwrap();
            let m_cat_no =
                repo::model::add(conn, &p.id, "catalog-unsupported-model", "Cat No").unwrap();
            (p, m_unknown, m_cat_ok, m_cat_no)
        };

        let (_, f_unk, f_ok, f_no) = create_models(&fresh_conn);
        let (l_prov, l_unk, l_ok, l_no) = create_models(&legacy_conn);

        // Seed legacy `model_capability_evidence` rows claiming toolCalling=supported.
        let now = repo::now_ms();
        for remote_id in ["custom-unknown", "catalog-unsupported-model"] {
            legacy_conn
                .execute(
                    "INSERT INTO model_capability_evidence (
                        provider_id, account_scope, endpoint, protocol, auth_mode,
                        remote_model_id, capability, state, rule_version, verified_at, expires_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'toolCalling', 'supported', ?7, ?8, ?9)",
                    params![
                        l_prov.id,
                        format!("provider:{}", l_prov.id),
                        "https://gateway.example/v1",
                        "openai-chat",
                        "api-key",
                        remote_id,
                        RULE_VERSION,
                        now,
                        now + 86_400_000,
                    ],
                )
                .unwrap();
        }

        let fresh_cache = ModelMetaCache::new();
        let legacy_cache = ModelMetaCache::new();

        for (fid, lid, expected_state, expected_source) in [
            (&f_unk.id, &l_unk.id, CapabilityState::Unknown, CapabilitySource::Unknown),
            (
                &f_ok.id,
                &l_ok.id,
                CapabilityState::Supported,
                CapabilitySource::ThirdPartyCatalog,
            ),
            (
                &f_no.id,
                &l_no.id,
                CapabilityState::Unsupported,
                CapabilitySource::ThirdPartyCatalog,
            ),
        ] {
            let fc = for_model_with_caches(&fresh_conn, &fresh_cache, fid).unwrap();
            let lc = for_model_with_caches(&legacy_conn, &legacy_cache, lid).unwrap();
            assert_eq!(fc, lc);
            assert_eq!(lc.tool_calling, expected_state);
            assert_eq!(lc.details.tool_calling.source, expected_source);
        }
    }

    #[test]
    fn vision_rules_gate_codex_oauth_and_custom_gateways_strictly() {
        let (conn, oa_id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-4o",
        );
        assert_eq!(for_model(&conn, &oa_id).unwrap().vision, CapabilityState::Supported);

        let (conn, codex_id) = model(
            "openai-codex",
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            AuthMode::CodexOAuth,
            "gpt-5.4",
        );
        assert_eq!(for_model(&conn, &codex_id).unwrap().vision, CapabilityState::Unknown);

        let (conn, gw_id) = model(
            "openai",
            Protocol::OpenAiChat,
            "https://proxy.example/v1",
            AuthMode::ApiKey,
            "gpt-4o",
        );
        assert_eq!(for_model(&conn, &gw_id).unwrap().vision, CapabilityState::Unknown);

        let (conn, ant_id) = model(
            "anthropic",
            Protocol::Anthropic,
            "https://api.anthropic.com/v1",
            AuthMode::ApiKey,
            "claude-sonnet-4-5",
        );
        assert_eq!(for_model(&conn, &ant_id).unwrap().vision, CapabilityState::Supported);

        let (conn, gem_id) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-2.5-flash",
        );
        assert_eq!(for_model(&conn, &gem_id).unwrap().vision, CapabilityState::Supported);

        let (conn, emb_id) = model(
            "openai",
            Protocol::OpenAiChat,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "text-embedding-3-large",
        );
        assert_eq!(for_model(&conn, &emb_id).unwrap().vision, CapabilityState::Unsupported);

        // Codex OAuth MUST stay vision=Unknown even when models.dev catalog reports attachment=true.
        let (conn, codex_cat_id) = model(
            "openai-codex",
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            AuthMode::CodexOAuth,
            "gpt-5.4",
        );
        let catalog_fixture = r#"{
          "openai": {
            "models": {
              "gpt-5.4": {
                "id": "gpt-5.4",
                "name": "GPT-5.4",
                "tool_call": true,
                "attachment": true,
                "modalities": { "input": ["text", "image"], "output": ["text"] }
              }
            }
          }
        }"#;
        let entries = super::super::catalog::parse_models_dev_json(catalog_fixture, repo::now_ms()).unwrap();
        super::super::catalog::replace_catalog(
            &conn,
            super::super::catalog::CATALOG_SOURCE_MODELS_DEV,
            &entries,
        )
        .unwrap();
        let meta_cache = ModelMetaCache::new();
        let codex_caps = for_model_with_caches(&conn, &meta_cache, &codex_cat_id).unwrap();
        assert_eq!(codex_caps.vision, CapabilityState::Unknown);
        assert_eq!(codex_caps.details.vision.source, CapabilitySource::Unknown);

        // Expanded official API vision rules match gpt-5 / o1 / claude-3-7-sonnet / gemini-3.1.
        let (conn, gpt5_id) = model(
            "openai",
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-5-mini-2026-01-15",
        );
        assert_eq!(for_model(&conn, &gpt5_id).unwrap().vision, CapabilityState::Supported);

        let (conn, o1_id) = model(
            "openai",
            Protocol::OpenAiChat,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "o1-pro",
        );
        assert_eq!(for_model(&conn, &o1_id).unwrap().vision, CapabilityState::Supported);

        let (conn, c37_id) = model(
            "anthropic",
            Protocol::Anthropic,
            "https://api.anthropic.com/v1",
            AuthMode::ApiKey,
            "claude-3.7-sonnet",
        );
        assert_eq!(for_model(&conn, &c37_id).unwrap().vision, CapabilityState::Supported);

        let (conn, g31_id) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-3.1-pro",
        );
        assert_eq!(for_model(&conn, &g31_id).unwrap().vision, CapabilityState::Supported);
    }

    #[test]
    fn catalog_reasoning_and_expanded_official_rules_populate_thinking_options() {
        // 1. Official Claude 4 / Gemini 2.5 preview / DeepSeek reasoner / OpenAI GPT-5 rules.
        let (conn, claude4) = model(
            "anthropic",
            Protocol::Anthropic,
            "https://api.anthropic.com/v1",
            AuthMode::ApiKey,
            "claude-sonnet-4",
        );
        let c4 = for_model(&conn, &claude4).unwrap();
        assert_eq!(c4.details.thinking.state, CapabilityState::Supported);
        assert_eq!(c4.thinking_options.len(), 4);
        assert!(matches!(c4.thinking_options[0].setting, ThinkingSetting::Budget { .. }));

        let (conn, gem_preview) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-2.5-pro-preview-05-06",
        );
        let gp = for_model(&conn, &gem_preview).unwrap();
        assert_eq!(gp.details.thinking.state, CapabilityState::Supported);
        assert_eq!(gp.thinking_options.len(), 4);

        let (conn, gem3_preview) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-3-pro-preview",
        );
        let g3p = for_model(&conn, &gem3_preview).unwrap();
        assert_eq!(g3p.details.thinking.state, CapabilityState::Supported);
        assert!(matches!(g3p.thinking_options[0].setting, ThinkingSetting::Level { .. }));

        let (conn, ds_r) = model(
            "deepseek",
            Protocol::OpenAiChat,
            "https://api.deepseek.com/v1",
            AuthMode::ApiKey,
            "deepseek-reasoner",
        );
        let dsr = for_model(&conn, &ds_r).unwrap();
        assert_eq!(dsr.details.thinking.state, CapabilityState::Supported);
        assert!(dsr.thinking_options.is_empty());

        // 2. Third-party catalog (`models.dev`) enriches reasoning=true and reasoning=false on gateways.
        let (conn, gw_reasoning) = model(
            "openrouter",
            Protocol::OpenAiChat,
            "https://openrouter.ai/api/v1",
            AuthMode::ApiKey,
            "anthropic/claude-sonnet-4.5",
        );
        let gw_plain = repo::model::add(
            &conn,
            &repo::model::get(&conn, &gw_reasoning).unwrap().provider_id,
            "openai/gpt-4.1",
            "GPT-4.1",
        )
        .unwrap();
        let fixture = r#"{
          "anthropic": {
            "models": {
              "claude-sonnet-4-5": {
                "id": "claude-sonnet-4-5",
                "name": "Claude Sonnet 4.5",
                "tool_call": true,
                "reasoning": true,
                "temperature": true
              }
            }
          },
          "openai": {
            "models": {
              "gpt-4.1": {
                "id": "gpt-4.1",
                "name": "GPT-4.1",
                "tool_call": true,
                "reasoning": false,
                "temperature": true
              }
            }
          }
        }"#;
        let entries = super::super::catalog::parse_models_dev_json(fixture, repo::now_ms()).unwrap();
        super::super::catalog::replace_catalog(
            &conn,
            super::super::catalog::CATALOG_SOURCE_MODELS_DEV,
            &entries,
        )
        .unwrap();

        let meta_cache = ModelMetaCache::new();
        let r_caps = for_model_with_caches(&conn, &meta_cache, &gw_reasoning).unwrap();
        assert_eq!(r_caps.details.thinking.state, CapabilityState::Supported);
        assert_eq!(r_caps.details.thinking.source, CapabilitySource::ThirdPartyCatalog);
        assert_eq!(r_caps.thinking_options.len(), 3);

        let plain_caps = for_model_with_caches(&conn, &meta_cache, &gw_plain.id).unwrap();
        assert_eq!(plain_caps.details.thinking.state, CapabilityState::Unsupported);
        assert_eq!(plain_caps.details.thinking.source, CapabilitySource::ThirdPartyCatalog);
        assert!(plain_caps.thinking_options.is_empty());
    }

    fn provider_record(
        protocol: Protocol,
        base_url: &str,
        preset: Option<&str>,
        auth_mode: AuthMode,
    ) -> ProviderRecord {
        ProviderRecord {
            id: format!("prov-{}", repo::new_id()),
            name: "Test".into(),
            protocol,
            base_url: base_url.into(),
            preset_id: preset.map(str::to_owned),
            enabled: true,
            auth_mode,
            account_meta: None,
            created_at: 1,
        }
    }

    fn catalog_hit(provider_key: &str, model_id: &str) -> super::super::catalog::CatalogModelEntry {
        super::super::catalog::CatalogModelEntry {
            catalog_source: "models.dev".into(),
            provider_key: provider_key.into(),
            model_id: model_id.into(),
            normalized_id: normalize_model_id(model_id),
            display_name: None,
            tool_call: None,
            vision: None,
            reasoning: None,
            temperature: None,
            context_tokens: None,
            max_input_tokens: None,
            max_output_tokens: None,
            fetched_at: 1,
        }
    }

    fn cached_meta(levels: &[&str], source: &str, fetched_at: i64) -> CachedModelMetadata {
        CachedModelMetadata {
            remote_model_id: "gpt-5.4".into(),
            display_name: Some("GPT-5.4".into()),
            context_tokens: Some(400_000),
            max_input_tokens: Some(272_000),
            max_output_tokens: Some(128_000),
            reasoning_levels: levels.iter().map(|s| (*s).to_owned()).collect(),
            is_chat_model: Some(true),
            source: source.into(),
            rule_version: RULE_VERSION.into(),
            fetched_at,
        }
    }

    fn poison_cache_locks(cache: &ModelMetaCache) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.entries.lock().unwrap();
            panic!("poison entries lock");
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.sync_states.lock().unwrap();
            panic!("poison sync lock");
        }));
    }

    #[test]
    fn model_meta_cache_handles_poisoned_locks_and_sync_failure() {
        let cache = ModelMetaCache::new();
        let provider = provider_record(
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            Some("openai-codex"),
            AuthMode::CodexOAuth,
        );
        let long = "x".repeat(300);
        cache.record_sync_failure(&provider, 1_000, &long);
        let status = cache.get_sync_status(&provider).unwrap();
        assert_eq!(status.last_synced_at, None);
        assert_eq!(status.last_attempt_at, Some(1_000));
        assert_eq!(status.source, ModelSyncSource::Unknown);
        assert!(status.stale);
        assert_eq!(status.last_error.as_deref().map(str::len), Some(240));
        cache.record_sync_failure(&provider, 2_000, "second");
        let status = cache.get_sync_status(&provider).unwrap();
        assert_eq!(status.last_attempt_at, Some(2_000));
        assert_eq!(status.last_error.as_deref(), Some("second"));
        cache.clear_all();
        assert!(cache.get_sync_status(&provider).is_none());

        let poisoned = ModelMetaCache::new();
        poison_cache_locks(&poisoned);
        let models = vec![RemoteModel {
            remote_id: "gpt-5.4".into(),
            name: "GPT-5.4".into(),
            context_tokens: None,
            max_input_tokens: None,
            max_output_tokens: None,
            reasoning_levels: Vec::new(),
            is_chat_model: None,
        }];
        poisoned.store_scope(&provider, &models, 5);
        assert!(poisoned.get(&provider, "gpt-5.4").is_none());
        assert!(poisoned.get_sync_status(&provider).is_none());
        poisoned.record_sync_failure(&provider, 7, "ignored");
        poisoned.clear_provider(&provider.id);
        poisoned.clear_all();
    }

    #[test]
    fn record_sync_failure_and_preset_sync_cover_session_and_db_paths() {
        let conn = crate::repo::test_conn();
        let cache = ModelMetaCache::new();
        let session_provider = provider_record(
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            Some("openai-codex"),
            AuthMode::CodexOAuth,
        );
        record_preset_sync(&conn, &session_provider, 100, Some("ignored")).unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM model_sync_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
        record_sync_failure(&conn, &cache, &session_provider, 100, "bad\ncontrol\u{0007} error").unwrap();
        let session_status = cache.get_sync_status(&session_provider).unwrap();
        assert_eq!(session_status.last_attempt_at, Some(100));
        assert_eq!(session_status.last_error.as_deref(), Some("badcontrol error"));

        let durable = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();
        record_sync_failure(&conn, &cache, &durable, 500, "oops\nline").unwrap();
        let status = get_sync_status(&conn, &cache, &durable).unwrap();
        assert_eq!(status.last_attempt_at, Some(500));
        assert_eq!(status.last_error.as_deref(), Some("oopsline"));
        assert_eq!(status.source, ModelSyncSource::Unknown);
        assert!(status.stale);
        assert_eq!(status.last_synced_at, None);
        // Upsert path refreshes the attempt and error.
        record_sync_failure(&conn, &cache, &durable, 600, "again").unwrap();
        let status = get_sync_status(&conn, &cache, &durable).unwrap();
        assert_eq!(status.last_attempt_at, Some(600));
        assert_eq!(status.last_error.as_deref(), Some("again"));

        // Preset sync records attempts/errors and upserts on conflict.
        let long_error = "e".repeat(300);
        record_preset_sync(&conn, &durable, 400, Some(&long_error)).unwrap();
        let status = get_sync_status(&conn, &cache, &durable).unwrap();
        assert_eq!(status.last_attempt_at, Some(400));
        // The upsert path only updates attempt/error; the original unknown source remains.
        assert_eq!(status.source, ModelSyncSource::Unknown);
        assert_eq!(status.last_error.as_deref().map(str::len), Some(240));
        record_preset_sync(&conn, &durable, 450, None).unwrap();
        let status = get_sync_status(&conn, &cache, &durable).unwrap();
        assert_eq!(status.last_attempt_at, Some(450));
        assert_eq!(status.last_error, None);
        assert!(!status.stale);

        // Missing sync-state table surfaces a query error.
        conn.execute("DROP TABLE model_sync_state", []).unwrap();
        assert!(get_sync_status(&conn, &cache, &durable).is_err());
    }

    #[test]
    fn cached_metadata_and_for_model_with_caches_handle_missing_sync_table() {
        let conn = crate::repo::test_conn();
        let cache = ModelMetaCache::new();
        let durable = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();
        let _model_id = repo::model::add(&conn, &durable.id, "gpt-4o", "GPT-4o").unwrap().id;
        assert!(get_cached_metadata(&conn, &cache, &durable, "gpt-4o").unwrap().is_none());
        conn.execute("DROP TABLE model_capability_cache", []).unwrap();
        assert!(get_cached_metadata(&conn, &cache, &durable, "gpt-4o").is_err());

        // Only the sync table is missing: model caches resolve with no sync metadata.
        let conn = crate::repo::test_conn();
        let durable = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: Some(AuthMode::ApiKey),
            },
        )
        .unwrap();
        let model_id = repo::model::add(&conn, &durable.id, "gpt-4o", "GPT-4o").unwrap().id;
        conn.execute("DROP TABLE model_sync_state", []).unwrap();
        let caps = for_model_with_caches(&conn, &cache, &model_id).unwrap();
        assert_eq!(caps.tool_calling, CapabilityState::Supported);
        assert_eq!(caps.metadata_source, None);
    }

    #[test]
    fn resolve_wrappers_and_codex_metadata_labels_and_empty_levels() {
        let provider = provider_record(
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            Some("openai"),
            AuthMode::ApiKey,
        );
        let caps = resolve(&provider, "gpt-4o");
        assert_eq!(caps.tool_calling, CapabilityState::Supported);

        let codex = provider_record(
            Protocol::OpenAiResponses,
            "https://chatgpt.com/backend-api/codex",
            Some("openai-codex"),
            AuthMode::CodexOAuth,
        );
        let meta = cached_meta(
            &["none", "minimal", "low", "medium", "high", "xhigh", "weird"],
            "remote",
            repo::now_ms(),
        );
        let caps = resolve_with_metadata(&codex, "gpt-5.4", Some(&meta));
        let labels: Vec<_> = caps
            .thinking_options
            .iter()
            .map(|option| option.label.as_str())
            .collect();
        assert_eq!(
            labels,
            vec!["关闭", "极低", "低", "中", "高", "极高", "默认"]
        );
        assert_eq!(caps.details.thinking.source, CapabilitySource::ProviderMetadata);

        let empty = cached_meta(&[], "remote", repo::now_ms());
        let caps = resolve_with_metadata(&codex, "gpt-5.4", Some(&empty));
        assert!(caps.thinking_options.is_empty());
        assert_eq!(caps.details.thinking.state, CapabilityState::Unknown);
        assert_eq!(caps.details.thinking.source, CapabilitySource::Unknown);
        assert_eq!(caps.context_tokens, Some(400_000));
    }

    #[test]
    fn official_unmatched_models_and_vision_fallbacks() {
        let (conn, ant_id) = model(
            "anthropic",
            Protocol::Anthropic,
            "https://api.anthropic.com/v1",
            AuthMode::ApiKey,
            "claude-2.1",
        );
        let ant = for_model(&conn, &ant_id).unwrap();
        assert_eq!(ant.vision, CapabilityState::Unknown);
        assert_eq!(ant.tool_calling, CapabilityState::Unknown);
        assert_eq!(ant.temperature, CapabilityState::Unknown);
        assert_eq!(ant.details.thinking.state, CapabilityState::Unknown);
        assert!(ant.thinking_options.is_empty());

        let (conn, gem_id) = model(
            "gemini",
            Protocol::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            AuthMode::ApiKey,
            "gemini-1.5-pro",
        );
        let gem = for_model(&conn, &gem_id).unwrap();
        assert_eq!(gem.vision, CapabilityState::Unknown);
        assert_eq!(gem.tool_calling, CapabilityState::Unknown);
        assert_eq!(gem.temperature, CapabilityState::Unknown);
        assert_eq!(gem.details.thinking.state, CapabilityState::Unknown);
        assert!(gem.thinking_options.is_empty());

        let (conn, ds_id) = model(
            "deepseek",
            Protocol::OpenAiChat,
            "https://api.deepseek.com/v1",
            AuthMode::ApiKey,
            "deepseek-coder",
        );
        let ds = for_model(&conn, &ds_id).unwrap();
        assert_eq!(ds.tool_calling, CapabilityState::Unknown);
        assert_eq!(ds.temperature, CapabilityState::Unknown);
        assert_eq!(ds.details.thinking.state, CapabilityState::Unknown);
        assert!(ds.thinking_options.is_empty());

        let (conn, oa_id) = model(
            "openai",
            Protocol::OpenAiChat,
            "https://api.openai.com/v1",
            AuthMode::ApiKey,
            "gpt-3.5-turbo",
        );
        let oa = for_model(&conn, &oa_id).unwrap();
        assert_eq!(oa.tool_calling, CapabilityState::Unknown);
        assert_eq!(oa.temperature, CapabilityState::Unknown);
        assert_eq!(oa.details.thinking.state, CapabilityState::Unknown);
        assert!(oa.thinking_options.is_empty());

        // Codex OAuth against a non-official endpoint is treated as a custom gateway.
        let (conn, custom_codex_id) = model(
            "custom-codex",
            Protocol::OpenAiResponses,
            "https://custom.example/v1",
            AuthMode::CodexOAuth,
            "gpt-5.4",
        );
        let custom_codex = for_model(&conn, &custom_codex_id).unwrap();
        assert_eq!(custom_codex.system_instruction, CapabilityState::Unknown);
        assert_eq!(custom_codex.tool_calling, CapabilityState::Unknown);
        assert_eq!(custom_codex.vision, CapabilityState::Unknown);

        // Optional requested thinking settings are accepted without validation.
        validate_thinking(&conn, &custom_codex_id, None).unwrap();
        let cache = ModelMetaCache::new();
        validate_thinking_with_caches(&conn, &cache, &custom_codex_id, None).unwrap();
    }

    #[test]
    fn catalog_enrichment_covers_supported_unsupported_and_none_fields() {
        let gateway = provider_record(
            Protocol::OpenAiChat,
            "https://gateway.example/v1",
            None,
            AuthMode::ApiKey,
        );

        // Catalog entry with every optional flag unset leaves Unknown defaults untouched.
        let empty = catalog_hit("custom", "custom-model");
        let caps = resolve_with_sources(&gateway, "custom-model", None, Some(&empty));
        assert_eq!(caps.tool_calling, CapabilityState::Unknown);
        assert_eq!(caps.vision, CapabilityState::Unknown);
        assert_eq!(caps.temperature, CapabilityState::Unknown);
        assert_eq!(caps.details.thinking.state, CapabilityState::Unknown);

        // Official provider with known tool rules ignores catalog overrides for tool calling.
        let official = provider_record(
            Protocol::OpenAiResponses,
            "https://api.openai.com/v1",
            Some("openai"),
            AuthMode::ApiKey,
        );
        let mut catalog_tool = catalog_hit("openai", "gpt-4o");
        catalog_tool.tool_call = Some(false);
        let caps = resolve_with_sources(&official, "gpt-4o", None, Some(&catalog_tool));
        assert_eq!(caps.tool_calling, CapabilityState::Supported);
        assert_eq!(caps.details.tool_calling.source, CapabilitySource::OfficialRule);

        // Supported vision + false temperature + false reasoning.
        let mut supported = catalog_hit("custom", "custom-model");
        supported.tool_call = Some(true);
        supported.vision = Some(true);
        supported.temperature = Some(false);
        supported.reasoning = Some(false);
        supported.context_tokens = Some(320_000);
        supported.max_input_tokens = Some(100_000);
        supported.max_output_tokens = Some(16_000);
        let caps = resolve_with_sources(&gateway, "custom-model", None, Some(&supported));
        assert_eq!(caps.tool_calling, CapabilityState::Supported);
        assert_eq!(caps.vision, CapabilityState::Supported);
        assert_eq!(caps.temperature, CapabilityState::Unsupported);
        assert_eq!(caps.details.thinking.state, CapabilityState::Unsupported);
        assert_eq!(caps.context_tokens, Some(320_000));
        assert_eq!(caps.max_input_tokens, Some(100_000));
        assert_eq!(caps.max_output_tokens, Some(16_000));
        assert_eq!(caps.details.vision.source, CapabilitySource::ThirdPartyCatalog);
        assert_eq!(caps.details.temperature.source, CapabilitySource::ThirdPartyCatalog);

        // Unsupported vision branch.
        let mut no_vision = catalog_hit("custom", "custom-model");
        no_vision.vision = Some(false);
        let caps = resolve_with_sources(&gateway, "custom-model", None, Some(&no_vision));
        assert_eq!(caps.vision, CapabilityState::Unsupported);
        assert_eq!(caps.details.vision.source, CapabilitySource::ThirdPartyCatalog);
    }

    #[test]
    fn catalog_reasoning_defaults_cover_protocols_and_empty_option_models() {
        let mut reasoning = catalog_hit("custom", "gpt-5.4");
        reasoning.reasoning = Some(true);

        let openai_gateway = provider_record(
            Protocol::OpenAiChat,
            "https://gateway.example/v1",
            None,
            AuthMode::ApiKey,
        );
        let caps = resolve_with_sources(&openai_gateway, "gpt-5.4", None, Some(&reasoning));
        assert_eq!(caps.details.thinking.state, CapabilityState::Supported);
        assert_eq!(caps.thinking_options.len(), 4);
        assert_eq!(
            caps.thinking_options[3].label,
            "极高"
        );

        // Non-GPT-5 OpenAI catalog reasoning model uses three levels.
        let mut plain_reasoning = catalog_hit("custom", "custom-model");
        plain_reasoning.reasoning = Some(true);
        let caps = resolve_with_sources(&openai_gateway, "custom-model", None, Some(&plain_reasoning));
        assert_eq!(caps.thinking_options.len(), 3);

        // Models whose catalog reasoning has no configurable levels keep empty options.
        let mut reasoner = catalog_hit("custom", "deepseek-reasoner");
        reasoner.reasoning = Some(true);
        let caps = resolve_with_sources(&openai_gateway, "deepseek-reasoner", None, Some(&reasoner));
        assert_eq!(caps.details.thinking.state, CapabilityState::Supported);
        assert!(caps.thinking_options.is_empty());
        assert_eq!(caps.details.thinking.source, CapabilitySource::ThirdPartyCatalog);

        let mut qwq = catalog_hit("custom", "qwq-32b");
        qwq.reasoning = Some(true);
        let caps = resolve_with_sources(&openai_gateway, "qwq-32b", None, Some(&qwq));
        assert!(caps.thinking_options.is_empty());

        // Anthropic adaptive vs budget defaults.
        let anthropic_gateway = provider_record(
            Protocol::Anthropic,
            "https://gateway.example/v1",
            None,
            AuthMode::ApiKey,
        );
        let mut adaptive = catalog_hit("custom", "claude-sonnet-4-5");
        adaptive.reasoning = Some(true);
        let caps = resolve_with_sources(&anthropic_gateway, "claude-sonnet-4-5", None, Some(&adaptive));
        assert_eq!(caps.thinking_options.len(), 3);
        assert!(matches!(
            caps.thinking_options[0].setting,
            ThinkingSetting::Effort { .. }
        ));
        let mut budget = catalog_hit("custom", "claude-sonnet-4");
        budget.reasoning = Some(true);
        let caps = resolve_with_sources(&anthropic_gateway, "claude-sonnet-4", None, Some(&budget));
        assert_eq!(caps.thinking_options.len(), 4);
        assert!(matches!(
            caps.thinking_options[0].setting,
            ThinkingSetting::Budget { tokens: 2048 }
        ));

        // Gemini 3 level defaults vs Gemini 2.5 budget defaults.
        let gemini_gateway = provider_record(
            Protocol::Gemini,
            "https://gateway.example/v1",
            None,
            AuthMode::ApiKey,
        );
        let mut gemini3 = catalog_hit("custom", "gemini-3-pro");
        gemini3.reasoning = Some(true);
        let caps = resolve_with_sources(&gemini_gateway, "gemini-3-pro", None, Some(&gemini3));
        assert_eq!(caps.thinking_options.len(), 4);
        assert!(matches!(
            caps.thinking_options[0].setting,
            ThinkingSetting::Level { .. }
        ));
        assert_eq!(caps.thinking_options[0].label, "极低");
        assert_eq!(caps.thinking_options[1].label, "低");
        assert_eq!(caps.thinking_options[2].label, "中");
        assert_eq!(caps.thinking_options[3].label, "高");

        let mut gemini3_custom = catalog_hit("custom", "gemini-3.5-flash");
        gemini3_custom.reasoning = Some(true);
        let caps = resolve_with_sources(
            &gemini_gateway,
            "gemini-3.5-flash",
            None,
            Some(&gemini3_custom),
        );
        assert!(matches!(
            caps.thinking_options[0].setting,
            ThinkingSetting::Level { .. }
        ));

        let mut gemini25 = catalog_hit("custom", "gemini-2.5-pro");
        gemini25.reasoning = Some(true);
        let caps = resolve_with_sources(&gemini_gateway, "gemini-2.5-pro", None, Some(&gemini25));
        assert_eq!(caps.thinking_options.len(), 4);
        assert!(matches!(
            caps.thinking_options[0].setting,
            ThinkingSetting::Budget { tokens: 1024 }
        ));
    }
}
