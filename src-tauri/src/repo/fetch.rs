//! `fetch_providers` table and `web.fetch.pipeline.v1` settings persistence.
//! API keys and tokens are NEVER stored in SQLite; only `credential_ref` pointing into
//! `CredentialStore` is persisted here.

use super::{expect_affected, new_id, non_empty, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, AuthMode, FetchCostTier, FetchPaidFallbackPolicy, FetchPipelineConfig,
    FetchPipelineStep, FetchProviderCreateInput, FetchProviderInfo, FetchProviderKind,
    FetchProviderUpdateInput, FetchStepTarget, FetchTestStatus, ProviderRecord, SearchProviderKind,
};
use crate::repo::settings;
use crate::tools::web_fetch_net::is_local_or_private_url;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashSet;
use url::Url;

const MAX_NAME_CHARS: usize = 64;
const MAX_BASE_URL_CHARS: usize = 512;
const MAX_ACCOUNT_ID_CHARS: usize = 64;
const MAX_ERROR_CHARS: usize = 240;
const MAX_STEP_ID_CHARS: usize = 64;

pub const LOCAL_HTTP_STEP_ID: &str = "local-http";
pub const LOCAL_BROWSER_STEP_ID: &str = "local-browser";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchProviderRecord {
    pub id: String,
    pub kind: FetchProviderKind,
    pub name: String,
    pub base_url: Option<String>,
    pub account_id: Option<String>,
    pub auth_optional: bool,
    pub revision: u32,
    pub credential_ref: String,
    pub last_test_at: Option<i64>,
    pub last_test_status: Option<FetchTestStatus>,
    pub last_test_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl FetchProviderRecord {
    pub fn cost_tier(&self, has_key: bool) -> FetchCostTier {
        cost_tier_for_record(self, has_key)
    }

    pub fn into_info(self, has_key: bool) -> FetchProviderInfo {
        let cost_tier = self.cost_tier(has_key);
        FetchProviderInfo {
            id: self.id,
            kind: self.kind,
            name: self.name,
            base_url: self.base_url,
            account_id: self.account_id,
            auth_optional: self.auth_optional,
            revision: self.revision,
            has_key,
            cost_tier,
            last_test_at: self.last_test_at,
            last_test_status: self.last_test_status,
            last_test_error: self.last_test_error,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

const COLS: &str = "id, kind, name, base_url, account_id, auth_optional, revision, credential_ref, last_test_at, last_test_status, last_test_error, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<FetchProviderRecord> {
    let status: Option<String> = row.get(9)?;
    let last_test_status = status
        .map(|s| {
            s.parse::<FetchTestStatus>().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    9,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })
        .transpose()?;
    let auth_optional_int: i64 = row.get(5)?;
    Ok(FetchProviderRecord {
        id: row.get(0)?,
        kind: text_enum_col(row, 1)?,
        name: row.get(2)?,
        base_url: row.get(3)?,
        account_id: row.get(4)?,
        auth_optional: auth_optional_int != 0,
        revision: row.get(6)?,
        credential_ref: row.get(7)?,
        last_test_at: row.get(8)?,
        last_test_status,
        last_test_error: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

pub fn credential_ref_for(kind: FetchProviderKind, id: &str) -> String {
    format!("musecanvas:fetch:{}:{id}", kind.as_str())
}

pub fn cost_tier_for_record(rec: &FetchProviderRecord, has_key: bool) -> FetchCostTier {
    match rec.kind {
        FetchProviderKind::Firecrawl => {
            if rec
                .base_url
                .as_deref()
                .is_some_and(is_local_or_private_url)
            {
                FetchCostTier::FreeLocal
            } else {
                FetchCostTier::PaidApi
            }
        }
        FetchProviderKind::Crawl4ai => {
            if rec
                .base_url
                .as_deref()
                .is_some_and(is_local_or_private_url)
            {
                FetchCostTier::FreeLocal
            } else {
                FetchCostTier::PaidApi
            }
        }
        FetchProviderKind::Jina => {
            if rec.auth_optional && !has_key {
                FetchCostTier::FreeRemote
            } else {
                FetchCostTier::PaidApi
            }
        }
        FetchProviderKind::Cloudflare
        | FetchProviderKind::Tavily
        | FetchProviderKind::Exa
        | FetchProviderKind::Zhipu
        | FetchProviderKind::Unifuncs
        | FetchProviderKind::Spider
        | FetchProviderKind::Olostep
        | FetchProviderKind::Parallel => FetchCostTier::PaidApi,
    }
}

pub fn kind_allows_custom_base_url(kind: FetchProviderKind) -> bool {
    matches!(
        kind,
        FetchProviderKind::Firecrawl | FetchProviderKind::Crawl4ai
    )
}

pub fn kind_requires_base_url(kind: FetchProviderKind) -> bool {
    matches!(kind, FetchProviderKind::Crawl4ai)
}

pub fn kind_requires_account_id(kind: FetchProviderKind) -> bool {
    matches!(kind, FetchProviderKind::Cloudflare)
}

pub fn kind_allows_optional_auth(kind: FetchProviderKind, base_url: Option<&str>) -> bool {
    match kind {
        FetchProviderKind::Jina | FetchProviderKind::Crawl4ai => true,
        FetchProviderKind::Firecrawl => base_url.is_some_and(is_local_or_private_url),
        _ => false,
    }
}

pub fn detect_model_reuse_kind(rec: &ProviderRecord) -> Option<FetchProviderKind> {
    if rec.auth_mode != AuthMode::ApiKey {
        return None;
    }
    if rec.preset_id.as_deref() == Some("zhipu") {
        return Some(FetchProviderKind::Zhipu);
    }
    let parsed = Url::parse(&rec.base_url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "open.bigmodel.cn" || host.ends_with(".bigmodel.cn") {
        return Some(FetchProviderKind::Zhipu);
    }
    None
}

pub fn detect_search_reuse_kind(kind: SearchProviderKind) -> Option<FetchProviderKind> {
    match kind {
        SearchProviderKind::Tavily => Some(FetchProviderKind::Tavily),
        SearchProviderKind::Exa => Some(FetchProviderKind::Exa),
        SearchProviderKind::Brave => None,
    }
}

fn validate_name(name: &str) -> AppResult<String> {
    let trimmed = non_empty(name, "name")?;
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::invalid(
            "fetch provider name must be at most 64 characters",
        ));
    }
    Ok(trimmed)
}

pub fn validate_base_url(kind: FetchProviderKind, raw: Option<&str>) -> AppResult<Option<String>> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        None => {
            if kind_requires_base_url(kind) {
                return Err(AppError::invalid(format!(
                    "{} 需要填写服务地址 (Base URL)",
                    kind.as_str()
                )));
            }
            Ok(None)
        }
        Some(value) => {
            if !kind_allows_custom_base_url(kind) {
                return Err(AppError::invalid(format!(
                    "{} 使用固定官方端点，不支持自定义 Base URL",
                    kind.as_str()
                )));
            }
            if value.len() > MAX_BASE_URL_CHARS || value.chars().any(char::is_control) {
                return Err(AppError::invalid("Base URL 长度超限或包含非法控制字符"));
            }
            let url = Url::parse(value).map_err(|_| AppError::invalid("Base URL 格式无效"))?;
            if !matches!(url.scheme(), "http" | "https") {
                return Err(AppError::invalid("Base URL 仅支持 http 或 https 协议"));
            }
            if !url.username().is_empty() || url.password().is_some() {
                return Err(AppError::invalid("Base URL 不允许包含用户名或密码凭据"));
            }
            if url.host_str().is_none_or(str::is_empty) {
                return Err(AppError::invalid("Base URL 缺少有效主机名"));
            }
            let normalized = value.trim_end_matches('/').to_owned();
            Ok(Some(normalized))
        }
    }
}

pub fn validate_account_id(
    kind: FetchProviderKind,
    raw: Option<&str>,
) -> AppResult<Option<String>> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        None => {
            if kind_requires_account_id(kind) {
                return Err(AppError::invalid(
                    "Cloudflare Browser Rendering 需要填写 Account ID",
                ));
            }
            Ok(None)
        }
        Some(value) => {
            if !kind_requires_account_id(kind) {
                return Err(AppError::invalid(format!(
                    "{} 不需要 Account ID",
                    kind.as_str()
                )));
            }
            if value.len() > MAX_ACCOUNT_ID_CHARS
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(AppError::invalid(
                    "Account ID 仅允许字母、数字、下划线和短横线（1-64 字符）",
                ));
            }
            Ok(Some(value.to_owned()))
        }
    }
}

