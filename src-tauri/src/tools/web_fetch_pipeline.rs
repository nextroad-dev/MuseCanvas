//! Multi-stage webpage fetch pipeline orchestration:
//! - Combines built-in local engines (`local_http`, `local_browser`) with three provider
//!   sources: reused model providers (接入提供商), reused search providers (搜索提供商),
//!   and standalone fetch providers (检索提供商).
//! - Enforces local-first privacy: localhost / private / internal URLs NEVER leak to public
//!   cloud scraping APIs.
//! - Encodes step-pinned pagination cursors (`s:<step_id>|<version>:<index>`) while staying
//!   backward-compatible with legacy `<version>:<index>` cursors.

use super::web_browser::{
    execute_web_browse_fallback, should_fallback_to_browser, BrowserBackend,
};
use super::web_fetch::{
    build_execution_from_extracted, execute_web_fetch_with_cursor_step, WebFetchArgs,
    WebFetchExecution,
};
use super::web_fetch_html::extract_markdown;
use super::web_fetch_net::is_local_or_private_url;
use super::web_fetch_providers::{
    cost_note_for, kind_display_name, resolve_endpoint_url, HttpRemoteFetchAdapter,
    RemoteFetchAdapter, RemoteFetchConfig, RemoteFetchOptions,
};
use crate::contract::{
    AppError, AppResult, CredentialStore, ErrorKind, FetchCostTier, FetchOverview,
    FetchPaidFallbackPolicy, FetchProviderInfo, FetchProviderKind,
    FetchReusableCandidate, FetchReuseSourceCategory, FetchStepTarget, ToolApprovalPolicy,
};
use crate::repo;
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub enum ResolvedFetchExecutor {
    LocalHttp,
    LocalBrowser,
    Remote(Arc<dyn RemoteFetchAdapter>),
}

#[derive(Clone)]
pub struct ResolvedFetchStep {
    pub id: String,
    pub target: FetchStepTarget,
    pub display_name: String,
    pub source_label: String,
    pub cost_tier: FetchCostTier,
    pub endpoint_display: String,
    pub is_local_endpoint: bool,
    pub cost_note: String,
    pub adapter_kind: Option<FetchProviderKind>,
    pub executor: ResolvedFetchExecutor,
}

#[derive(Clone)]
pub struct ResolvedFetchPipeline {
    pub paid_fallback_policy: FetchPaidFallbackPolicy,
    pub steps: Vec<ResolvedFetchStep>,
}

impl ResolvedFetchPipeline {
    /// Default local-only pipeline (`local_http -> local_browser`), preserving exact legacy behavior.
    pub fn default_local() -> Self {
        Self {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![local_http_step(repo::fetch::LOCAL_HTTP_STEP_ID), local_browser_step(repo::fetch::LOCAL_BROWSER_STEP_ID)],
        }
    }

    /// Resolves an immutable, turn-pinned execution pipeline from SQLite + `CredentialStore`.
    /// Disabled steps or steps whose source provider/key was removed are omitted safely.
    pub fn resolve_from_db(
        conn: &Connection,
        creds: Arc<dyn CredentialStore>,
    ) -> AppResult<Self> {
        let config = repo::fetch::get_pipeline_config(conn)?;
        let model_map: HashMap<String, crate::contract::ProviderRecord> = repo::provider::list(conn)?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        let search_map: HashMap<String, repo::search::SearchProviderRecord> =
            repo::search::list(conn)?
                .into_iter()
                .map(|s| (s.id.clone(), s))
                .collect();
        let fetch_map: HashMap<String, repo::fetch::FetchProviderRecord> =
            repo::fetch::list(conn)?
                .into_iter()
                .map(|f| (f.id.clone(), f))
                .collect();

        let mut steps = Vec::new();
        for step in &config.steps {
            if !step.enabled {
                continue;
            }
            match &step.target {
                FetchStepTarget::LocalHttp => {
                    steps.push(local_http_step(&step.id));
                }
                FetchStepTarget::LocalBrowser => {
                    steps.push(local_browser_step(&step.id));
                }
                FetchStepTarget::ReusedModelProvider {
                    provider_id,
                    adapter_kind,
                } => {
                    let Some(prov) = model_map.get(provider_id) else {
                        continue;
                    };
                    if !prov.enabled || repo::fetch::detect_model_reuse_kind(prov) != Some(*adapter_kind) {
                        continue;
                    }
                    let has_key = has_non_empty_cred(creds.as_ref(), &prov.id)?;
                    if !has_key {
                        continue;
                    }
                    let Ok(endpoint) = resolve_endpoint_url(*adapter_kind, None, None) else {
                        continue;
                    };
                    let display_name = format!("{}（复用模型）", prov.name);
                    let adapter = HttpRemoteFetchAdapter::new(
                        RemoteFetchConfig {
                            kind: *adapter_kind,
                            display_name: display_name.clone(),
                            endpoint: endpoint.clone(),
                            credential_ref: Some(prov.id.clone()),
                            auth_optional: false,
                        },
                        creds.clone(),
                    )?;
                    steps.push(ResolvedFetchStep {
                        id: step.id.clone(),
                        target: step.target.clone(),
                        display_name,
                        source_label: "接入提供商".to_owned(),
                        cost_tier: FetchCostTier::ReusedQuota,
                        endpoint_display: endpoint,
                        is_local_endpoint: false,
                        cost_note: cost_note_for(*adapter_kind, FetchCostTier::ReusedQuota, true),
                        adapter_kind: Some(*adapter_kind),
                        executor: ResolvedFetchExecutor::Remote(Arc::new(adapter)),
                    });
                }
                FetchStepTarget::ReusedSearchProvider {
                    search_provider_id,
                    adapter_kind,
                } => {
                    let Some(sp) = search_map.get(search_provider_id) else {
                        continue;
                    };
                    if repo::fetch::detect_search_reuse_kind(sp.kind) != Some(*adapter_kind) {
                        continue;
                    }
                    let has_key = has_non_empty_cred(creds.as_ref(), &sp.credential_ref)?;
                    if !has_key {
                        continue;
                    }
                    let Ok(endpoint) = resolve_endpoint_url(*adapter_kind, None, None) else {
                        continue;
                    };
                    let display_name = format!("{}（复用搜索）", sp.name);
                    let adapter = HttpRemoteFetchAdapter::new(
                        RemoteFetchConfig {
                            kind: *adapter_kind,
                            display_name: display_name.clone(),
                            endpoint: endpoint.clone(),
                            credential_ref: Some(sp.credential_ref.clone()),
                            auth_optional: false,
                        },
                        creds.clone(),
                    )?;
                    steps.push(ResolvedFetchStep {
                        id: step.id.clone(),
                        target: step.target.clone(),
                        display_name,
                        source_label: "搜索提供商".to_owned(),
                        cost_tier: FetchCostTier::ReusedQuota,
                        endpoint_display: endpoint,
                        is_local_endpoint: false,
                        cost_note: cost_note_for(*adapter_kind, FetchCostTier::ReusedQuota, true),
                        adapter_kind: Some(*adapter_kind),
                        executor: ResolvedFetchExecutor::Remote(Arc::new(adapter)),
                    });
                }
                FetchStepTarget::FetchProvider { fetch_provider_id } => {
                    let Some(rec) = fetch_map.get(fetch_provider_id) else {
                        continue;
                    };
                    let has_key = has_non_empty_cred(creds.as_ref(), &rec.credential_ref)?;
                    if !has_key && !rec.auth_optional {
                        continue;
                    }
                    let Ok(endpoint) = resolve_endpoint_url(
                        rec.kind,
                        rec.base_url.as_deref(),
                        rec.account_id.as_deref(),
                    ) else {
                        continue;
                    };
                    let cost_tier = rec.cost_tier(has_key);
                    let is_local_endpoint = is_local_or_private_url(&endpoint);
                    let adapter = HttpRemoteFetchAdapter::new(
                        RemoteFetchConfig {
                            kind: rec.kind,
                            display_name: rec.name.clone(),
                            endpoint: endpoint.clone(),
                            credential_ref: Some(rec.credential_ref.clone()),
                            auth_optional: rec.auth_optional,
                        },
                        creds.clone(),
                    )?;
                    steps.push(ResolvedFetchStep {
                        id: step.id.clone(),
                        target: step.target.clone(),
                        display_name: rec.name.clone(),
                        source_label: "检索提供商".to_owned(),
                        cost_tier,
                        endpoint_display: endpoint,
                        is_local_endpoint,
                        cost_note: cost_note_for(rec.kind, cost_tier, has_key),
                        adapter_kind: Some(rec.kind),
                        executor: ResolvedFetchExecutor::Remote(Arc::new(adapter)),
                    });
                }
            }
        }

        Ok(Self {
            paid_fallback_policy: config.paid_fallback_policy,
            steps,
        })
    }
}

