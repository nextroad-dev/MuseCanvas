//! Multi-provider web fetch commands (model reuse, search reuse, 11 standalone providers,
//! and custom cost-tiered fallback pipeline).
//! API keys only cross the Tauri boundary into `CredentialStore` and are never returned.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ErrorKind, FetchOverview, FetchPipelineConfig, FetchProviderCreateInput,
    FetchProviderInfo, FetchProviderTestPreview, FetchProviderTestResult,
    FetchProviderUpdateInput, FetchStepTarget, FetchTestStatus,
};
use crate::repo;
use crate::tools::web_fetch_pipeline::{
    build_fetch_overview, has_non_empty_cred, resolve_reused_target_for_test,
    target_cost_tier_from_db,
};
use crate::tools::web_fetch_providers::{
    cost_note_for, resolve_endpoint_url, HttpRemoteFetchAdapter, RemoteFetchAdapter,
    RemoteFetchConfig, RemoteFetchOptions, PROVIDER_TEST_URL,
};
use crate::AppState;
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;

const MAX_KEY_CHARS: usize = 4_096;

fn validate_key(key: &str) -> AppResult<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_KEY_CHARS {
        return Err(AppError::invalid(
            "fetch API key must be between 1 and 4096 characters",
        ));
    }
    Ok(trimmed)
}

fn build_info(state: &AppState, rec: repo::fetch::FetchProviderRecord) -> AppResult<FetchProviderInfo> {
    let has_key = has_non_empty_cred(state.creds.as_ref(), &rec.credential_ref)?;
    Ok(rec.into_info(has_key))
}

#[tauri::command]
pub fn fetch_overview_get(state: State<'_, AppState>) -> AppResult<FetchOverview> {
    get_overview(&state)
}

fn get_overview(state: &AppState) -> AppResult<FetchOverview> {
    let conn = lock_db(state)?;
    build_fetch_overview(&conn, state.creds.as_ref())
}

#[tauri::command]
pub fn fetch_pipeline_update(
    state: State<'_, AppState>,
    config: FetchPipelineConfig,
) -> AppResult<FetchOverview> {
    update_pipeline(&state, config)
}

fn update_pipeline(state: &AppState, config: FetchPipelineConfig) -> AppResult<FetchOverview> {
    let conn = lock_db(state)?;
    let _ = repo::fetch::save_pipeline_config(&conn, config)?;
    build_fetch_overview(&conn, state.creds.as_ref())
}

#[tauri::command]
pub fn fetch_provider_create(
    state: State<'_, AppState>,
    input: FetchProviderCreateInput,
) -> AppResult<FetchProviderInfo> {
    create_provider(&state, input)
}

fn create_provider(
    state: &AppState,
    input: FetchProviderCreateInput,
) -> AppResult<FetchProviderInfo> {
    let trimmed_key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_key)
        .transpose()?
        .map(str::to_owned);

    if trimmed_key.is_none() && !input.auth_optional {
        return Err(AppError::invalid("请输入 API Key / Token，或开启允许无密钥模式"));
    }

    let rec = {
        let conn = lock_db(state)?;
        repo::fetch::create(&conn, &input)?
    };

    if let Some(ref key) = trimmed_key {
        if let Err(err) = state.creds.set(&rec.credential_ref, key) {
            if let Ok(conn) = lock_db(state) {
                let _ = repo::fetch::delete(&conn, &rec.id);
            }
            return Err(err);
        }
    }

    if input.add_to_pipeline {
        let conn = lock_db(state)?;
        let new_tier = rec.cost_tier(trimmed_key.is_some());
        let _ = repo::fetch::append_step_by_cost_tier(
            &conn,
            FetchStepTarget::FetchProvider {
                fetch_provider_id: rec.id.clone(),
            },
            new_tier,
            true,
            |target| target_cost_tier_from_db(&conn, state.creds.as_ref(), target),
        )?;
    }

    build_info(state, rec)
}

#[tauri::command]
pub fn fetch_provider_update(
    state: State<'_, AppState>,
    input: FetchProviderUpdateInput,
) -> AppResult<FetchProviderInfo> {
    update_provider(&state, input)
}

fn update_provider(
    state: &AppState,
    input: FetchProviderUpdateInput,
) -> AppResult<FetchProviderInfo> {
    let rec = {
        let conn = lock_db(state)?;
        repo::fetch::update(&conn, &input)?
    };
    build_info(state, rec)
}

#[tauri::command]
pub fn fetch_provider_set_key(
    state: State<'_, AppState>,
    id: String,
    key: String,
) -> AppResult<FetchProviderInfo> {
    set_provider_key(&state, &id, &key)
}