pub fn list(conn: &Connection) -> AppResult<Vec<FetchProviderRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM fetch_providers ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<FetchProviderRecord> {
    Ok(conn.query_row(
        &format!("SELECT {COLS} FROM fetch_providers WHERE id = ?1"),
        [id],
        from_row,
    )?)
}

pub fn find(conn: &Connection, id: &str) -> AppResult<Option<FetchProviderRecord>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM fetch_providers WHERE id = ?1"),
            [id],
            from_row,
        )
        .optional()?)
}

pub fn create(
    conn: &Connection,
    input: &FetchProviderCreateInput,
) -> AppResult<FetchProviderRecord> {
    let id = new_id();
    let name = validate_name(&input.name)?;
    let base_url = validate_base_url(input.kind, input.base_url.as_deref())?;
    let account_id = validate_account_id(input.kind, input.account_id.as_deref())?;
    let auth_optional = input.auth_optional;
    if auth_optional && !kind_allows_optional_auth(input.kind, base_url.as_deref()) {
        return Err(AppError::invalid(format!(
            "{} 必须配置 API Key / Token，不支持无密钥模式",
            input.kind.as_str()
        )));
    }
    let now = now_ms();
    let credential_ref = credential_ref_for(input.kind, &id);
    let rec = FetchProviderRecord {
        id,
        kind: input.kind,
        name,
        base_url,
        account_id,
        auth_optional,
        revision: 1,
        credential_ref,
        last_test_at: None,
        last_test_status: None,
        last_test_error: None,
        created_at: now,
        updated_at: now,
    };
    conn.execute(
        "INSERT INTO fetch_providers
         (id, kind, name, base_url, account_id, auth_optional, revision, credential_ref, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            rec.id,
            rec.kind.as_str(),
            rec.name,
            rec.base_url,
            rec.account_id,
            if rec.auth_optional { 1_i64 } else { 0_i64 },
            rec.revision,
            rec.credential_ref,
            rec.created_at,
            rec.updated_at,
        ],
    )?;
    Ok(rec)
}