pub fn local_http_step(id: &str) -> ResolvedFetchStep {
    ResolvedFetchStep {
        id: id.to_owned(),
        target: FetchStepTarget::LocalHttp,
        display_name: "本地静态抓取".to_owned(),
        source_label: "本地".to_owned(),
        cost_tier: FetchCostTier::FreeLocal,
        endpoint_display: "直接 HTTP/HTTPS".to_owned(),
        is_local_endpoint: true,
        cost_note: "本机直连读取静态 HTML/Markdown/纯文本，零第三方费用。".to_owned(),
        adapter_kind: None,
        executor: ResolvedFetchExecutor::LocalHttp,
    }
}

pub fn local_browser_step(id: &str) -> ResolvedFetchStep {
    ResolvedFetchStep {
        id: id.to_owned(),
        target: FetchStepTarget::LocalBrowser,
        display_name: "本地内部浏览器".to_owned(),
        source_label: "本地".to_owned(),
        cost_tier: FetchCostTier::FreeLocal,
        endpoint_display: "隐藏无痕 WebView".to_owned(),
        is_local_endpoint: true,
        cost_note: "本机隐藏无痕浏览器渲染 SPA 页面，零第三方费用。".to_owned(),
        adapter_kind: None,
        executor: ResolvedFetchExecutor::LocalBrowser,
    }
}

pub fn has_non_empty_cred(creds: &dyn CredentialStore, cred_ref: &str) -> AppResult<bool> {
    Ok(creds
        .get(cred_ref)?
        .is_some_and(|k| !k.trim().is_empty()))
}

/// Builds the complete Settings UI overview snapshot (passive, zero network calls).
pub fn build_fetch_overview(
    conn: &Connection,
    creds: &dyn CredentialStore,
) -> AppResult<FetchOverview> {
    let config = repo::fetch::get_pipeline_config(conn)?;
    let step_by_target: HashMap<&FetchStepTarget, (&str, bool)> = config
        .steps
        .iter()
        .map(|s| (&s.target, (s.id.as_str(), s.enabled)))
        .collect();

    let mut model_candidates = Vec::new();
    for prov in repo::provider::list(conn)? {
        let Some(adapter_kind) = repo::fetch::detect_model_reuse_kind(&prov) else {
            continue;
        };
        let has_key = has_non_empty_cred(creds, &prov.id)?;
        let available = prov.enabled && has_key;
        let unavailable_reason = if !prov.enabled {
            Some("该模型厂商已停用".to_owned())
        } else if !has_key {
            Some("尚未设置 API Key".to_owned())
        } else {
            None
        };
        let target = FetchStepTarget::ReusedModelProvider {
            provider_id: prov.id.clone(),
            adapter_kind,
        };
        let (step_id, enabled_in_pipeline) = step_by_target
            .get(&target)
            .map(|(id, en)| (Some((*id).to_owned()), *en))
            .unwrap_or((None, false));
        model_candidates.push(FetchReusableCandidate {
            source_category: FetchReuseSourceCategory::ModelProvider,
            source_id: prov.id,
            source_name: prov.name,
            adapter_kind,
            has_key,
            available,
            unavailable_reason,
            cost_tier: FetchCostTier::ReusedQuota,
            step_id,
            enabled_in_pipeline,
        });
    }

    let mut search_candidates = Vec::new();
    for sp in repo::search::list(conn)? {
        let Some(adapter_kind) = repo::fetch::detect_search_reuse_kind(sp.kind) else {
            continue;
        };
        let has_key = has_non_empty_cred(creds, &sp.credential_ref)?;
        let available = has_key;
        let unavailable_reason = if !has_key {
            Some("尚未设置 API Key".to_owned())
        } else {
            None
        };
        let target = FetchStepTarget::ReusedSearchProvider {
            search_provider_id: sp.id.clone(),
            adapter_kind,
        };
        let (step_id, enabled_in_pipeline) = step_by_target
            .get(&target)
            .map(|(id, en)| (Some((*id).to_owned()), *en))
            .unwrap_or((None, false));
        search_candidates.push(FetchReusableCandidate {
            source_category: FetchReuseSourceCategory::SearchProvider,
            source_id: sp.id,
            source_name: sp.name,
            adapter_kind,
            has_key,
            available,
            unavailable_reason,
            cost_tier: FetchCostTier::ReusedQuota,
            step_id,
            enabled_in_pipeline,
        });
    }

    let mut fetch_providers: Vec<FetchProviderInfo> = Vec::new();
    for rec in repo::fetch::list(conn)? {
        let has_key = has_non_empty_cred(creds, &rec.credential_ref)?;
        fetch_providers.push(rec.into_info(has_key));
    }

    Ok(FetchOverview {
        config,
        model_candidates,
        search_candidates,
        fetch_providers,
    })
}