fn set_provider_key(state: &AppState, id: &str, key: &str) -> AppResult<FetchProviderInfo> {
    let key = validate_key(key)?;
    let rec = repo::fetch::get(&*lock_db(state)?, id)?;
    state.creds.set(&rec.credential_ref, key)?;
    let updated = {
        let conn = lock_db(state)?;
        repo::fetch::bump_revision(&conn, id)?
    };
    build_info(state, updated)
}

#[tauri::command]
pub fn fetch_provider_clear_key(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<FetchProviderInfo> {
    clear_provider_key(&state, &id)
}

fn clear_provider_key(state: &AppState, id: &str) -> AppResult<FetchProviderInfo> {
    let rec = repo::fetch::get(&*lock_db(state)?, id)?;
    state.creds.delete(&rec.credential_ref)?;
    let updated = {
        let conn = lock_db(state)?;
        repo::fetch::bump_revision(&conn, id)?
    };
    build_info(state, updated)
}

#[tauri::command]
pub fn fetch_provider_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete_provider(&state, &id)
}

fn delete_provider(state: &AppState, id: &str) -> AppResult<()> {
    let rec = repo::fetch::get(&*lock_db(state)?, id)?;
    // Delete secret first so a credential store failure never leaves orphaned credentials behind.
    state.creds.delete(&rec.credential_ref)?;
    let conn = lock_db(state)?;
    repo::fetch::delete(&conn, id)?;
    let _ = repo::fetch::remove_steps_for_fetch_provider(&conn, id);
    Ok(())
}