pub fn update(
    conn: &Connection,
    input: &FetchProviderUpdateInput,
) -> AppResult<FetchProviderRecord> {
    let mut rec = get(conn, &input.id)?;
    if let Some(ref name) = input.name {
        rec.name = validate_name(name)?;
    }
    if input.clear_base_url {
        rec.base_url = validate_base_url(rec.kind, None)?;
    } else if let Some(ref url) = input.base_url {
        rec.base_url = validate_base_url(rec.kind, Some(url))?;
    }
    if input.clear_account_id {
        rec.account_id = validate_account_id(rec.kind, None)?;
    } else if let Some(ref acc) = input.account_id {
        rec.account_id = validate_account_id(rec.kind, Some(acc))?;
    }
    if let Some(opt) = input.auth_optional {
        rec.auth_optional = opt;
    }
    if rec.auth_optional && !kind_allows_optional_auth(rec.kind, rec.base_url.as_deref()) {
        return Err(AppError::invalid(format!(
            "{} 当前配置必须使用 API Key / Token，不支持无密钥模式",
            rec.kind.as_str()
        )));
    }
    let now = now_ms();
    let n = conn.execute(
        "UPDATE fetch_providers
         SET name = ?1, base_url = ?2, account_id = ?3, auth_optional = ?4, revision = revision + 1, updated_at = ?5
         WHERE id = ?6",
        params![
            rec.name,
            rec.base_url,
            rec.account_id,
            if rec.auth_optional { 1_i64 } else { 0_i64 },
            now,
            rec.id,
        ],
    )?;
    expect_affected(n, "fetch provider", &rec.id)?;
    get(conn, &rec.id)
}

pub fn bump_revision(conn: &Connection, id: &str) -> AppResult<FetchProviderRecord> {
    let now = now_ms();
    let n = conn.execute(
        "UPDATE fetch_providers SET revision = revision + 1, updated_at = ?1 WHERE id = ?2",
        params![now, id],
    )?;
    expect_affected(n, "fetch provider", id)?;
    get(conn, id)
}

pub fn record_test_result(
    conn: &Connection,
    id: &str,
    status: FetchTestStatus,
    error: Option<&str>,
) -> AppResult<FetchProviderRecord> {
    let now = now_ms();
    let sanitized = error.map(|msg| {
        msg.chars()
            .filter(|c| !c.is_control())
            .take(MAX_ERROR_CHARS)
            .collect::<String>()
    });
    let n = conn.execute(
        "UPDATE fetch_providers
         SET last_test_at = ?1, last_test_status = ?2, last_test_error = ?3, updated_at = ?1
         WHERE id = ?4",
        params![now, status.as_str(), sanitized, id],
    )?;
    expect_affected(n, "fetch provider", id)?;
    get(conn, id)
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM fetch_providers WHERE id = ?1", [id])?;
    expect_affected(n, "fetch provider", id)
}

pub fn default_step_id_for_target(target: &FetchStepTarget) -> String {
    match target {
        FetchStepTarget::LocalHttp => LOCAL_HTTP_STEP_ID.to_owned(),
        FetchStepTarget::LocalBrowser => LOCAL_BROWSER_STEP_ID.to_owned(),
        FetchStepTarget::ReusedModelProvider { provider_id, .. } => {
            format!("model-{provider_id}")
        }
        FetchStepTarget::ReusedSearchProvider {
            search_provider_id, ..
        } => format!("search-{search_provider_id}"),
        FetchStepTarget::FetchProvider { fetch_provider_id } => {
            format!("fetch-{fetch_provider_id}")
        }
    }
}

fn validate_step_id(id: &str) -> AppResult<String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_STEP_ID_CHARS
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(AppError::invalid(
            "抓取链路步骤 ID 无效（仅允许 1-64 位字母、数字、下划线与短横线）",
        ));
    }
    Ok(trimmed.to_owned())
}

fn normalize_pipeline_config(mut config: FetchPipelineConfig) -> AppResult<FetchPipelineConfig> {
    let mut seen_ids = HashSet::new();
    let mut seen_targets = HashSet::new();
    let mut cleaned = Vec::with_capacity(config.steps.len().saturating_add(2));

    for step in config.steps.drain(..) {
        let id = validate_step_id(&step.id)?;
        if !seen_targets.insert(step.target.clone()) {
            continue;
        }
        let final_id = if seen_ids.insert(id.clone()) {
            id
        } else {
            let fallback = default_step_id_for_target(&step.target);
            if !seen_ids.insert(fallback.clone()) {
                continue;
            }
            fallback
        };
        cleaned.push(FetchPipelineStep {
            id: final_id,
            target: step.target,
            enabled: step.enabled,
        });
    }

    // Built-in local engines always remain present in the pipeline (can be disabled, never lost).
    if !seen_targets.contains(&FetchStepTarget::LocalHttp) {
        cleaned.insert(
            0,
            FetchPipelineStep {
                id: LOCAL_HTTP_STEP_ID.to_owned(),
                target: FetchStepTarget::LocalHttp,
                enabled: true,
            },
        );
    }
    if !seen_targets.contains(&FetchStepTarget::LocalBrowser) {
        let insert_pos = cleaned
            .iter()
            .position(|s| matches!(s.target, FetchStepTarget::LocalHttp))
            .map(|i| i + 1)
            .unwrap_or(0);
        cleaned.insert(
            insert_pos,
            FetchPipelineStep {
                id: LOCAL_BROWSER_STEP_ID.to_owned(),
                target: FetchStepTarget::LocalBrowser,
                enabled: true,
            },
        );
    }

    config.steps = cleaned;
    Ok(config)
}

/// Pure read of `web.fetch.pipeline.v1` with default fallback.
pub fn get_pipeline_config(conn: &Connection) -> AppResult<FetchPipelineConfig> {
    let raw = settings::get(conn, settings::KEY_WEB_FETCH_PIPELINE)?;
    let parsed = match raw {
        Some(text) => serde_json::from_str::<FetchPipelineConfig>(&text)
            .unwrap_or_else(|_| FetchPipelineConfig::default()),
        None => FetchPipelineConfig::default(),
    };
    normalize_pipeline_config(parsed)
}