pub fn cost_tier_label(tier: FetchCostTier) -> &'static str {
    match tier {
        FetchCostTier::FreeLocal => "免费 · 本地",
        FetchCostTier::FreeRemote => "免费 · 云端限额",
        FetchCostTier::ReusedQuota => "复用已有额度",
        FetchCostTier::PaidApi => "独立付费 API",
    }
}

/// Checks whether a step is permitted for the target URL and cost policy.
pub fn check_step_eligibility(
    step: &ResolvedFetchStep,
    target_url_is_private: bool,
    policy: FetchPaidFallbackPolicy,
) -> Result<(), &'static str> {
    if target_url_is_private && !step.is_local_endpoint {
        return Err("内网/本机地址已跳过公网抓取服务");
    }
    if policy == FetchPaidFallbackPolicy::LocalOnly && step.cost_tier != FetchCostTier::FreeLocal {
        return Err("当前策略为仅免费本地，已跳过云端抓取服务");
    }
    Ok(())
}

/// Returns `true` when executing this step requires an interactive approval prompt inside
/// the `web.fetch` pipeline loop (after any outer `Ask`-mode approval for step 0).
pub fn step_requires_confirmation(
    step: &ResolvedFetchStep,
    policy: FetchPaidFallbackPolicy,
    approval_policy: ToolApprovalPolicy,
    is_fallback_step: bool,
) -> bool {
    match step.cost_tier {
        FetchCostTier::FreeLocal => {
            is_fallback_step
                && matches!(step.executor, ResolvedFetchExecutor::LocalBrowser)
                && approval_policy == ToolApprovalPolicy::Ask
        }
        FetchCostTier::FreeRemote | FetchCostTier::ReusedQuota | FetchCostTier::PaidApi => {
            match policy {
                FetchPaidFallbackPolicy::LocalOnly => false,
                FetchPaidFallbackPolicy::AskBeforePaid => {
                    // Under Ask, step 0 already presented the enriched provider+cost approval card.
                    is_fallback_step || approval_policy != ToolApprovalPolicy::Ask
                }
                FetchPaidFallbackPolicy::AutoFallback => {
                    is_fallback_step && approval_policy == ToolApprovalPolicy::Ask
                }
            }
        }
    }
}

/// Returns `true` when a failed step error should allow trying the next enabled step.
pub fn should_continue_pipeline_fallback(err: &AppError, cancel: &CancellationToken) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    if should_fallback_to_browser(err, cancel) {
        return true;
    }
    if err.message.contains("分页游标") || err.message.contains("URL 格式无效") || err.message.contains("协议") {
        return false;
    }
    if err.message.contains("不支持的网页内容类型") {
        return true;
    }
    matches!(
        err.kind,
        ErrorKind::Auth | ErrorKind::RateLimit | ErrorKind::Provider | ErrorKind::Network
    )
}

/// Parses an optional step-pinned cursor (`"s:<step_id>|<version>:<index>"`) or legacy cursor.
pub fn parse_step_cursor(raw: Option<&str>) -> (Option<&str>, Option<&str>) {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    if let Some(rest) = trimmed.strip_prefix("s:") {
        if let Some((step_id, inner)) = rest.split_once('|') {
            if !step_id.is_empty() && !inner.is_empty() {
                return (Some(step_id), Some(inner));
            }
        }
    }
    (None, Some(trimmed))
}

/// Wraps a raw `<version>:<index>` cursor with the pinned step ID so subsequent pages hit
/// the same fetch backend without repeating earlier fallback steps.
pub fn encode_step_cursor(step_id: &str, raw_cursor: &str) -> String {
    if step_id.is_empty() || raw_cursor.starts_with("s:") {
        return raw_cursor.to_owned();
    }
    let encoded = format!("s:{step_id}|{raw_cursor}");
    if encoded.len() <= super::web_fetch::MAX_CURSOR_LENGTH {
        encoded
    } else {
        raw_cursor.to_owned()
    }
}

/// Executes a single resolved step and converts its output into the unified `WebFetchExecution`.
pub async fn execute_resolved_step(
    step: &ResolvedFetchStep,
    args: &WebFetchArgs,
    inner_cursor: Option<&str>,
    browser: Option<&dyn BrowserBackend>,
    cancel: CancellationToken,
) -> AppResult<WebFetchExecution> {
    match &step.executor {
        ResolvedFetchExecutor::LocalHttp => {
            let local_args = WebFetchArgs {
                url: args.url.clone(),
                cursor: inner_cursor.map(str::to_owned),
                max_chars: args.max_chars,
                extract_depth: args.extract_depth.clone(),
            };
            execute_web_fetch_with_cursor_step(local_args, Some(&step.id), cancel, None).await
        }
        ResolvedFetchExecutor::LocalBrowser => {
            let Some(backend) = browser else {
                return Err(AppError::new(
                    ErrorKind::Network,
                    "当前环境未启用本地内部浏览器后端",
                ));
            };
            let local_args = WebFetchArgs {
                url: args.url.clone(),
                cursor: inner_cursor.map(str::to_owned),
                max_chars: args.max_chars,
                extract_depth: args.extract_depth.clone(),
            };
            let mut exec = execute_web_browse_fallback(backend, &local_args, cancel).await?;
            let Some(mut snapshot) = exec.snapshots.into_iter().next() else {
                return Err(AppError::internal("内部浏览器未返回网页快照"));
            };
            if let Some(raw_next) = snapshot.next_cursor.take() {
                let wrapped = encode_step_cursor(&step.id, &raw_next);
                exec.output.content = exec.output.content.replace(
                    &format!("Next Cursor: {raw_next}"),
                    &format!("Next Cursor: {wrapped}"),
                );
                snapshot.next_cursor = Some(wrapped);
            }
            Ok(WebFetchExecution {
                output: exec.output,
                snapshot,
            })
        }
        ResolvedFetchExecutor::Remote(adapter) => {
            let options = RemoteFetchOptions {
                extract_depth: args.extract_depth.clone(),
            };
            let page = adapter.fetch_markdown(&args.url, &options, cancel).await?;
            let fallback_title = url::Url::parse(&page.final_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| page.final_url.clone());
            let extracted =
                extract_markdown(&page.markdown, page.title.as_deref(), &fallback_title)?;
            let mut exec = build_execution_from_extracted(
                extracted,
                &page.final_url,
                page.retrieved_at,
                inner_cursor,
                args.max_chars,
                &page.retrieval_mode,
                &page.provider_display_name,
                "web_fetch",
                &format!("已通过 {} 读取网页", page.provider_display_name),
            )?;
            if let Some(raw_next) = exec.snapshot.next_cursor.take() {
                let wrapped = encode_step_cursor(&step.id, &raw_next);
                exec.output.content = exec.output.content.replace(
                    &format!("Next Cursor: {raw_next}"),
                    &format!("Next Cursor: {wrapped}"),
                );
                exec.snapshot.next_cursor = Some(wrapped);
            }
            Ok(exec)
        }
    }
}