/// Non-network preview before sending a live test scrape request.
#[tauri::command]
pub fn fetch_provider_test_preview(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<FetchProviderTestPreview> {
    let conn = lock_db(&state)?;
    let rec = repo::fetch::get(&conn, &id)?;
    let has_key = has_non_empty_cred(state.creds.as_ref(), &rec.credential_ref)?;
    let endpoint = resolve_endpoint_url(rec.kind, rec.base_url.as_deref(), rec.account_id.as_deref())?;
    let cost_tier = rec.cost_tier(has_key);
    Ok(FetchProviderTestPreview {
        provider_name: rec.name,
        kind: rec.kind,
        cost_tier,
        endpoint,
        test_url: PROVIDER_TEST_URL.to_owned(),
        potential_cost_note: cost_note_for(rec.kind, cost_tier, has_key),
    })
}

#[tauri::command]
pub async fn fetch_provider_test(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<FetchProviderTestResult> {
    let rec = {
        let conn = lock_db(&state)?;
        let rec = repo::fetch::get(&conn, &id)?;
        let ep = resolve_endpoint_url(rec.kind, rec.base_url.as_deref(), rec.account_id.as_deref())?;
        crate::runtime::ensure_outbound_allowed(&conn, &ep, "fetch", None, None)?;
        rec
    };
    let endpoint =
        resolve_endpoint_url(rec.kind, rec.base_url.as_deref(), rec.account_id.as_deref())?;
    let adapter = HttpRemoteFetchAdapter::new(
        RemoteFetchConfig {
            kind: rec.kind,
            display_name: rec.name.clone(),
            endpoint: endpoint.clone(),
            credential_ref: Some(rec.credential_ref.clone()),
            auth_optional: rec.auth_optional,
        },
        state.creds.clone(),
    )?;

    let started = Instant::now();
    let cancel = CancellationToken::new();
    let inflight_key = format!("fetch-test:{id}:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let result = adapter
        .fetch_markdown(
            PROVIDER_TEST_URL,
            &RemoteFetchOptions::default(),
            cancel.clone(),
        )
        .await;
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let (status, error_msg, message, title, excerpt_chars) = match result {
        Ok(page) => {
            let bytes = page.markdown.len() as u64;
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "fetch",
                bytes,
                "allowed",
                None,
                Some(&inflight_key),
            );
            let chars = page.markdown.chars().count();
            (
                FetchTestStatus::Ok,
                None,
                format!("连接成功，提取正文约 {chars} 字符。"),
                page.title,
                chars,
            )
        }
        Err(err) => {
            let audit_outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "fetch",
                0,
                audit_outcome,
                None,
                Some(&inflight_key),
            );
            let status = match err.kind {
                ErrorKind::Auth => FetchTestStatus::AuthFailed,
                ErrorKind::RateLimit => FetchTestStatus::RateLimited,
                _ => FetchTestStatus::Error,
            };
            let msg = err.message;
            (status, Some(msg.clone()), msg, None, 0)
        }
    };

    let updated = {
        let conn = lock_db(&state)?;
        repo::fetch::record_test_result(&conn, &id, status, error_msg.as_deref())?
    };

    Ok(FetchProviderTestResult {
        provider: Some(build_info(&state, updated)?),
        status,
        duration_ms,
        message,
        title,
        excerpt_chars,
    })
}

/// Non-network preview before testing a reused model/search provider candidate.
#[tauri::command]
pub fn fetch_reused_test_preview(
    state: State<'_, AppState>,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestPreview> {
    let conn = lock_db(&state)?;
    let (name, kind, cost_tier, endpoint, _) =
        resolve_reused_target_for_test(&conn, state.creds.clone(), &target)?;
    Ok(FetchProviderTestPreview {
        provider_name: name,
        kind,
        cost_tier,
        endpoint,
        test_url: PROVIDER_TEST_URL.to_owned(),
        potential_cost_note: cost_note_for(kind, cost_tier, true),
    })
}

#[tauri::command]
pub async fn fetch_reused_test(
    state: State<'_, AppState>,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestResult> {
    fetch_reused_test_inner(&state, target).await
}

pub(crate) async fn fetch_reused_test_inner(
    state: &AppState,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestResult> {
    let (endpoint, adapter) = {
        let conn = lock_db(state)?;
        let (_, _, _, endpoint, adapter) =
            resolve_reused_target_for_test(&conn, state.creds.clone(), &target)?;
        crate::runtime::ensure_outbound_allowed(&conn, &endpoint, "fetch", None, None)?;
        (endpoint, adapter)
    };

    let started = Instant::now();
    let cancel = CancellationToken::new();
    let inflight_key = format!("fetch-reused-test:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let result = adapter
        .fetch_markdown(
            PROVIDER_TEST_URL,
            &RemoteFetchOptions::default(),
            cancel.clone(),
        )
        .await;
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let (status, message, title, excerpt_chars) = match result {
        Ok(page) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "fetch",
                page.markdown.len() as u64,
                "allowed",
                None,
                Some(&inflight_key),
            );
            let chars = page.markdown.chars().count();
            (
                FetchTestStatus::Ok,
                format!("复用连接成功，提取正文约 {chars} 字符。"),
                page.title,
                chars,
            )
        }
        Err(err) => {
            let audit_outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint,
                "fetch",
                0,
                audit_outcome,
                None,
                Some(&inflight_key),
            );
            let status = match err.kind {
                ErrorKind::Auth => FetchTestStatus::AuthFailed,
                ErrorKind::RateLimit => FetchTestStatus::RateLimited,
                _ => FetchTestStatus::Error,
            };
            (status, err.message, None, 0)
        }
    };

    Ok(FetchProviderTestResult {
        provider: None,
        status,
        duration_ms,
        message,
        title,
        excerpt_chars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CredentialStore, FetchCostTier, FetchProviderKind, InMemoryCredentialStore};
    use crate::AppState;
    use std::sync::Arc;

    #[test]
    fn crud_isolates_credentials_and_updates_pipeline() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds.clone());

        let fc = create_provider(
            &state,
            FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "Firecrawl Main".into(),
                api_key: Some("  fc-top-secret  ".into()),
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        assert!(fc.has_key);
        assert_eq!(fc.cost_tier, FetchCostTier::PaidApi);

        // No secret ever reaches SQLite.
        let dump: String = lock_db(&state)
            .unwrap()
            .query_row(
                "SELECT group_concat(id || name || credential_ref) FROM fetch_providers",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!dump.contains("fc-top-secret"));

        // Automatically added to pipeline.
        let overview = get_overview(&state).unwrap();
        assert_eq!(overview.config.steps.len(), 3);
        assert_eq!(overview.fetch_providers.len(), 1);

        // Clearing key bumps revision; deleting provider cleans pipeline & creds.
        let cleared = clear_provider_key(&state, &fc.id).unwrap();
        assert!(!cleared.has_key);
        assert_eq!(cleared.revision, 2);

        let restored = set_provider_key(&state, &fc.id, "fc-secret-2").unwrap();
        assert!(restored.has_key);
        assert_eq!(restored.revision, 3);

        delete_provider(&state, &fc.id).unwrap();
        let after = get_overview(&state).unwrap();
        assert_eq!(after.fetch_providers.len(), 0);
        assert_eq!(after.config.steps.len(), 2);
        assert!(creds
            .get(&repo::fetch::credential_ref_for(
                FetchProviderKind::Firecrawl,
                &fc.id
            ))
            .unwrap()
            .is_none());
    }
}
