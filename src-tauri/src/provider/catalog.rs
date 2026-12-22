//! Third-party public model capability catalog (`models.dev/api.json`) backed by local SQLite cache.
//!
//! Safety guarantees:
//! - Only fetches public, read-only model capability metadata from `models.dev`.
//! - Never transmits API keys, OAuth tokens, conversation data, or user identifiers.
//! - Hard size cap (16 MiB) and timeout (20s) protect against malformed/oversized responses.

use crate::contract::{
    AppError, AppResult, CapabilityCatalogStatus, ErrorKind, ProviderRecord,
};
use crate::provider::capabilities::{normalize_base_url, normalize_model_id};
use crate::repo;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

pub const CATALOG_SOURCE_MODELS_DEV: &str = "models.dev";
pub const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";
const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;
const CATALOG_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelEntry {
    pub catalog_source: String,
    pub provider_key: String,
    pub model_id: String,
    pub normalized_id: String,
    pub display_name: Option<String>,
    pub tool_call: Option<bool>,
    pub vision: Option<bool>,
    pub reasoning: Option<bool>,
    pub temperature: Option<bool>,
    pub context_tokens: Option<u32>,
    pub max_input_tokens: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub fetched_at: i64,
}

#[derive(Debug, Deserialize)]
struct ModelsDevProvider {
    #[serde(default)]
    models: HashMap<String, ModelsDevModel>,
}

#[derive(Debug, Deserialize)]
struct ModelsDevModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tool_call: Option<bool>,
    #[serde(default)]
    reasoning: Option<bool>,
    #[serde(default)]
    temperature: Option<bool>,
    #[serde(default)]
    limit: Option<ModelsDevLimit>,
    #[serde(default)]
    modalities: Option<ModelsDevModalities>,
}

#[derive(Debug, Deserialize)]
struct ModelsDevLimit {
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    input: Option<u64>,
    #[serde(default)]
    output: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ModelsDevModalities {
    #[serde(default)]
    input: Vec<String>,
}

fn clamp_u32(v: Option<u64>) -> Option<u32> {
    v.and_then(|n| if n == 0 { None } else { u32::try_from(n).ok() })
}

/// Parses `models.dev/api.json` payload into normalized catalog entries.
pub fn parse_models_dev_json(raw: &str, fetched_at: i64) -> AppResult<Vec<CatalogModelEntry>> {
    let parsed: HashMap<String, ModelsDevProvider> = serde_json::from_str(raw)
        .map_err(|e| AppError::new(ErrorKind::Provider, format!("解析 models.dev 目录失败：{e}")))?;

    let mut entries = Vec::new();
    for (provider_key, prov) in parsed {
        let pkey = provider_key.trim().to_ascii_lowercase();
        if pkey.is_empty() {
            continue;
        }
        for (map_key, model) in prov.models {
            let model_id = model
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(map_key.trim())
                .to_owned();
            if model_id.is_empty() {
                continue;
            }
            let normalized_id = normalize_model_id(&model_id);
            let vision = model.modalities.as_ref().map(|m| {
                m.input
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case("image"))
            });
            let (context_tokens, max_input_tokens, max_output_tokens) = match model.limit {
                Some(lim) => (
                    clamp_u32(lim.context),
                    clamp_u32(lim.input),
                    clamp_u32(lim.output),
                ),
                None => (None, None, None),
            };
            entries.push(CatalogModelEntry {
                catalog_source: CATALOG_SOURCE_MODELS_DEV.to_owned(),
                provider_key: pkey.clone(),
                model_id,
                normalized_id,
                display_name: model.name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
                tool_call: model.tool_call,
                vision,
                reasoning: model.reasoning,
                temperature: model.temperature,
                context_tokens,
                max_input_tokens,
                max_output_tokens,
                fetched_at,
            });
        }
    }
    Ok(entries)
}