pub fn save_pipeline_config(
    conn: &Connection,
    config: FetchPipelineConfig,
) -> AppResult<FetchPipelineConfig> {
    let normalized = normalize_pipeline_config(config)?;
    let json = serde_json::to_string(&normalized)?;
    settings::set(conn, settings::KEY_WEB_FETCH_PIPELINE, &json)?;
    Ok(normalized)
}

/// Appends a new target to the pipeline positioned right after all existing steps with
/// equal or lower cost tier (keeping free-first ordering by default).
pub fn append_step_by_cost_tier<F>(
    conn: &Connection,
    target: FetchStepTarget,
    new_tier: FetchCostTier,
    enabled: bool,
    resolve_tier: F,
) -> AppResult<FetchPipelineConfig>
where
    F: Fn(&FetchStepTarget) -> FetchCostTier,
{
    let mut cfg = get_pipeline_config(conn)?;
    if let Some(existing) = cfg.steps.iter_mut().find(|s| s.target == target) {
        existing.enabled = enabled;
        return save_pipeline_config(conn, cfg);
    }
    let step = FetchPipelineStep {
        id: default_step_id_for_target(&target),
        target,
        enabled,
    };
    let insert_idx = cfg
        .steps
        .iter()
        .rposition(|s| resolve_tier(&s.target) <= new_tier)
        .map(|i| i + 1)
        .unwrap_or(cfg.steps.len());
    cfg.steps.insert(insert_idx, step);
    save_pipeline_config(conn, cfg)
}

pub fn remove_steps_matching<F>(conn: &Connection, predicate: F) -> AppResult<()>
where
    F: Fn(&FetchStepTarget) -> bool,
{
    if settings::get(conn, settings::KEY_WEB_FETCH_PIPELINE)?.is_none() {
        return Ok(());
    }
    let mut cfg = get_pipeline_config(conn)?;
    let before = cfg.steps.len();
    cfg.steps.retain(|s| !predicate(&s.target));
    if cfg.steps.len() != before {
        let _ = save_pipeline_config(conn, cfg)?;
    }
    Ok(())
}

pub fn remove_steps_for_model_provider(conn: &Connection, provider_id: &str) -> AppResult<()> {
    remove_steps_matching(conn, |target| {
        matches!(
            target,
            FetchStepTarget::ReusedModelProvider { provider_id: id, .. } if id == provider_id
        )
    })
}

pub fn remove_steps_for_search_provider(
    conn: &Connection,
    search_provider_id: &str,
) -> AppResult<()> {
    remove_steps_matching(conn, |target| {
        matches!(
            target,
            FetchStepTarget::ReusedSearchProvider { search_provider_id: id, .. } if id == search_provider_id
        )
    })
}

pub fn remove_steps_for_fetch_provider(
    conn: &Connection,
    fetch_provider_id: &str,
) -> AppResult<()> {
    remove_steps_matching(conn, |target| {
        matches!(
            target,
            FetchStepTarget::FetchProvider { fetch_provider_id: id } if id == fetch_provider_id
        )
    })
}