/// Resolves a reused candidate (`ReusedModelProvider` or `ReusedSearchProvider`) into an
/// adapter + metadata suitable for explicit connection testing.
pub fn resolve_reused_target_for_test(
    conn: &Connection,
    creds: Arc<dyn CredentialStore>,
    target: &FetchStepTarget,
) -> AppResult<(String, FetchProviderKind, FetchCostTier, String, Arc<dyn RemoteFetchAdapter>)> {
    match target {
        FetchStepTarget::ReusedModelProvider {
            provider_id,
            adapter_kind,
        } => {
            let prov = repo::provider::get(conn, provider_id)?;
            if repo::fetch::detect_model_reuse_kind(&prov) != Some(*adapter_kind) {
                return Err(AppError::invalid("该模型厂商不支持所选网页读取适配器"));
            }
            let endpoint = resolve_endpoint_url(*adapter_kind, None, None)?;
            let display_name = format!("{}（复用模型）", prov.name);
            let adapter = HttpRemoteFetchAdapter::new(
                RemoteFetchConfig {
                    kind: *adapter_kind,
                    display_name: display_name.clone(),
                    endpoint: endpoint.clone(),
                    credential_ref: Some(prov.id),
                    auth_optional: false,
                },
                creds,
            )?;
            Ok((
                display_name,
                *adapter_kind,
                FetchCostTier::ReusedQuota,
                endpoint,
                Arc::new(adapter),
            ))
        }
        FetchStepTarget::ReusedSearchProvider {
            search_provider_id,
            adapter_kind,
        } => {
            let sp = repo::search::get(conn, search_provider_id)?;
            if repo::fetch::detect_search_reuse_kind(sp.kind) != Some(*adapter_kind) {
                return Err(AppError::invalid("该搜索服务商不支持所选网页提取适配器"));
            }
            let endpoint = resolve_endpoint_url(*adapter_kind, None, None)?;
            let display_name = format!("{}（复用搜索）", sp.name);
            let adapter = HttpRemoteFetchAdapter::new(
                RemoteFetchConfig {
                    kind: *adapter_kind,
                    display_name: display_name.clone(),
                    endpoint: endpoint.clone(),
                    credential_ref: Some(sp.credential_ref),
                    auth_optional: false,
                },
                creds,
            )?;
            Ok((
                display_name,
                *adapter_kind,
                FetchCostTier::ReusedQuota,
                endpoint,
                Arc::new(adapter),
            ))
        }
        _ => Err(AppError::invalid("仅支持对模型接入提供商或搜索提供商复用项发起此测试")),
    }
}

pub fn target_cost_tier_from_db(
    conn: &Connection,
    creds: &dyn CredentialStore,
    target: &FetchStepTarget,
) -> FetchCostTier {
    match target {
        FetchStepTarget::LocalHttp | FetchStepTarget::LocalBrowser => FetchCostTier::FreeLocal,
        FetchStepTarget::ReusedModelProvider { .. }
        | FetchStepTarget::ReusedSearchProvider { .. } => FetchCostTier::ReusedQuota,
        FetchStepTarget::FetchProvider { fetch_provider_id } => {
            let Ok(Some(rec)) = repo::fetch::find(conn, fetch_provider_id) else {
                return FetchCostTier::PaidApi;
            };
            let has_key = has_non_empty_cred(creds, &rec.credential_ref).unwrap_or(false);
            rec.cost_tier(has_key)
        }
    }
}