/// Fetches the public `models.dev/api.json` catalog without any user credentials.
pub async fn fetch_models_dev(http: &reqwest::Client) -> AppResult<Vec<CatalogModelEntry>> {
    let resp = http
        .get(MODELS_DEV_API_URL)
        .timeout(CATALOG_TIMEOUT)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| AppError::new(ErrorKind::Network, format!("拉取 models.dev 目录失败：{e}")))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("models.dev 返回异常状态码：HTTP {}", status.as_u16()),
        ));
    }

    if let Some(len) = resp.content_length() {
        if len as usize > MAX_CATALOG_BYTES {
            return Err(AppError::new(
                ErrorKind::Provider,
                "models.dev 目录响应超出 16 MiB 安全上限",
            ));
        }
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AppError::new(ErrorKind::Network, format!("读取 models.dev 目录失败：{e}")))?;
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(AppError::new(
            ErrorKind::Provider,
            "models.dev 目录响应超出 16 MiB 安全上限",
        ));
    }

    let text = std::str::from_utf8(&bytes)
        .map_err(|_| AppError::new(ErrorKind::Provider, "models.dev 目录编码无效"))?;
    parse_models_dev_json(text, repo::now_ms())
}

fn opt_bool_to_int(v: Option<bool>) -> Option<i64> {
    v.map(|b| if b { 1 } else { 0 })
}

fn opt_int_to_bool(v: Option<i64>) -> Option<bool> {
    v.map(|n| n != 0)
}

/// Replaces all cached rows for `source` atomically in SQLite.
pub fn replace_catalog(
    conn: &Connection,
    source: &str,
    entries: &[CatalogModelEntry],
) -> AppResult<u32> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM model_capability_catalog WHERE catalog_source = ?1",
        [source],
    )?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO model_capability_catalog (
                catalog_source, provider_key, model_id, normalized_id, display_name,
                tool_call, vision, reasoning, temperature, context_tokens,
                max_input_tokens, max_output_tokens, fetched_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        for e in entries {
            stmt.execute(params![
                source,
                e.provider_key,
                e.model_id,
                e.normalized_id,
                e.display_name,
                opt_bool_to_int(e.tool_call),
                opt_bool_to_int(e.vision),
                opt_bool_to_int(e.reasoning),
                opt_bool_to_int(e.temperature),
                e.context_tokens.map(i64::from),
                e.max_input_tokens.map(i64::from),
                e.max_output_tokens.map(i64::from),
                e.fetched_at,
            ])?;
        }
    }
    tx.commit()?;
    Ok(u32::try_from(entries.len()).unwrap_or(u32::MAX))
}

