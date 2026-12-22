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

fn fetch_provider_test_preview_impl(
    state: &AppState,
    id: &str,
) -> AppResult<FetchProviderTestPreview> {
    let conn = lock_db(state)?;
    let rec = repo::fetch::get(&conn, id)?;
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

/// Non-network preview before sending a live test scrape request.
#[tauri::command]
pub fn fetch_provider_test_preview(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<FetchProviderTestPreview> {
    fetch_provider_test_preview_impl(&state, &id)
}

fn classify_fetch_error(kind: ErrorKind) -> FetchTestStatus {
    match kind {
        ErrorKind::Auth => FetchTestStatus::AuthFailed,
        ErrorKind::RateLimit => FetchTestStatus::RateLimited,
        _ => FetchTestStatus::Error,
    }
}

async fn fetch_provider_test_async(
    state: &AppState,
    id: &str,
) -> AppResult<FetchProviderTestResult> {
    let rec = {
        let conn = lock_db(state)?;
        repo::fetch::get(&conn, id)?
    };
    let endpoint =
        resolve_endpoint_url(rec.kind, rec.base_url.as_deref(), rec.account_id.as_deref())?;
    let adapter = HttpRemoteFetchAdapter::new(
        RemoteFetchConfig {
            kind: rec.kind,
            display_name: rec.name.clone(),
            endpoint,
            credential_ref: Some(rec.credential_ref.clone()),
            auth_optional: rec.auth_optional,
        },
        state.creds.clone(),
    )?;

    let started = Instant::now();
    let result = adapter
        .fetch_markdown(
            PROVIDER_TEST_URL,
            &RemoteFetchOptions::default(),
            CancellationToken::new(),
        )
        .await;
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let (status, error_msg, message, title, excerpt_chars) = match result {
        Ok(page) => {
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
            let status = classify_fetch_error(err.kind);
            let msg = err.message;
            (status, Some(msg.clone()), msg, None, 0)
        }
    };

    finish_provider_test(state, id, status, error_msg.as_deref(), duration_ms, message, title, excerpt_chars)
}

fn finish_provider_test(
    state: &AppState,
    id: &str,
    status: FetchTestStatus,
    error_msg: Option<&str>,
    duration_ms: u64,
    message: String,
    title: Option<String>,
    excerpt_chars: usize,
) -> AppResult<FetchProviderTestResult> {
    let updated = {
        let conn = lock_db(state)?;
        repo::fetch::record_test_result(&conn, id, status, error_msg)?
    };

    Ok(FetchProviderTestResult {
        provider: Some(build_info(state, updated)?),
        status,
        duration_ms,
        message,
        title,
        excerpt_chars,
    })
}

#[tauri::command]
pub async fn fetch_provider_test(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<FetchProviderTestResult> {
    fetch_provider_test_async(&state, &id).await
}

/// Non-network preview before testing a reused model/search provider candidate.
#[tauri::command]
pub fn fetch_reused_test_preview(
    state: State<'_, AppState>,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestPreview> {
    reused_test_preview(&state, target)
}

fn reused_test_preview(
    state: &AppState,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestPreview> {
    let conn = lock_db(state)?;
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

fn reused_test_success(
    page: crate::tools::web_fetch_providers::RemoteFetchedPage,
) -> FetchProviderTestResult {
    let chars = page.markdown.chars().count();
    FetchProviderTestResult {
        provider: None,
        status: FetchTestStatus::Ok,
        duration_ms: 0,
        message: format!("复用连接成功，提取正文约 {chars} 字符。"),
        title: page.title,
        excerpt_chars: chars,
    }
}

fn reused_test_error(err: AppError) -> FetchProviderTestResult {
    FetchProviderTestResult {
        provider: None,
        status: classify_fetch_error(err.kind),
        duration_ms: 0,
        message: err.message,
        title: None,
        excerpt_chars: 0,
    }
}

async fn fetch_reused_test_impl(
    state: &AppState,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestResult> {
    let adapter = {
        let conn = lock_db(state)?;
        let (_, _, _, _, adapter) =
            resolve_reused_target_for_test(&conn, state.creds.clone(), &target)?;
        adapter
    };

    let started = Instant::now();
    let result = adapter
        .fetch_markdown(
            PROVIDER_TEST_URL,
            &RemoteFetchOptions::default(),
            CancellationToken::new(),
        )
        .await;
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let mut outcome = match result {
        Ok(page) => reused_test_success(page),
        Err(err) => reused_test_error(err),
    };
    outcome.duration_ms = duration_ms;
    Ok(outcome)
}

#[tauri::command]
pub async fn fetch_reused_test(
    state: State<'_, AppState>,
    target: FetchStepTarget,
) -> AppResult<FetchProviderTestResult> {
    fetch_reused_test_impl(&state, target).await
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

    use crate::contract::{
        FetchPipelineConfig, FetchPipelineStep, NewProvider, Protocol, SearchProviderKind,
    };
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::Router;

    #[derive(Default)]
    struct FailingStore {
        inner: InMemoryCredentialStore,
        fail_set: bool,
        fail_get: std::sync::atomic::AtomicBool,
        fail_delete: bool,
    }

    impl CredentialStore for FailingStore {
        fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
            if self.fail_set {
                return Err(AppError::internal("store set failed"));
            }
            self.inner.set(provider_id, secret)
        }
        fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
            if self.fail_get.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(AppError::internal("store get failed"));
            }
            self.inner.get(provider_id)
        }
        fn delete(&self, provider_id: &str) -> AppResult<()> {
            if self.fail_delete {
                return Err(AppError::internal("store delete failed"));
            }
            self.inner.delete(provider_id)
        }
    }

    fn create_input(kind: FetchProviderKind, name: &str) -> FetchProviderCreateInput {
        FetchProviderCreateInput {
            kind,
            name: name.into(),
            api_key: Some("key".into()),
            base_url: None,
            account_id: None,
            auth_optional: false,
            add_to_pipeline: false,
        }
    }

    #[test]
    fn validation_error_paths_and_update_preview_delete_errors() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds.clone());

        assert_eq!(validate_key("").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(
            validate_key(&"x".repeat(MAX_KEY_CHARS + 1)).unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(validate_key("  ok  ").unwrap(), "ok");

        // Missing key without auth_optional is rejected before DB insert.
        let mut input = create_input(FetchProviderKind::Firecrawl, "No key");
        input.api_key = Some("   ".into());
        assert_eq!(
            create_provider(&state, input).unwrap_err().kind,
            ErrorKind::Invalid
        );

        // Keyless Jina is allowed when auth_optional is enabled and not added to pipeline.
        let jina = create_provider(
            &state,
            FetchProviderCreateInput {
                kind: FetchProviderKind::Jina,
                name: "Free Jina".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        assert!(!jina.has_key);
        assert_eq!(get_overview(&state).unwrap().config.steps.len(), 2);

        // Pipeline update persists steps and policy.
        let cfg = FetchPipelineConfig {
            paid_fallback_policy: crate::contract::FetchPaidFallbackPolicy::LocalOnly,
            steps: vec![FetchPipelineStep {
                id: "local-http".into(),
                target: FetchStepTarget::LocalHttp,
                enabled: true,
            }],
        };
        let overview = update_pipeline(&state, cfg).unwrap();
        assert_eq!(
            overview.config.paid_fallback_policy,
            crate::contract::FetchPaidFallbackPolicy::LocalOnly
        );
        assert!(overview.config.steps.iter().any(|s| s.id == "local-http"));
        assert_eq!(overview.config, get_overview(&state).unwrap().config);

        // Preview resolves endpoint/cost and reports not found for missing ids.
        let preview = fetch_provider_test_preview_impl(&state, &jina.id).unwrap();
        assert_eq!(preview.provider_name, "Free Jina");
        assert_eq!(preview.test_url, PROVIDER_TEST_URL);
        assert!(preview.potential_cost_note.contains("Jina"));
        assert_eq!(
            fetch_provider_test_preview_impl(&state, "missing")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Updating and clearing credentials bump revisions; errors propagate.
        let updated = update_provider(
            &state,
            crate::contract::FetchProviderUpdateInput {
                id: jina.id.clone(),
                name: Some("Renamed Jina".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: Some(true),
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Renamed Jina");
        assert_eq!(
            update_provider(
                &state,
                crate::contract::FetchProviderUpdateInput {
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

        let set = set_provider_key(&state, &jina.id, " jina-key ").unwrap();
        assert!(set.has_key);
        let jina_ref = repo::fetch::credential_ref_for(FetchProviderKind::Jina, &jina.id);
        assert_eq!(
            creds.get(&jina_ref).unwrap().as_deref(),
            Some("jina-key")
        );
        assert_eq!(
            set_provider_key(&state, &jina.id, "").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            set_provider_key(&state, "missing", "k").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            clear_provider_key(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Preview for a Cloudflare provider without account id errors from endpoint resolution.
        let cf = create_provider(
            &state,
            FetchProviderCreateInput {
                kind: FetchProviderKind::Cloudflare,
                name: "CF".into(),
                api_key: Some("cf-key".into()),
                base_url: None,
                account_id: Some("acct_123".into()),
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        let cf_preview = fetch_provider_test_preview_impl(&state, &cf.id).unwrap();
        assert!(cf_preview.endpoint.contains("acct_123"));

        delete_provider(&state, &cf.id).unwrap();
        assert_eq!(
            delete_provider(&state, &cf.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn credential_failures_rollback_provider_and_keep_orphans_clean() {
        let store = Arc::new(FailingStore {
            fail_set: true,
            ..Default::default()
        });
        let state = AppState::new(repo::test_conn(), store.clone());
        let err = create_provider(&state, create_input(FetchProviderKind::Firecrawl, "Fail")).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(repo::fetch::list(&*lock_db(&state).unwrap()).unwrap().is_empty());

        // A failing delete must keep the provider row so credentials never become orphaned.
        let failing_delete = Arc::new(FailingStore {
            fail_delete: true,
            ..Default::default()
        });
        let state2 = AppState::new(repo::test_conn(), failing_delete);
        let ok = create_provider(
            &state2,
            FetchProviderCreateInput {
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
        assert_eq!(
            delete_provider(&state2, &ok.id).unwrap_err().kind,
            ErrorKind::Internal
        );
        assert_eq!(repo::fetch::list(&*lock_db(&state2).unwrap()).unwrap().len(), 1);

        // Failing get during overview surfaces the credential error.
        let failing_get = Arc::new(FailingStore::default());
        let state3 = AppState::new(repo::test_conn(), failing_get.clone());
        let failing = create_provider(
            &state3,
            FetchProviderCreateInput {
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
        failing_get
            .fail_get
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            fetch_provider_test_preview_impl(&state3, &failing.id)
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
    }

    #[tokio::test]
    async fn provider_test_reports_success_and_provider_statuses_via_local_mock() {
        let app = Router::new()
            .route(
                "/ok/md",
                post(|| async {
                    axum::Json(serde_json::json!({
                        "success": true,
                        "final_url": "https://example.com/ok",
                        "markdown": { "fit_markdown": "# Hello from mock\n\nBody" },
                        "metadata": { "title": "Mock Title" }
                    }))
                }),
            )
            .route("/auth/md", post(|| async { StatusCode::UNAUTHORIZED }))
            .route("/rate/md", post(|| async { StatusCode::TOO_MANY_REQUESTS }))
            .route("/err/md", post(|| async { StatusCode::INTERNAL_SERVER_ERROR }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{addr}");

        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds);
        let make = |name: &str, path: &str| {
            create_provider(
                &state,
                FetchProviderCreateInput {
                    kind: FetchProviderKind::Crawl4ai,
                    name: name.into(),
                    api_key: Some("k".into()),
                    base_url: Some(format!("{base}{path}")),
                    account_id: None,
                    auth_optional: false,
                    add_to_pipeline: false,
                },
            )
            .unwrap()
        };

        let ok = make("OK", "/ok");
        let result = fetch_provider_test_async(&state, &ok.id).await.unwrap();
        assert_eq!(result.status, FetchTestStatus::Ok);
        assert_eq!(result.title.as_deref(), Some("Mock Title"));
        assert!(result.excerpt_chars > 0);
        assert!(result.message.contains("连接成功"));
        assert_eq!(result.provider.unwrap().last_test_status, Some(FetchTestStatus::Ok));

        for (path, status) in [
            ("/auth", FetchTestStatus::AuthFailed),
            ("/rate", FetchTestStatus::RateLimited),
            ("/err", FetchTestStatus::Error),
        ] {
            let p = make("P", path);
            let r = fetch_provider_test_async(&state, &p.id).await.unwrap();
            assert_eq!(r.status, status, "path {path}");
            assert_eq!(r.excerpt_chars, 0);
            assert!(r.title.is_none());
            assert_eq!(r.provider.unwrap().last_test_status, Some(status));
        }

        // Unknown id fails before any network attempt.
        assert_eq!(
            fetch_provider_test_async(&state, "missing").await.unwrap_err().kind,
            ErrorKind::NotFound
        );
        server.abort();
    }

    #[tokio::test]
    async fn reused_target_preview_test_and_result_helpers() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds.clone());

        // Model reuse candidate without a key fails locally without external network.
        let prov = repo::provider::create(
            &*lock_db(&state).unwrap(),
            &NewProvider {
                name: "Zhipu".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                preset_id: Some("zhipu".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let target = FetchStepTarget::ReusedModelProvider {
            provider_id: prov.id.clone(),
            adapter_kind: FetchProviderKind::Zhipu,
        };
        let preview = reused_test_preview(&state, target.clone()).unwrap();
        assert_eq!(preview.kind, FetchProviderKind::Zhipu);
        assert!(preview.provider_name.contains("复用模型"));
        assert_eq!(preview.cost_tier, FetchCostTier::ReusedQuota);

        let result = fetch_reused_test_impl(&state, target.clone()).await.unwrap();
        assert_eq!(result.status, FetchTestStatus::AuthFailed);
        assert!(result.provider.is_none());
        assert!(result.title.is_none());

        // Search reuse candidate preview works for supported search kinds.
        let search = repo::search::create(
            &*lock_db(&state).unwrap(),
            SearchProviderKind::Tavily,
            "Tavily".into(),
        )
        .unwrap();
        let search_target = FetchStepTarget::ReusedSearchProvider {
            search_provider_id: search.id.clone(),
            adapter_kind: FetchProviderKind::Tavily,
        };
        let search_preview = reused_test_preview(&state, search_target).unwrap();
        assert!(search_preview.provider_name.contains("复用搜索"));
        assert_eq!(search_preview.endpoint, "https://api.tavily.com/extract");

        // Mismatched and unsupported targets are rejected.
        assert!(reused_test_preview(
            &state,
            FetchStepTarget::ReusedModelProvider {
                provider_id: prov.id.clone(),
                adapter_kind: FetchProviderKind::Unifuncs,
            }
        )
        .is_err());
        assert_eq!(
            reused_test_preview(&state, FetchStepTarget::LocalHttp)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            reused_test_preview(
                &state,
                FetchStepTarget::ReusedModelProvider {
                    provider_id: "missing".into(),
                    adapter_kind: FetchProviderKind::Zhipu,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // Pure result helpers cover success formatting and all error classifications.
        let ok = reused_test_success(crate::tools::web_fetch_providers::RemoteFetchedPage {
            final_url: "https://example.com".into(),
            title: Some("T".into()),
            markdown: "12345".into(),
            retrieved_at: 1,
            provider_display_name: "P".into(),
            retrieval_mode: "m".into(),
        });
        assert_eq!(ok.status, FetchTestStatus::Ok);
        assert_eq!(ok.excerpt_chars, 5);
        assert!(ok.message.contains('5'));
        assert_eq!(
            reused_test_error(AppError::new(ErrorKind::RateLimit, "slow")).status,
            FetchTestStatus::RateLimited
        );
        assert_eq!(reused_test_error(AppError::internal("boom")).status, FetchTestStatus::Error);
        assert_eq!(classify_fetch_error(ErrorKind::Auth), FetchTestStatus::AuthFailed);
    }
}
