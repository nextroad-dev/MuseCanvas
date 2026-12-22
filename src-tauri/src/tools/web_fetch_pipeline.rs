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
            let endpoint = adapter.endpoint_url().to_owned();
            let destination = if endpoint.trim().is_empty() {
                step.endpoint_display.clone()
            } else {
                endpoint
            };
            if cancel.is_cancelled() {
                crate::commands::settings::record_outbound_audit_shared(
                    None,
                    &destination,
                    "fetch",
                    0,
                    "cancelled",
                    None,
                    Some(&step.id),
                );
                return Err(AppError::new(ErrorKind::Network, "网页抓取已取消"));
            }
            crate::commands::settings::ensure_outbound_allowed_shared(
                None,
                &destination,
                "fetch",
                None,
                Some(&step.id),
            )?;
            let options = RemoteFetchOptions {
                extract_depth: args.extract_depth.clone(),
            };
            let page = match adapter
                .fetch_markdown(&args.url, &options, cancel.clone())
                .await
            {
                Ok(page) => {
                    crate::commands::settings::record_outbound_audit_shared(
                        None,
                        &destination,
                        "fetch",
                        page.markdown.len() as u64,
                        "allowed",
                        None,
                        Some(&step.id),
                    );
                    page
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        crate::commands::settings::record_outbound_audit_shared(
                            None,
                            &destination,
                            "fetch",
                            0,
                            "cancelled",
                            None,
                            Some(&step.id),
                        );
                    } else if !err.message.contains("严格离线") {
                        crate::commands::settings::record_outbound_audit_shared(
                            None,
                            &destination,
                            "fetch",
                            0,
                            "error",
                            None,
                            Some(&step.id),
                        );
                    }
                    return Err(err);
                }
            };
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

    struct CountingRemoteAdapter {
        endpoint: &'static str,
        markdown: String,
        fail: bool,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl RemoteFetchAdapter for CountingRemoteAdapter {
        fn kind(&self) -> FetchProviderKind {
            FetchProviderKind::Firecrawl
        }
        fn display_name(&self) -> &str {
            "Remote Test"
        }
        fn endpoint_url(&self) -> &str {
            self.endpoint
        }
        async fn fetch_markdown(
            &self,
            url: &str,
            _options: &RemoteFetchOptions,
            _cancel: CancellationToken,
        ) -> AppResult<super::super::web_fetch_providers::RemoteFetchedPage> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail {
                return Err(AppError::new(ErrorKind::Network, "upstream failed"));
            }
            Ok(super::super::web_fetch_providers::RemoteFetchedPage {
                final_url: url.to_owned(),
                title: Some("Remote Title".into()),
                markdown: self.markdown.clone(),
                retrieved_at: 1_700_000_000_000,
                provider_display_name: "Remote Test".into(),
                retrieval_mode: "thirdPartyApi:firecrawl".into(),
            })
        }
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    #[tokio::test]
    async fn remote_pipeline_step_enforces_db_offline_and_audits_allowed_error_cancelled() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let conn = repo::test_conn();
        let db = Arc::new(std::sync::Mutex::new(conn));
        crate::commands::settings::register_outbound_db(&db);
        {
            let conn = db.lock().unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let markdown = "# Remote Title\n\nRemote fetched body for audit test.".to_owned();
        let step = ResolvedFetchStep {
            id: "remote-step-1".into(),
            target: FetchStepTarget::FetchProvider {
                fetch_provider_id: "remote-1".into(),
            },
            display_name: "Remote Test".into(),
            source_label: "remote".into(),
            cost_tier: FetchCostTier::PaidApi,
            endpoint_display: "https://api.remote.example.test:9443/scrape".into(),
            is_local_endpoint: false,
            cost_note: String::new(),
            adapter_kind: Some(FetchProviderKind::Firecrawl),
            executor: ResolvedFetchExecutor::Remote(Arc::new(CountingRemoteAdapter {
                endpoint: "https://api.remote.example.test:9443/scrape",
                markdown: markdown.clone(),
                fail: false,
                calls: calls.clone(),
            })),
        };
        let args = WebFetchArgs {
            url: "https://example.com/article".into(),
            cursor: None,
            max_chars: Some(12_000),
            extract_depth: None,
        };

        let err = execute_resolved_step(&step, &args, None, None, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        {
            let conn = db.lock().unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert_eq!(logs.len(), 1);
            assert_eq!(logs[0].destination, "api.remote.example.test:9443");
            assert_eq!(logs[0].category, "fetch");
            assert_eq!(logs[0].outcome, "blocked_offline");
            assert_eq!(logs[0].request_id.as_deref(), Some("remote-step-1"));
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        let exec = execute_resolved_step(&step, &args, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert!(exec.output.content.contains("Remote fetched body"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let failing_step = ResolvedFetchStep {
            id: "remote-step-fail".into(),
            executor: ResolvedFetchExecutor::Remote(Arc::new(CountingRemoteAdapter {
                endpoint: "https://api.remote.example.test:9443/scrape",
                markdown: markdown.clone(),
                fail: true,
                calls: calls.clone(),
            })),
            ..step.clone()
        };
        let err = execute_resolved_step(
            &failing_step,
            &args,
            None,
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("failed"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let err = execute_resolved_step(&step, &args, None, None, cancelled)
            .await
            .unwrap_err();
        assert!(err.message.contains("取消"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let conn = db.lock().unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
        let by_outcome = |outcome: &str| {
            logs.iter()
                .find(|l| l.outcome == outcome && l.request_id.as_deref() != Some("remote-step-fail"))
                .cloned()
        };
        let allowed = by_outcome("allowed").unwrap();
        assert_eq!(allowed.bytes, markdown.len() as u64);
        assert_eq!(allowed.destination, "api.remote.example.test:9443");
        let error_row = logs
            .iter()
            .find(|l| l.outcome == "error" && l.request_id.as_deref() == Some("remote-step-fail"))
            .unwrap();
        assert_eq!(error_row.bytes, 0);
        let cancelled_row = by_outcome("cancelled").unwrap();
        assert_eq!(cancelled_row.bytes, 0);
    }
}