pub fn catalog_status(conn: &Connection, source: &str) -> AppResult<CapabilityCatalogStatus> {
    let (count, last_synced): (i64, Option<i64>) = conn.query_row(
        "SELECT COUNT(*), MAX(fetched_at)
         FROM model_capability_catalog
         WHERE catalog_source = ?1",
        [source],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(CapabilityCatalogStatus {
        source: source.to_owned(),
        entry_count: u32::try_from(count.max(0)).unwrap_or(u32::MAX),
        last_synced_at: last_synced,
    })
}

fn entry_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CatalogModelEntry> {
    Ok(CatalogModelEntry {
        catalog_source: r.get(0)?,
        provider_key: r.get(1)?,
        model_id: r.get(2)?,
        normalized_id: r.get(3)?,
        display_name: r.get(4)?,
        tool_call: opt_int_to_bool(r.get(5)?),
        vision: opt_int_to_bool(r.get(6)?),
        reasoning: opt_int_to_bool(r.get(7)?),
        temperature: opt_int_to_bool(r.get(8)?),
        context_tokens: r.get::<_, Option<i64>>(9)?.and_then(|v| u32::try_from(v).ok()),
        max_input_tokens: r.get::<_, Option<i64>>(10)?.and_then(|v| u32::try_from(v).ok()),
        max_output_tokens: r.get::<_, Option<i64>>(11)?.and_then(|v| u32::try_from(v).ok()),
        fetched_at: r.get(12)?,
    })
}

fn preferred_provider_keys(provider: &ProviderRecord) -> Vec<&'static str> {
    let base = normalize_base_url(&provider.base_url);
    let mut keys = Vec::new();
    match provider.preset_id.as_deref() {
        Some("openai") => keys.push("openai"),
        Some("anthropic") => keys.push("anthropic"),
        Some("gemini") => keys.push("google"),
        Some("deepseek") => keys.push("deepseek"),
        Some("openrouter") => keys.push("openrouter"),
        Some("groq") => keys.push("groq"),
        Some("xai") => keys.push("xai"),
        Some("mistral") => keys.push("mistral"),
        Some("moonshot") => {
            keys.push("moonshotai");
            keys.push("moonshotai-cn");
        }
        Some("zhipu") => {
            keys.push("zhipuai");
            keys.push("zhipuai-coding-plan");
        }
        Some("qwen") | Some("dashscope") => {
            keys.push("alibaba");
            keys.push("alibaba-cn");
        }
        Some("volcengine") => {
            keys.push("volcengine");
            keys.push("ark");
            keys.push("byteplus");
        }
        Some("siliconflow") => {
            keys.push("siliconflow");
            keys.push("siliconflow-cn");
        }
        _ => {}
    }
    if base.contains("api.openai.com") || base.contains("chatgpt.com/backend-api/codex") {
        keys.push("openai");
    } else if base.contains("api.anthropic.com") {
        keys.push("anthropic");
    } else if base.contains("generativelanguage.googleapis.com") {
        keys.push("google");
    } else if base.contains("api.deepseek.com") {
        keys.push("deepseek");
    } else if base.contains("openrouter.ai") {
        keys.push("openrouter");
    } else if base.contains("volces.com") {
        keys.push("volcengine");
    } else if base.contains("siliconflow.cn") || base.contains("siliconflow.com") {
        keys.push("siliconflow");
    } else if base.contains("bigmodel.cn") {
        keys.push("zhipuai");
    } else if base.contains("moonshot.cn") || base.contains("moonshot.ai") {
        keys.push("moonshotai");
    } else if base.contains("dashscope.aliyuncs.com") {
        keys.push("alibaba");
    }
    keys
}