pub fn describe_step_summary(step: &ResolvedFetchStep) -> String {
    match step.adapter_kind {
        Some(kind) => format!(
            "{} [{} · {}]",
            step.display_name,
            kind_display_name(kind),
            cost_tier_label(step.cost_tier)
        ),
        None => format!("{} [{}]", step.display_name, cost_tier_label(step.cost_tier)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        FetchPipelineConfig, FetchPipelineStep, FetchProviderCreateInput, InMemoryCredentialStore,
        NewProvider, Protocol, SearchProviderKind,
    };
    use crate::contract::ProviderPatch;
    use crate::tools::web_browser::{BrowserLoadRequest, BrowserRenderedPage};
    use crate::tools::web_fetch_providers::RemoteFetchedPage;
    use async_trait::async_trait;

    #[test]
    fn resolves_three_provider_sources_and_drops_revoked_keys() {
        let conn = repo::test_conn();
        let creds = Arc::new(InMemoryCredentialStore::new());

        // 1. Model provider (Zhipu)
        let zhipu = repo::provider::create(
            &conn,
            &NewProvider {
                name: "智谱 AI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&zhipu.id, "zp-secret").unwrap();

        // 2. Search provider (Tavily)
        let tv = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily Work").unwrap();
        creds.set(&tv.credential_ref, "tv-secret").unwrap();

        // 3. Standalone fetch provider (Firecrawl)
        let fc = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "Firecrawl".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        creds.set(&fc.credential_ref, "fc-secret").unwrap();

        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                FetchPipelineStep {
                    id: "local-http".into(),
                    target: FetchStepTarget::LocalHttp,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "local-browser".into(),
                    target: FetchStepTarget::LocalBrowser,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: format!("model-{}", zhipu.id),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: zhipu.id.clone(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: format!("search-{}", tv.id),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: tv.id.clone(),
                        adapter_kind: FetchProviderKind::Tavily,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: format!("fetch-{}", fc.id),
                    target: FetchStepTarget::FetchProvider {
                        fetch_provider_id: fc.id.clone(),
                    },
                    enabled: true,
                },
            ],
        };
        repo::fetch::save_pipeline_config(&conn, cfg).unwrap();

        let resolved = ResolvedFetchPipeline::resolve_from_db(&conn, creds.clone()).unwrap();
        assert_eq!(resolved.steps.len(), 5);
        assert_eq!(resolved.steps[2].cost_tier, FetchCostTier::ReusedQuota);
        assert_eq!(resolved.steps[3].cost_tier, FetchCostTier::ReusedQuota);
        assert_eq!(resolved.steps[4].cost_tier, FetchCostTier::PaidApi);

        // Clearing Tavily key immediately excludes the reused search step without silent fallback.
        creds.delete(&tv.credential_ref).unwrap();
        let resolved2 = ResolvedFetchPipeline::resolve_from_db(&conn, creds.clone()).unwrap();
        assert_eq!(resolved2.steps.len(), 4);
        assert!(resolved2
            .steps
            .iter()
            .all(|s| !matches!(s.target, FetchStepTarget::ReusedSearchProvider { .. })));

        // Overview surfaces unavailable reason accurately.
        let overview = build_fetch_overview(&conn, creds.as_ref()).unwrap();
        assert_eq!(overview.model_candidates.len(), 1);
        assert!(overview.model_candidates[0].available);
        assert_eq!(overview.search_candidates.len(), 1);
        assert!(!overview.search_candidates[0].available);
        assert!(overview.search_candidates[0].unavailable_reason.is_some());
    }

    #[test]
    fn enforces_private_url_filter_cost_policy_and_step_cursor_roundtrip() {
        let local = local_http_step("local-http");
        let creds = Arc::new(InMemoryCredentialStore::new());
        creds.set("k", "v").unwrap();
        let cloud_adapter = HttpRemoteFetchAdapter::new(
            RemoteFetchConfig {
                kind: FetchProviderKind::Firecrawl,
                display_name: "Firecrawl".into(),
                endpoint: "https://api.firecrawl.dev/v2/scrape".into(),
                credential_ref: Some("k".into()),
                auth_optional: false,
            },
            creds,
        )
        .unwrap();
        let cloud = ResolvedFetchStep {
            id: "fetch-1".into(),
            target: FetchStepTarget::FetchProvider {
                fetch_provider_id: "1".into(),
            },
            display_name: "Firecrawl".into(),
            source_label: "检索提供商".into(),
            cost_tier: FetchCostTier::PaidApi,
            endpoint_display: "https://api.firecrawl.dev/v2/scrape".into(),
            is_local_endpoint: false,
            cost_note: String::new(),
            adapter_kind: Some(FetchProviderKind::Firecrawl),
            executor: ResolvedFetchExecutor::Remote(Arc::new(cloud_adapter)),
        };

        assert!(check_step_eligibility(&local, true, FetchPaidFallbackPolicy::AskBeforePaid).is_ok());
        assert!(check_step_eligibility(&cloud, true, FetchPaidFallbackPolicy::AutoFallback).is_err());
        assert!(check_step_eligibility(&cloud, false, FetchPaidFallbackPolicy::LocalOnly).is_err());
        assert!(check_step_eligibility(&cloud, false, FetchPaidFallbackPolicy::AskBeforePaid).is_ok());

        assert!(step_requires_confirmation(
            &cloud,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Allow,
            true
        ));
        assert!(!step_requires_confirmation(
            &cloud,
            FetchPaidFallbackPolicy::AutoFallback,
            ToolApprovalPolicy::Allow,
            true
        ));

        let encoded = encode_step_cursor("fetch-1", "deadbeef01234567:12");
        assert_eq!(
            parse_step_cursor(Some(&encoded)),
            (Some("fetch-1"), Some("deadbeef01234567:12"))
        );
        assert_eq!(
            parse_step_cursor(Some("deadbeef01234567:12")),
            (None, Some("deadbeef01234567:12"))
        );
    }

    #[test]
    fn resolve_from_db_skips_disabled_missing_mismatched_and_keyless_steps() {
        let conn = repo::test_conn();
        let creds = Arc::new(InMemoryCredentialStore::new());

        let zhipu_disabled = repo::provider::create(
            &conn,
            &NewProvider {
                name: "停用智谱".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        repo::provider::update(
            &conn,
            &zhipu_disabled.id,
            &ProviderPatch {
                name: None,
                protocol: None,
                base_url: None,
                enabled: Some(false),
            },
        )
        .unwrap();
        let zhipu_nokey = repo::provider::create(
            &conn,
            &NewProvider {
                name: "无密钥智谱".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let zhipu_ok = repo::provider::create(
            &conn,
            &NewProvider {
                name: "智谱 OK".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&zhipu_ok.id, "zp-key").unwrap();

        let tavily_good =
            repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily Good").unwrap();
        creds.set(&tavily_good.credential_ref, "tv-key").unwrap();
        let tavily_nokey =
            repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily NoKey").unwrap();

        let fc_nokey = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "FC NoKey".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        let fc_ok = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "FC OK".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        creds.set(&fc_ok.credential_ref, "fc-key").unwrap();
        let cf_bad = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Cloudflare,
                name: "CF Bad".into(),
                api_key: None,
                base_url: None,
                account_id: Some("acc123".into()),
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        creds.set(&cf_bad.credential_ref, "cf-key").unwrap();
        conn.execute(
            "UPDATE fetch_providers SET account_id = NULL WHERE id = ?1",
            [cf_bad.id.as_str()],
        )
        .unwrap();

        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                FetchPipelineStep {
                    id: "local-http".into(),
                    target: FetchStepTarget::LocalHttp,
                    enabled: false,
                },
                FetchPipelineStep {
                    id: "local-browser".into(),
                    target: FetchStepTarget::LocalBrowser,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "missing-model".into(),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: "does-not-exist".into(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "disabled-model".into(),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: zhipu_disabled.id.clone(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "nokey-model".into(),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: zhipu_nokey.id.clone(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "ok-model".into(),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: zhipu_ok.id.clone(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "missing-search".into(),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: "missing-search-id".into(),
                        adapter_kind: FetchProviderKind::Tavily,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "mismatch-search".into(),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: tavily_good.id.clone(),
                        adapter_kind: FetchProviderKind::Exa,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "nokey-search".into(),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: tavily_nokey.id.clone(),
                        adapter_kind: FetchProviderKind::Tavily,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "ok-search".into(),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: tavily_good.id.clone(),
                        adapter_kind: FetchProviderKind::Tavily,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "missing-fetch".into(),
                    target: FetchStepTarget::FetchProvider {
                        fetch_provider_id: "missing-fetch-id".into(),
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "nokey-fetch".into(),
                    target: FetchStepTarget::FetchProvider {
                        fetch_provider_id: fc_nokey.id.clone(),
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "bad-endpoint".into(),
                    target: FetchStepTarget::FetchProvider {
                        fetch_provider_id: cf_bad.id.clone(),
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "ok-fetch".into(),
                    target: FetchStepTarget::FetchProvider {
                        fetch_provider_id: fc_ok.id.clone(),
                    },
                    enabled: true,
                },
            ],
        };
        repo::fetch::save_pipeline_config(&conn, cfg).unwrap();

        let resolved = ResolvedFetchPipeline::resolve_from_db(&conn, creds.clone()).unwrap();
        assert_eq!(resolved.steps.len(), 4);
        assert_eq!(resolved.steps[0].id, "local-browser");
        assert_eq!(
            resolved.steps[1].target,
            FetchStepTarget::ReusedModelProvider {
                provider_id: zhipu_ok.id.clone(),
                adapter_kind: FetchProviderKind::Zhipu,
            }
        );
        assert_eq!(resolved.steps[1].display_name, "智谱 OK（复用模型）");
        assert_eq!(resolved.steps[1].source_label, "接入提供商");
        assert_eq!(
            resolved.steps[2].target,
            FetchStepTarget::ReusedSearchProvider {
                search_provider_id: tavily_good.id.clone(),
                adapter_kind: FetchProviderKind::Tavily,
            }
        );
        assert_eq!(resolved.steps[2].display_name, "Tavily Good（复用搜索）");
        assert_eq!(resolved.steps[2].source_label, "搜索提供商");
        assert_eq!(
            resolved.steps[3].target,
            FetchStepTarget::FetchProvider {
                fetch_provider_id: fc_ok.id.clone(),
            }
        );
        assert_eq!(resolved.steps[3].cost_tier, FetchCostTier::PaidApi);
    }

    #[test]
    fn fetch_overview_reports_unavailable_reasons_and_skips_non_reusable() {
        let conn = repo::test_conn();
        let creds = Arc::new(InMemoryCredentialStore::new());

        repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let zhipu_disabled = repo::provider::create(
            &conn,
            &NewProvider {
                name: "停用智谱".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        repo::provider::update(
            &conn,
            &zhipu_disabled.id,
            &ProviderPatch {
                name: None,
                protocol: None,
                base_url: None,
                enabled: Some(false),
            },
        )
        .unwrap();
        let zhipu_nokey = repo::provider::create(
            &conn,
            &NewProvider {
                name: "无密钥智谱".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let zhipu_ok = repo::provider::create(
            &conn,
            &NewProvider {
                name: "智谱 OK".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&zhipu_ok.id, "zp-key").unwrap();

        let brave = repo::search::create(&conn, SearchProviderKind::Brave, "Brave").unwrap();
        creds.set(&brave.credential_ref, "b-key").unwrap();
        let tv_nokey =
            repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily NoKey").unwrap();
        let tv_ok =
            repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily OK").unwrap();
        creds.set(&tv_ok.credential_ref, "t-key").unwrap();

        let cfg = FetchPipelineConfig {
            paid_fallback_policy: FetchPaidFallbackPolicy::AskBeforePaid,
            steps: vec![
                FetchPipelineStep {
                    id: "local-http".into(),
                    target: FetchStepTarget::LocalHttp,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "local-browser".into(),
                    target: FetchStepTarget::LocalBrowser,
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "model-zp".into(),
                    target: FetchStepTarget::ReusedModelProvider {
                        provider_id: zhipu_ok.id.clone(),
                        adapter_kind: FetchProviderKind::Zhipu,
                    },
                    enabled: true,
                },
                FetchPipelineStep {
                    id: "search-tv".into(),
                    target: FetchStepTarget::ReusedSearchProvider {
                        search_provider_id: tv_ok.id.clone(),
                        adapter_kind: FetchProviderKind::Tavily,
                    },
                    enabled: true,
                },
            ],
        };
        repo::fetch::save_pipeline_config(&conn, cfg).unwrap();

        let overview = build_fetch_overview(&conn, creds.as_ref()).unwrap();
        assert_eq!(overview.model_candidates.len(), 3);
        let disabled = overview
            .model_candidates
            .iter()
            .find(|c| c.source_id == zhipu_disabled.id)
            .unwrap();
        assert!(!disabled.available);
        assert_eq!(
            disabled.unavailable_reason.as_deref(),
            Some("该模型厂商已停用")
        );
        let nokey = overview
            .model_candidates
            .iter()
            .find(|c| c.source_id == zhipu_nokey.id)
            .unwrap();
        assert!(!nokey.available);
        assert_eq!(
            nokey.unavailable_reason.as_deref(),
            Some("尚未设置 API Key")
        );
        let ok_model = overview
            .model_candidates
            .iter()
            .find(|c| c.source_id == zhipu_ok.id)
            .unwrap();
        assert!(ok_model.available);
        assert_eq!(ok_model.unavailable_reason, None);
        assert!(ok_model.enabled_in_pipeline);
        assert_eq!(ok_model.step_id.as_deref(), Some("model-zp"));

        assert_eq!(overview.search_candidates.len(), 2);
        assert!(overview
            .search_candidates
            .iter()
            .all(|c| c.source_id != brave.id));
        let search_nokey = overview
            .search_candidates
            .iter()
            .find(|c| c.source_id == tv_nokey.id)
            .unwrap();
        assert!(!search_nokey.available);
        assert_eq!(
            search_nokey.unavailable_reason.as_deref(),
            Some("尚未设置 API Key")
        );
        let search_ok = overview
            .search_candidates
            .iter()
            .find(|c| c.source_id == tv_ok.id)
            .unwrap();
        assert!(search_ok.available);
        assert_eq!(search_ok.unavailable_reason, None);
        assert!(search_ok.enabled_in_pipeline);
        assert_eq!(search_ok.step_id.as_deref(), Some("search-tv"));
    }

    #[test]
    fn policy_labels_cursor_helpers_and_fallback_classification() {
        assert_eq!(cost_tier_label(FetchCostTier::FreeLocal), "免费 · 本地");
        assert_eq!(
            cost_tier_label(FetchCostTier::FreeRemote),
            "免费 · 云端限额"
        );
        assert_eq!(
            cost_tier_label(FetchCostTier::ReusedQuota),
            "复用已有额度"
        );
        assert_eq!(cost_tier_label(FetchCostTier::PaidApi), "独立付费 API");

        let cancel = CancellationToken::new();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(!should_continue_pipeline_fallback(
            &AppError::new(ErrorKind::Network, "网页读取超时"),
            &cancelled
        ));
        assert!(should_continue_pipeline_fallback(
            &AppError::invalid("网页未提取到足够正文（SPA 空壳）"),
            &cancel
        ));
        for message in [
            "分页游标格式无效，请不传 cursor 从头读取",
            "网页 URL 格式无效",
            "仅支持 HTTP/HTTPS 协议",
        ] {
            assert!(!should_continue_pipeline_fallback(
                &AppError::invalid(message),
                &cancel
            ));
        }
        assert!(should_continue_pipeline_fallback(
            &AppError::invalid("不支持的网页内容类型 'application/pdf'"),
            &cancel
        ));
        for kind in [
            ErrorKind::Auth,
            ErrorKind::RateLimit,
            ErrorKind::Provider,
            ErrorKind::Network,
        ] {
            assert!(should_continue_pipeline_fallback(
                &AppError::new(kind, "step failed"),
                &cancel
            ));
        }
        assert!(!should_continue_pipeline_fallback(
            &AppError::new(ErrorKind::Internal, "internal"),
            &cancel
        ));

        assert_eq!(parse_step_cursor(None), (None, None));
        assert_eq!(parse_step_cursor(Some("   ")), (None, None));
        assert_eq!(
            parse_step_cursor(Some("s:step|v:1")),
            (Some("step"), Some("v:1"))
        );
        assert_eq!(
            parse_step_cursor(Some("s:|v:1")),
            (None, Some("s:|v:1"))
        );
        assert_eq!(
            parse_step_cursor(Some("s:step|")),
            (None, Some("s:step|"))
        );
        assert_eq!(parse_step_cursor(Some("v:1")), (None, Some("v:1")));

        assert_eq!(encode_step_cursor("", "v:1"), "v:1");
        assert_eq!(encode_step_cursor("step", "s:step|v:1"), "s:step|v:1");
        let long_step = "a".repeat(100);
        let raw = "b".repeat(30);
        assert_eq!(encode_step_cursor(&long_step, &raw), raw);
        assert_eq!(encode_step_cursor("step", "v:1"), "s:step|v:1");

        let paid = ResolvedFetchStep {
            id: "paid".into(),
            target: FetchStepTarget::LocalHttp,
            display_name: "Paid".into(),
            source_label: "测试".into(),
            cost_tier: FetchCostTier::PaidApi,
            endpoint_display: "https://example.com".into(),
            is_local_endpoint: false,
            cost_note: String::new(),
            adapter_kind: Some(FetchProviderKind::Firecrawl),
            executor: ResolvedFetchExecutor::LocalHttp,
        };
        assert!(!step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::LocalOnly,
            ToolApprovalPolicy::Ask,
            true
        ));
        assert!(!step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Ask,
            false
        ));
        assert!(step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Allow,
            false
        ));
        assert!(step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Ask,
            true
        ));
        assert!(!step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::AutoFallback,
            ToolApprovalPolicy::Ask,
            false
        ));
        assert!(step_requires_confirmation(
            &paid,
            FetchPaidFallbackPolicy::AutoFallback,
            ToolApprovalPolicy::Ask,
            true
        ));
        let local_http = local_http_step("lh");
        assert!(!step_requires_confirmation(
            &local_http,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Ask,
            true
        ));
        let local_browser = local_browser_step("lb");
        assert!(!step_requires_confirmation(
            &local_browser,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Ask,
            false
        ));
        assert!(step_requires_confirmation(
            &local_browser,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Ask,
            true
        ));
        assert!(!step_requires_confirmation(
            &local_browser,
            FetchPaidFallbackPolicy::AskBeforePaid,
            ToolApprovalPolicy::Allow,
            true
        ));
        assert_eq!(
            describe_step_summary(&local_http),
            "本地静态抓取 [免费 · 本地]"
        );
        assert_eq!(
            describe_step_summary(&paid),
            "Paid [Firecrawl · 独立付费 API]"
        );
    }

    #[test]
    fn resolves_reused_targets_and_cost_tiers_from_db() {
        let conn = repo::test_conn();
        let creds = Arc::new(InMemoryCredentialStore::new());
        let zhipu = repo::provider::create(
            &conn,
            &NewProvider {
                name: "智谱".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        creds.set(&zhipu.id, "zp-key").unwrap();

        let model_target = FetchStepTarget::ReusedModelProvider {
            provider_id: zhipu.id.clone(),
            adapter_kind: FetchProviderKind::Zhipu,
        };
        let (display, kind, tier, endpoint, adapter) =
            resolve_reused_target_for_test(&conn, creds.clone(), &model_target).unwrap();
        assert!(display.contains("复用模型"));
        assert_eq!(kind, FetchProviderKind::Zhipu);
        assert_eq!(tier, FetchCostTier::ReusedQuota);
        assert_eq!(
            endpoint,
            crate::tools::web_fetch_providers::ZHIPU_READER_ENDPOINT
        );
        assert_eq!(adapter.kind(), FetchProviderKind::Zhipu);
        assert_eq!(adapter.display_name(), display);
        assert_eq!(adapter.endpoint_url(), endpoint);

        let model_mismatch = match resolve_reused_target_for_test(
            &conn,
            creds.clone(),
            &FetchStepTarget::ReusedModelProvider {
                provider_id: zhipu.id.clone(),
                adapter_kind: FetchProviderKind::Firecrawl,
            },
        ) {
            Ok(_) => panic!("mismatched model adapter should fail"),
            Err(err) => err,
        };
        assert!(model_mismatch
            .message
            .contains("该模型厂商不支持所选网页读取适配器"));

        let tavily =
            repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily").unwrap();
        creds.set(&tavily.credential_ref, "tv-key").unwrap();
        let search_target = FetchStepTarget::ReusedSearchProvider {
            search_provider_id: tavily.id.clone(),
            adapter_kind: FetchProviderKind::Tavily,
        };
        let (display, kind, tier, endpoint, adapter) =
            resolve_reused_target_for_test(&conn, creds.clone(), &search_target).unwrap();
        assert!(display.contains("复用搜索"));
        assert_eq!(kind, FetchProviderKind::Tavily);
        assert_eq!(tier, FetchCostTier::ReusedQuota);
        assert_eq!(
            endpoint,
            crate::tools::web_fetch_providers::TAVILY_EXTRACT_ENDPOINT
        );
        assert_eq!(adapter.kind(), FetchProviderKind::Tavily);
        assert_eq!(adapter.display_name(), display);
        assert_eq!(adapter.endpoint_url(), endpoint);

        let search_mismatch = match resolve_reused_target_for_test(
            &conn,
            creds.clone(),
            &FetchStepTarget::ReusedSearchProvider {
                search_provider_id: tavily.id.clone(),
                adapter_kind: FetchProviderKind::Exa,
            },
        ) {
            Ok(_) => panic!("mismatched search adapter should fail"),
            Err(err) => err,
        };
        assert!(search_mismatch
            .message
            .contains("该搜索服务商不支持所选网页提取适配器"));

        for unsupported in [
            FetchStepTarget::LocalHttp,
            FetchStepTarget::LocalBrowser,
            FetchStepTarget::FetchProvider {
                fetch_provider_id: "x".into(),
            },
        ] {
            let err = match resolve_reused_target_for_test(&conn, creds.clone(), &unsupported) {
                Ok(_) => panic!("unsupported target should fail"),
                Err(err) => err,
            };
            assert!(err
                .message
                .contains("仅支持对模型接入提供商或搜索提供商复用项发起此测试"));
        }

        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &FetchStepTarget::LocalHttp),
            FetchCostTier::FreeLocal
        );
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &FetchStepTarget::LocalBrowser),
            FetchCostTier::FreeLocal
        );
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &model_target),
            FetchCostTier::ReusedQuota
        );
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &search_target),
            FetchCostTier::ReusedQuota
        );
        let jina = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Jina,
                name: "Jina".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        let jina_target = FetchStepTarget::FetchProvider {
            fetch_provider_id: jina.id.clone(),
        };
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &jina_target),
            FetchCostTier::FreeRemote
        );
        creds.set(&jina.credential_ref, "jina-key").unwrap();
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &jina_target),
            FetchCostTier::PaidApi
        );
        let missing_target = FetchStepTarget::FetchProvider {
            fetch_provider_id: "missing".into(),
        };
        assert_eq!(
            target_cost_tier_from_db(&conn, creds.as_ref(), &missing_target),
            FetchCostTier::PaidApi
        );
    }

    struct StaticBrowserBackend {
        page: BrowserRenderedPage,
    }

    #[async_trait]
    impl BrowserBackend for StaticBrowserBackend {
        async fn load_page(
            &self,
            _request: BrowserLoadRequest,
            _cancel: CancellationToken,
        ) -> AppResult<BrowserRenderedPage> {
            Ok(self.page.clone())
        }
    }

    struct StaticRemoteAdapter {
        final_url: String,
        title: Option<String>,
        markdown: String,
    }

    #[async_trait]
    impl RemoteFetchAdapter for StaticRemoteAdapter {
        fn kind(&self) -> FetchProviderKind {
            FetchProviderKind::Firecrawl
        }

        fn display_name(&self) -> &str {
            "Mock Remote"
        }

        fn endpoint_url(&self) -> &str {
            "https://mock.example/scrape"
        }

        async fn fetch_markdown(
            &self,
            _url: &str,
            _options: &RemoteFetchOptions,
            _cancel: CancellationToken,
        ) -> AppResult<RemoteFetchedPage> {
            Ok(RemoteFetchedPage {
                final_url: self.final_url.clone(),
                title: self.title.clone(),
                markdown: self.markdown.clone(),
                retrieved_at: 123,
                provider_display_name: "Mock Remote".into(),
                retrieval_mode: "thirdPartyApi:firecrawl".into(),
            })
        }
    }

    #[tokio::test]
    async fn executes_local_browser_and_remote_steps_with_pinned_cursors() {
        let step = local_browser_step("local-browser");
        let args = WebFetchArgs {
            url: "https://example.com/page".into(),
            cursor: None,
            max_chars: Some(200),
            extract_depth: None,
        };
        let err = execute_resolved_step(&step, &args, None, None, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("未启用本地内部浏览器后端"));

        let long_html = format!(
            "<html><title>长文</title><body><h1>标题</h1>{}</body></html>",
            (1..=8)
                .map(|i| format!(
                    "<p>这是第 {i} 段足够长的中文正文内容，用于验证本地浏览器步骤分页与步骤游标包装。</p>"
                ))
                .collect::<String>()
        );
        let backend = StaticBrowserBackend {
            page: BrowserRenderedPage {
                requested_url: "https://example.com/page".into(),
                final_url: "https://example.com/page".into(),
                title: "长文".into(),
                html: long_html,
                inner_text: String::new(),
                search_hits: vec![],
                challenge_detected: None,
                retrieved_at: 1,
            },
        };
        let exec = execute_resolved_step(
            &step,
            &args,
            None,
            Some(&backend),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let next = exec.snapshot.next_cursor.expect("local browser truncates");
        assert!(next.starts_with("s:local-browser|"));
        assert!(exec
            .output
            .content
            .contains(&format!("Next Cursor: {next}")));

        let long_markdown = format!(
            "{}",
            (1..=8)
                .map(|i| format!(
                    "第 {i} 段足够长的 Markdown 正文内容，用于验证远程适配器步骤分页与游标包装。\n\n"
                ))
                .collect::<String>()
        );
        let adapter = StaticRemoteAdapter {
            final_url: "not a valid url".into(),
            title: None,
            markdown: long_markdown,
        };
        let remote_step = ResolvedFetchStep {
            id: "remote-step".into(),
            target: FetchStepTarget::FetchProvider {
                fetch_provider_id: "mock".into(),
            },
            display_name: "Mock Remote".into(),
            source_label: "检索提供商".into(),
            cost_tier: FetchCostTier::PaidApi,
            endpoint_display: "https://mock.example/scrape".into(),
            is_local_endpoint: false,
            cost_note: String::new(),
            adapter_kind: Some(FetchProviderKind::Firecrawl),
            executor: ResolvedFetchExecutor::Remote(Arc::new(adapter)),
        };
        let remote_args = WebFetchArgs {
            url: "https://example.com/page".into(),
            cursor: None,
            max_chars: Some(200),
            extract_depth: Some("advanced".into()),
        };
        let exec = execute_resolved_step(
            &remote_step,
            &remote_args,
            None,
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let next = exec.snapshot.next_cursor.expect("remote truncates");
        assert!(next.starts_with("s:remote-step|"));
        assert!(exec
            .output
            .content
            .contains(&format!("Next Cursor: {next}")));
        assert_eq!(exec.snapshot.title, "not a valid url");
    }
}