pub fn default_paid_fallback_policy() -> FetchPaidFallbackPolicy {
    FetchPaidFallbackPolicy::AskBeforePaid
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn crud_validation_and_cost_tier_classification() {
        let conn = test_conn();

        // Crawl4AI requires base_url; local URL yields FreeLocal.
        assert!(create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Crawl4ai,
                name: "Local Crawl4AI".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            }
        )
        .is_err());

        let local_c4 = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Crawl4ai,
                name: "Local Crawl4AI".into(),
                api_key: None,
                base_url: Some("http://localhost:11235/".into()),
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(local_c4.base_url.as_deref(), Some("http://localhost:11235"));
        assert_eq!(local_c4.cost_tier(false), FetchCostTier::FreeLocal);

        // Cloudflare requires safe account_id and conservatively classifies as PaidApi.
        assert!(create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Cloudflare,
                name: "CF".into(),
                api_key: None,
                base_url: None,
                account_id: Some("../evil".into()),
                auth_optional: false,
                add_to_pipeline: true,
            }
        )
        .is_err());

        let cf = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Cloudflare,
                name: "CF Edge".into(),
                api_key: None,
                base_url: None,
                account_id: Some("acct_12345".into()),
                auth_optional: false,
                add_to_pipeline: true,
            }
        )
        .unwrap();
        assert_eq!(cf.cost_tier(true), FetchCostTier::PaidApi);

        // Jina keyless is FreeRemote; with key is PaidApi.
        let jina = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Jina,
                name: "Jina".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(jina.cost_tier(false), FetchCostTier::FreeRemote);
        assert_eq!(jina.cost_tier(true), FetchCostTier::PaidApi);

        // Official Firecrawl rejects auth_optional when no local base_url.
        assert!(create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "FC".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            }
        )
        .is_err());

        let fc = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "Firecrawl Cloud".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(fc.cost_tier(true), FetchCostTier::PaidApi);

        // Record test result and update.
        let tested = record_test_result(&conn, &fc.id, FetchTestStatus::Ok, None).unwrap();
        assert_eq!(tested.last_test_status, Some(FetchTestStatus::Ok));
        let renamed = update(
            &conn,
            &FetchProviderUpdateInput {
                id: fc.id.clone(),
                name: Some("Firecrawl Pro".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(renamed.name, "Firecrawl Pro");
        assert_eq!(renamed.revision, 2);

        assert_eq!(list(&conn).unwrap().len(), 4);
        delete(&conn, &fc.id).unwrap();
        assert_eq!(list(&conn).unwrap().len(), 3);
    }

    #[test]
    fn pipeline_defaults_cost_tier_insertion_and_cleanup() {
        let conn = test_conn();
        let def = get_pipeline_config(&conn).unwrap();
        assert_eq!(def.paid_fallback_policy, FetchPaidFallbackPolicy::AskBeforePaid);
        assert_eq!(def.steps.len(), 2);
        assert_eq!(def.steps[0].target, FetchStepTarget::LocalHttp);
        assert_eq!(def.steps[1].target, FetchStepTarget::LocalBrowser);

        // Append paid provider then reused provider; reused should land before paid!
        let tier_of = |t: &FetchStepTarget| match t {
            FetchStepTarget::LocalHttp | FetchStepTarget::LocalBrowser => FetchCostTier::FreeLocal,
            FetchStepTarget::ReusedModelProvider { .. }
            | FetchStepTarget::ReusedSearchProvider { .. } => FetchCostTier::ReusedQuota,
            FetchStepTarget::FetchProvider { .. } => FetchCostTier::PaidApi,
        };
        let _ = append_step_by_cost_tier(
            &conn,
            FetchStepTarget::FetchProvider {
                fetch_provider_id: "fp1".into(),
            },
            FetchCostTier::PaidApi,
            true,
            tier_of,
        )
        .unwrap();
        let cfg = append_step_by_cost_tier(
            &conn,
            FetchStepTarget::ReusedSearchProvider {
                search_provider_id: "sp1".into(),
                adapter_kind: FetchProviderKind::Tavily,
            },
            FetchCostTier::ReusedQuota,
            true,
            tier_of,
        )
        .unwrap();
        assert_eq!(cfg.steps.len(), 4);
        assert!(matches!(
            cfg.steps[2].target,
            FetchStepTarget::ReusedSearchProvider { .. }
        ));
        assert!(matches!(
            cfg.steps[3].target,
            FetchStepTarget::FetchProvider { .. }
        ));

        // Appending again resolves tiers of existing steps (including reused search) and
        // an existing duplicate target toggles enabled instead of inserting a new row.
        let expanded = append_step_by_cost_tier(
            &conn,
            FetchStepTarget::ReusedModelProvider {
                provider_id: "mp1".into(),
                adapter_kind: FetchProviderKind::Zhipu,
            },
            FetchCostTier::ReusedQuota,
            true,
            tier_of,
        )
        .unwrap();
        assert_eq!(expanded.steps.len(), 5);
        let toggled = append_step_by_cost_tier(
            &conn,
            FetchStepTarget::ReusedModelProvider {
                provider_id: "mp1".into(),
                adapter_kind: FetchProviderKind::Zhipu,
            },
            FetchCostTier::ReusedQuota,
            false,
            tier_of,
        )
        .unwrap();
        assert_eq!(toggled.steps.len(), 5);
        assert!(!toggled
            .steps
            .iter()
            .find(|s| matches!(s.target, FetchStepTarget::ReusedModelProvider { .. }))
            .unwrap()
            .enabled);
        remove_steps_for_model_provider(&conn, "mp1").unwrap();

        remove_steps_for_search_provider(&conn, "sp1").unwrap();
        let after = get_pipeline_config(&conn).unwrap();
        assert_eq!(after.steps.len(), 3);
    }

    fn provider_record(
        preset_id: Option<&str>,
        base_url: &str,
        auth_mode: AuthMode,
    ) -> ProviderRecord {
        ProviderRecord {
            id: "p".into(),
            preset_id: preset_id.map(str::to_owned),
            name: "Provider".into(),
            protocol: crate::contract::Protocol::OpenAiChat,
            base_url: base_url.into(),
            auth_mode,
            account_meta: None,
            enabled: true,
            created_at: 1,
        }
    }

    #[test]
    fn helper_detection_cost_tiers_and_validation_edges() {
        use crate::contract::ErrorKind;

        assert_eq!(credential_ref_for(FetchProviderKind::Jina, "abc"), "musecanvas:fetch:jina:abc");
        assert!(kind_allows_custom_base_url(FetchProviderKind::Firecrawl));
        assert!(kind_allows_custom_base_url(FetchProviderKind::Crawl4ai));
        assert!(!kind_allows_custom_base_url(FetchProviderKind::Jina));
        assert!(kind_requires_base_url(FetchProviderKind::Crawl4ai));
        assert!(!kind_requires_base_url(FetchProviderKind::Firecrawl));
        assert!(kind_requires_account_id(FetchProviderKind::Cloudflare));
        assert!(!kind_requires_account_id(FetchProviderKind::Jina));

        assert!(kind_allows_optional_auth(FetchProviderKind::Jina, None));
        assert!(kind_allows_optional_auth(FetchProviderKind::Crawl4ai, None));
        assert!(kind_allows_optional_auth(
            FetchProviderKind::Firecrawl,
            Some("http://localhost:3002")
        ));
        assert!(!kind_allows_optional_auth(
            FetchProviderKind::Firecrawl,
            Some("https://api.firecrawl.dev")
        ));
        assert!(!kind_allows_optional_auth(FetchProviderKind::Cloudflare, None));

        // Model provider reuse detection.
        assert_eq!(
            detect_model_reuse_kind(&provider_record(None, "https://api.example.com", AuthMode::CodexOAuth)),
            None
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(Some("zhipu"), "https://api.example.com", AuthMode::ApiKey)),
            Some(FetchProviderKind::Zhipu)
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(None, "not a url", AuthMode::ApiKey)),
            None
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(None, "file:///tmp/x", AuthMode::ApiKey)),
            None
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(
                None,
                "https://open.bigmodel.cn/api/paas/v4",
                AuthMode::ApiKey
            )),
            Some(FetchProviderKind::Zhipu)
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(
                None,
                "https://api.bigmodel.cn/v1",
                AuthMode::ApiKey
            )),
            Some(FetchProviderKind::Zhipu)
        );
        assert_eq!(
            detect_model_reuse_kind(&provider_record(None, "https://api.openai.com/v1", AuthMode::ApiKey)),
            None
        );

        assert_eq!(
            detect_search_reuse_kind(SearchProviderKind::Tavily),
            Some(FetchProviderKind::Tavily)
        );
        assert_eq!(
            detect_search_reuse_kind(SearchProviderKind::Exa),
            Some(FetchProviderKind::Exa)
        );
        assert_eq!(detect_search_reuse_kind(SearchProviderKind::Brave), None);

        // Name and URL validation branches.
        let conn = test_conn();
        let long_name = "n".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(
            validate_name(&long_name).unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(validate_name("   ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(
            validate_base_url(FetchProviderKind::Jina, Some("https://example.com"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let long_url = format!("http://example.com/{}", "x".repeat(MAX_BASE_URL_CHARS));
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some(&long_url))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some("http://example.com/\u{1}"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some("ftp://example.com"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some("https://user:pass@example.com"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some("https://user@example.com"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(validate_base_url(FetchProviderKind::Jina, None).unwrap(), None);
        assert_eq!(
            validate_base_url(FetchProviderKind::Firecrawl, Some("https://example.com///"))
                .unwrap()
                .as_deref(),
            Some("https://example.com")
        );

        assert_eq!(
            validate_account_id(FetchProviderKind::Cloudflare, None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_account_id(FetchProviderKind::Cloudflare, Some("bad id!"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_account_id(FetchProviderKind::Firecrawl, Some("acct"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            validate_account_id(FetchProviderKind::Cloudflare, Some(" acct_1 "))
                .unwrap(),
            Some("acct_1".to_owned())
        );

        // Cost tiers and record info.
        let crawl_local = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Crawl4ai,
                name: "Crawl local".into(),
                api_key: None,
                base_url: Some("http://localhost:11235/".into()),
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(crawl_local.cost_tier(false), FetchCostTier::FreeLocal);
        let crawl_remote = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Crawl4ai,
                name: "Crawl remote".into(),
                api_key: None,
                base_url: Some("https://crawl.example.com".into()),
                account_id: None,
                auth_optional: false,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(crawl_remote.cost_tier(true), FetchCostTier::PaidApi);
        let firecrawl_local = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "Firecrawl local".into(),
                api_key: None,
                base_url: Some("http://127.0.0.1:3002/".into()),
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert_eq!(firecrawl_local.cost_tier(false), FetchCostTier::FreeLocal);
        assert_eq!(firecrawl_local.revision, 1);
        let info = firecrawl_local.clone().into_info(true);
        assert!(info.has_key);
        assert_eq!(info.cost_tier, FetchCostTier::FreeLocal);

        // find returns Some for existing and None for missing rows.
        assert_eq!(find(&conn, &firecrawl_local.id).unwrap(), Some(firecrawl_local.clone()));
        assert_eq!(find(&conn, "missing").unwrap(), None);
        assert_eq!(
            create(
                &conn,
                &FetchProviderCreateInput {
                    kind: FetchProviderKind::Cloudflare,
                    name: "CF optional".into(),
                    api_key: None,
                    base_url: None,
                    account_id: Some("acct".into()),
                    auth_optional: true,
                    add_to_pipeline: true,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
    }

    #[test]
    fn update_branches_results_and_corrupt_status_rows() {
        use crate::contract::ErrorKind;

        let conn = test_conn();
        let crawl = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Crawl4ai,
                name: "Crawl".into(),
                api_key: None,
                base_url: Some("http://localhost:11235".into()),
                account_id: None,
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        let renamed = update(
            &conn,
            &FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: Some("  Crawl Pro  ".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(renamed.name, "Crawl Pro");
        assert_eq!(renamed.revision, 2);

        let with_url = update(
            &conn,
            &FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: Some("https://crawl.example.com/".into()),
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(with_url.base_url.as_deref(), Some("https://crawl.example.com"));

        let optional = update(
            &conn,
            &FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: Some(true),
            },
        )
        .unwrap();
        assert!(optional.auth_optional);
        let cleared_account = update(
            &conn,
            &FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: true,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(cleared_account.account_id, None);

        // Crawl4AI requires base_url; invalid URLs/names/accounts bubble errors.
        for patch in [
            FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: true,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
            FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: Some("ftp://bad.example.com".into()),
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
            FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: Some("   ".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
            FetchProviderUpdateInput {
                id: crawl.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: false,
                account_id: Some("acct".into()),
                clear_account_id: false,
                auth_optional: None,
            },
        ] {
            assert_eq!(update(&conn, &patch).unwrap_err().kind, ErrorKind::Invalid);
        }

        let cf = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Cloudflare,
                name: "CF".into(),
                api_key: None,
                base_url: None,
                account_id: Some("  acct_1  ".into()),
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        assert_eq!(cf.account_id.as_deref(), Some("acct_1"));
        let cf_updated = update(
            &conn,
            &FetchProviderUpdateInput {
                id: cf.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: false,
                account_id: Some("  acct_2 ".into()),
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(cf_updated.account_id.as_deref(), Some("acct_2"));
        assert_eq!(
            update(
                &conn,
                &FetchProviderUpdateInput {
                    id: cf.id.clone(),
                    name: None,
                    base_url: None,
                    clear_base_url: false,
                    account_id: None,
                    clear_account_id: true,
                    auth_optional: None,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update(
                &conn,
                &FetchProviderUpdateInput {
                    id: cf.id.clone(),
                    name: None,
                    base_url: None,
                    clear_base_url: false,
                    account_id: None,
                    clear_account_id: false,
                    auth_optional: Some(true),
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        let local_fc = create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "FC local".into(),
                api_key: None,
                base_url: Some("http://127.0.0.1:3002".into()),
                account_id: None,
                auth_optional: true,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        // Moving a private local Firecrawl endpoint to public while keyless is rejected.
        assert_eq!(
            update(
                &conn,
                &FetchProviderUpdateInput {
                    id: local_fc.id.clone(),
                    name: None,
                    base_url: Some("https://api.firecrawl.dev".into()),
                    clear_base_url: false,
                    account_id: None,
                    clear_account_id: false,
                    auth_optional: None,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        let keyed = update(
            &conn,
            &FetchProviderUpdateInput {
                id: local_fc.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: Some(false),
            },
        )
        .unwrap();
        assert!(!keyed.auth_optional);
        let cleared_base = update(
            &conn,
            &FetchProviderUpdateInput {
                id: local_fc.id.clone(),
                name: None,
                base_url: None,
                clear_base_url: true,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(cleared_base.base_url, None);

        assert_eq!(
            update(
                &conn,
                &FetchProviderUpdateInput {
                    id: "missing".into(),
                    name: Some("x".into()),
                    base_url: None,
                    clear_base_url: false,
                    account_id: None,
                    clear_account_id: false,
                    auth_optional: None,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        let bumped = bump_revision(&conn, &crawl.id).unwrap();
        assert!(bumped.revision > crawl.revision);
        assert_eq!(
            bump_revision(&conn, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let raw_error = format!("bad\u{1}{}", "x".repeat(MAX_ERROR_CHARS + 10));
        let tested =
            record_test_result(&conn, &crawl.id, FetchTestStatus::Error, Some(&raw_error)).unwrap();
        assert_eq!(tested.last_test_status, Some(FetchTestStatus::Error));
        let sanitized = tested.last_test_error.unwrap();
        assert_eq!(sanitized.chars().count(), MAX_ERROR_CHARS);
        assert!(!sanitized.contains('\u{1}'));
        let ok = record_test_result(&conn, &crawl.id, FetchTestStatus::Ok, None).unwrap();
        assert_eq!(ok.last_test_status, Some(FetchTestStatus::Ok));
        assert_eq!(ok.last_test_error, None);
        assert_eq!(
            record_test_result(&conn, "missing", FetchTestStatus::Ok, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        delete(&conn, &crawl.id).unwrap();
        assert_eq!(delete(&conn, &crawl.id).unwrap_err().kind, ErrorKind::NotFound);

        // Corrupt status enum text fails row conversion.
        conn.pragma_update(None, "ignore_check_constraints", "ON").unwrap();
        conn.execute(
            "UPDATE fetch_providers SET last_test_status = 'bogus' WHERE id = ?1",
            [&cf.id],
        )
        .unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "OFF").unwrap();
        assert_eq!(get(&conn, &cf.id).unwrap_err().kind, ErrorKind::Internal);
        assert_eq!(list(&conn).unwrap_err().kind, ErrorKind::Internal);
    }

    #[test]
    fn pipeline_normalization_validation_removal_and_defaults() {
        use crate::contract::ErrorKind;

        let step = |id: &str, target: FetchStepTarget, enabled: bool| FetchPipelineStep {
            id: id.into(),
            target,
            enabled,
        };
        assert_eq!(default_paid_fallback_policy(), FetchPaidFallbackPolicy::AskBeforePaid);
        assert_eq!(
            default_step_id_for_target(&FetchStepTarget::LocalHttp),
            LOCAL_HTTP_STEP_ID
        );
        assert_eq!(
            default_step_id_for_target(&FetchStepTarget::LocalBrowser),
            LOCAL_BROWSER_STEP_ID
        );
        assert_eq!(
            default_step_id_for_target(&FetchStepTarget::ReusedModelProvider {
                provider_id: "p1".into(),
                adapter_kind: FetchProviderKind::Zhipu,
            }),
            "model-p1"
        );
        assert_eq!(
            default_step_id_for_target(&FetchStepTarget::ReusedSearchProvider {
                search_provider_id: "s1".into(),
                adapter_kind: FetchProviderKind::Tavily,
            }),
            "search-s1"
        );
        assert_eq!(
            default_step_id_for_target(&FetchStepTarget::FetchProvider {
                fetch_provider_id: "f1".into(),
            }),
            "fetch-f1"
        );

        let conn = test_conn();
        for bad_id in ["", "bad id", "bad/id"] {
            let cfg = FetchPipelineConfig {
                paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
                steps: vec![step(bad_id, FetchStepTarget::LocalHttp, true)],
            };
            assert_eq!(
                save_pipeline_config(&conn, cfg).unwrap_err().kind,
                ErrorKind::Invalid
            );
        }
        let too_long_id = "x".repeat(MAX_STEP_ID_CHARS + 1);
        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![step(&too_long_id, FetchStepTarget::LocalHttp, true)],
        };
        assert_eq!(
            save_pipeline_config(&conn, cfg).unwrap_err().kind,
            ErrorKind::Invalid
        );

        // Malformed persisted JSON falls back to defaults.
        settings::set(&conn, settings::KEY_WEB_FETCH_PIPELINE, "{bad").unwrap();
        let fallback = get_pipeline_config(&conn).unwrap();
        assert_eq!(fallback.steps.len(), 2);

        // Duplicate targets are dropped; duplicate ids fall back to target default id.
        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                step("dup", FetchStepTarget::LocalHttp, true),
                step("dup2", FetchStepTarget::LocalHttp, true),
                step(
                    "dup",
                    FetchStepTarget::FetchProvider {
                        fetch_provider_id: "fp1".into(),
                    },
                    true,
                ),
                step(
                    "ignored",
                    FetchStepTarget::FetchProvider {
                        fetch_provider_id: "fp1".into(),
                    },
                    true,
                ),
            ],
        };
        let saved = save_pipeline_config(&conn, cfg).unwrap();
        assert_eq!(
            saved.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["dup", LOCAL_BROWSER_STEP_ID, "fetch-fp1"]
        );

        // When the fallback id is also taken, the step is skipped.
        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                step(
                    "fetch-fp1",
                    FetchStepTarget::ReusedModelProvider {
                        provider_id: "p1".into(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    true,
                ),
                step(
                    "fetch-fp1",
                    FetchStepTarget::FetchProvider {
                        fetch_provider_id: "fp1".into(),
                    },
                    true,
                ),
            ],
        };
        let saved = save_pipeline_config(&conn, cfg).unwrap();
        assert_eq!(saved.steps.len(), 3);
        assert!(!saved
            .steps
            .iter()
            .any(|s| matches!(s.target, FetchStepTarget::FetchProvider { .. })));

        // Empty steps still gain both built-in engines.
        let empty = save_pipeline_config(
            &conn,
            FetchPipelineConfig {
                paid_fallback_policy: FetchPaidFallbackPolicy::AutoFallback,
                steps: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(empty.steps.len(), 2);
        assert_eq!(empty.steps[0].target, FetchStepTarget::LocalHttp);
        assert_eq!(empty.steps[1].target, FetchStepTarget::LocalBrowser);

        // Missing LocalHttp with an existing provider step still inserts browser after http.
        let only_provider = save_pipeline_config(
            &conn,
            FetchPipelineConfig {
                paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
                steps: vec![step(
                    "custom",
                    FetchStepTarget::FetchProvider {
                        fetch_provider_id: "fp9".into(),
                    },
                    false,
                )],
            },
        )
        .unwrap();
        assert_eq!(
            only_provider
                .steps
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec![LOCAL_HTTP_STEP_ID, LOCAL_BROWSER_STEP_ID, "custom"]
        );

        // Skipping LocalHttp via id dedupe leaves no LocalHttp step; browser inserts at position 0.
        let browser_first = save_pipeline_config(
            &conn,
            FetchPipelineConfig {
                paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
                steps: vec![
                    step(
                        "local-http",
                        FetchStepTarget::FetchProvider {
                            fetch_provider_id: "fp-x".into(),
                        },
                        true,
                    ),
                    step("local-http", FetchStepTarget::LocalHttp, true),
                ],
            },
        )
        .unwrap();
        assert_eq!(browser_first.steps.len(), 2);
        assert_eq!(browser_first.steps[0].target, FetchStepTarget::LocalBrowser);
        assert_eq!(browser_first.steps[1].id, "local-http");

        // Removal helpers operate across each target kind and are no-ops when absent.
        let fresh = test_conn();
        remove_steps_for_fetch_provider(&fresh, "missing").unwrap();

        let all_targets = save_pipeline_config(
            &conn,
            FetchPipelineConfig {
                paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
                steps: vec![
                    step("local-http", FetchStepTarget::LocalHttp, true),
                    step("local-browser", FetchStepTarget::LocalBrowser, true),
                    step(
                        "fetch-fp1",
                        FetchStepTarget::FetchProvider {
                            fetch_provider_id: "fp1".into(),
                        },
                        true,
                    ),
                    step(
                        "model-p1",
                        FetchStepTarget::ReusedModelProvider {
                            provider_id: "p1".into(),
                            adapter_kind: FetchProviderKind::Zhipu,
                        },
                        true,
                    ),
                    step(
                        "search-s1",
                        FetchStepTarget::ReusedSearchProvider {
                            search_provider_id: "s1".into(),
                            adapter_kind: FetchProviderKind::Tavily,
                        },
                        true,
                    ),
                ],
            },
        )
        .unwrap();
        assert_eq!(all_targets.steps.len(), 5);
        // Non-matching predicate leaves config unchanged.
        remove_steps_for_fetch_provider(&conn, "other").unwrap();
        assert_eq!(get_pipeline_config(&conn).unwrap().steps.len(), 5);
        remove_steps_for_fetch_provider(&conn, "fp1").unwrap();
        assert_eq!(get_pipeline_config(&conn).unwrap().steps.len(), 4);
        remove_steps_for_model_provider(&conn, "p1").unwrap();
        assert_eq!(get_pipeline_config(&conn).unwrap().steps.len(), 3);
        remove_steps_for_search_provider(&conn, "s1").unwrap();
        assert_eq!(get_pipeline_config(&conn).unwrap().steps.len(), 2);
    }
}

#[cfg(test)]
mod d04 {
    use crate::repo::test_conn;

    #[test]
    fn gap_evidence_claim_checks_table_for_contradiction_and_staleness() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='evidence_claim_checks')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RD04 gap: 缺少 evidence_claim_checks 表以保存原文定位范围、矛盾冲突核查、过期标记与未核实判定"
        );
    }
}

#[cfg(test)]
mod d05 {
    use crate::repo::test_conn;

    #[test]
    fn gap_source_refresh_diff_and_pending_rebind_table() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='source_refresh_records')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RD05 gap: 缺少 source_refresh_records 表以支持重抓哈希去重、差异展示、确认后换绑与失败离线保旧文"
        );
    }
}