/// Converts minor-version separators between digits (`4.5` <-> `4-5`) so gateway/OpenRouter
/// IDs like `claude-sonnet-4.5` still match upstream `claude-sonnet-4-5` entries.
fn swap_digit_separators(id: &str, from: char, to: char) -> String {
    let chars: Vec<char> = id.chars().collect();
    let mut out = String::with_capacity(id.len());
    for (i, &ch) in chars.iter().enumerate() {
        if ch == from
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
        {
            out.push(to);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Looks up a model in the persisted local third-party catalog.
/// Checks exact `(provider_key, model_id)` / `(provider_key, normalized_id)` first,
/// then falls back to `normalized_id` across canonical upstream providers for gateways.
pub fn lookup_model(
    conn: &Connection,
    provider: &ProviderRecord,
    remote_model_id: &str,
) -> AppResult<Option<CatalogModelEntry>> {
    let raw_trimmed = remote_model_id.trim();
    if raw_trimmed.is_empty() {
        return Ok(None);
    }
    let normalized = normalize_model_id(raw_trimmed);
    let stripped = normalized.rsplit('/').next().unwrap_or(&normalized);
    let alt_hyphen = swap_digit_separators(stripped, '.', '-');
    let alt_dot = swap_digit_separators(stripped, '-', '.');
    let preferred = preferred_provider_keys(provider);

    for pkey in &preferred {
        if let Some(hit) = conn
            .query_row(
                "SELECT catalog_source, provider_key, model_id, normalized_id, display_name,
                        tool_call, vision, reasoning, temperature, context_tokens,
                        max_input_tokens, max_output_tokens, fetched_at
                 FROM model_capability_catalog
                 WHERE catalog_source = ?1 AND provider_key = ?2
                   AND (model_id = ?3 OR normalized_id IN (?4, ?5, ?6, ?7))
                 LIMIT 1",
                params![
                    CATALOG_SOURCE_MODELS_DEV,
                    pkey,
                    raw_trimmed,
                    normalized,
                    stripped,
                    alt_hyphen,
                    alt_dot
                ],
                entry_from_row,
            )
            .optional()?
        {
            return Ok(Some(hit));
        }
    }

    // Fallback by normalized ID (including stripped `<vendor>/<model>` suffix for gateways),
    // prioritizing canonical upstream providers.
    let fallback = conn
        .query_row(
            "SELECT catalog_source, provider_key, model_id, normalized_id, display_name,
                    tool_call, vision, reasoning, temperature, context_tokens,
                    max_input_tokens, max_output_tokens, fetched_at
             FROM model_capability_catalog
             WHERE catalog_source = ?1
               AND (model_id = ?2 OR normalized_id IN (?3, ?4, ?5, ?6))
             ORDER BY CASE provider_key
               WHEN 'openai' THEN 0
               WHEN 'anthropic' THEN 1
               WHEN 'google' THEN 2
               WHEN 'deepseek' THEN 3
               WHEN 'openrouter' THEN 4
               ELSE 10
             END ASC, fetched_at DESC
             LIMIT 1",
            params![
                CATALOG_SOURCE_MODELS_DEV,
                raw_trimmed,
                normalized,
                stripped,
                alt_hyphen,
                alt_dot
            ],
            entry_from_row,
        )
        .optional()?;
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AuthMode, Protocol};
    use crate::db;

    fn sample_provider(preset: Option<&str>, base_url: &str) -> ProviderRecord {
        ProviderRecord {
            id: "prov-1".into(),
            name: "Test".into(),
            protocol: Protocol::OpenAiChat,
            base_url: base_url.into(),
            preset_id: preset.map(str::to_owned),
            enabled: true,
            auth_mode: AuthMode::ApiKey,
            account_meta: None,
            created_at: 1,
        }
    }

    #[test]
    fn parses_stores_and_looks_up_models_dev_entries() {
        let fixture = r#"{
          "openai": {
            "models": {
              "gpt-4.1": {
                "id": "gpt-4.1",
                "name": "GPT-4.1",
                "tool_call": true,
                "reasoning": false,
                "temperature": true,
                "limit": { "context": 1047576, "input": 1047576, "output": 32768 },
                "modalities": { "input": ["text", "image"] }
              }
            }
          },
          "anthropic": {
            "models": {
              "claude-sonnet-4-5": {
                "id": "claude-sonnet-4-5",
                "name": "Claude Sonnet 4.5",
                "tool_call": true,
                "reasoning": true,
                "temperature": true,
                "limit": { "context": 200000, "output": 64000 },
                "modalities": { "input": ["text", "image", "pdf"] }
              }
            }
          }
        }"#;

        let entries = parse_models_dev_json(fixture, 1_700_000_000_000).unwrap();
        assert_eq!(entries.len(), 2);

        let dir = std::env::temp_dir().join(format!("mc-cat-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir.join("test.db")).unwrap();

        let count = replace_catalog(&conn, CATALOG_SOURCE_MODELS_DEV, &entries).unwrap();
        assert_eq!(count, 2);

        let status = catalog_status(&conn, CATALOG_SOURCE_MODELS_DEV).unwrap();
        assert_eq!(status.entry_count, 2);
        assert_eq!(status.last_synced_at, Some(1_700_000_000_000));

        // Direct provider match
        let oa = sample_provider(Some("openai"), "https://api.openai.com/v1");
        let hit = lookup_model(&conn, &oa, "gpt-4.1").unwrap().unwrap();
        assert_eq!(hit.tool_call, Some(true));
        assert_eq!(hit.vision, Some(true));
        assert_eq!(hit.context_tokens, Some(1_047_576));
        assert_eq!(hit.max_output_tokens, Some(32_768));

        // Custom gateway fallback by normalized ID
        let gw = sample_provider(None, "https://my-gateway.local/v1");
        let gw_hit = lookup_model(&conn, &gw, "anthropic/claude-sonnet-4-5")
            .unwrap()
            .unwrap();
        assert_eq!(gw_hit.provider_key, "anthropic");
        assert_eq!(gw_hit.tool_call, Some(true));
        assert_eq!(gw_hit.reasoning, Some(true));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
