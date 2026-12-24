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
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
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
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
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
    use crate::contract::{
        CredentialStore, FetchCostTier, FetchProviderKind, InMemoryCredentialStore, NewProvider,
        Protocol, SearchProviderKind,
    };
    use crate::AppState;
    use axum::extract::State as AxumState;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    fn state_arg(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-reference wrapper around a managed value;
        // tests construct it directly instead of booting a full Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    struct FlakyStore {
        inner: InMemoryCredentialStore,
        fail_set: bool,
        fail_get: bool,
        fail_delete: bool,
    }

    impl FlakyStore {
        fn new(fail_set: bool, fail_get: bool, fail_delete: bool) -> Self {
            Self {
                inner: InMemoryCredentialStore::new(),
                fail_set,
                fail_get,
                fail_delete,
            }
        }
    }

    impl CredentialStore for FlakyStore {
        fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
            if self.fail_set {
                return Err(AppError::internal("simulated set failure"));
            }
            self.inner.set(provider_id, secret)
        }
        fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
            if self.fail_get {
                return Err(AppError::internal("simulated get failure"));
            }
            self.inner.get(provider_id)
        }
        fn delete(&self, provider_id: &str) -> AppResult<()> {
            if self.fail_delete {
                return Err(AppError::internal("simulated delete failure"));
            }
            self.inner.delete(provider_id)
        }
    }

    struct GetErrorStore {
        kind: ErrorKind,
        failures_left: Mutex<usize>,
        inner: InMemoryCredentialStore,
    }

    impl GetErrorStore {
        fn new(kind: ErrorKind) -> Self {
            Self {
                kind,
                failures_left: Mutex::new(1),
                inner: InMemoryCredentialStore::new(),
            }
        }
    }

    impl CredentialStore for GetErrorStore {
        fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
            self.inner.set(provider_id, secret)
        }
        fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
            {
                let mut left = self.failures_left.lock().unwrap();
                if *left > 0 {
                    *left -= 1;
                    return Err(AppError::new(self.kind, "simulated get failure"));
                }
            }
            self.inner.get(provider_id)
        }
        fn delete(&self, provider_id: &str) -> AppResult<()> {
            self.inner.delete(provider_id)
        }
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    fn input(
        kind: FetchProviderKind,
        name: &str,
        api_key: Option<&str>,
        base_url: Option<&str>,
        account_id: Option<&str>,
        auth_optional: bool,
        add_to_pipeline: bool,
    ) -> FetchProviderCreateInput {
        FetchProviderCreateInput {
            kind,
            name: name.into(),
            api_key: api_key.map(str::to_owned),
            base_url: base_url.map(str::to_owned),
            account_id: account_id.map(str::to_owned),
            auth_optional,
            add_to_pipeline,
        }
    }

    #[derive(Clone, Default)]
    struct FetchMockState {
        auth_header: Arc<Mutex<Option<String>>>,
        request_url: Arc<Mutex<Option<String>>>,
        slow_started: Arc<std::sync::atomic::AtomicBool>,
    }

    async fn ok_handler(
        AxumState(mock): AxumState<FetchMockState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        *mock.auth_header.lock().unwrap() = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        *mock.request_url.lock().unwrap() = body
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Json(json!({
            "success": true,
            "data": {
                "markdown": "# Local OK\n\nBody text",
                "metadata": { "title": "Local Title", "sourceURL": "https://example.com/final" }
            }
        }))
    }

    async fn slow_handler(AxumState(mock): AxumState<FetchMockState>) -> Json<Value> {
        mock.slow_started
            .store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        Json(json!({
            "success": true,
            "data": { "markdown": "# Slow", "metadata": { "title": "Slow" } }
        }))
    }

    async fn spawn_fetch_mock() -> (String, FetchMockState, tokio::task::JoinHandle<()>) {
        let mock = FetchMockState::default();
        let app = Router::new()
            .route("/ok/v2/scrape", post(ok_handler))
            .route(
                "/auth/v2/scrape",
                post(|| async { StatusCode::UNAUTHORIZED }),
            )
            .route(
                "/rate/v2/scrape",
                post(|| async { StatusCode::TOO_MANY_REQUESTS }),
            )
            .route(
                "/err/v2/scrape",
                post(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
            )
            .route("/slow/v2/scrape", post(slow_handler))
            .with_state(mock.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://127.0.0.1:{}", addr.port()), mock, handle)
    }

    #[test]
    fn validate_key_and_provider_crud_branches_cover_errors_and_rollback() {
        assert_eq!(validate_key("  abc  ").unwrap(), "abc");
        assert!(validate_key("   ").is_err());
        assert!(validate_key(&"x".repeat(4097)).is_err());

        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert!(fetch_overview_get(state_arg(&state)).unwrap().fetch_providers.is_empty());

        // Missing key without auth_optional is rejected; invalid/oversized keys are rejected.
        assert!(create_provider(
            &state,
            input(FetchProviderKind::Firecrawl, "No Key", None, None, None, false, false)
        )
        .is_err());
        assert!(create_provider(
            &state,
            input(FetchProviderKind::Firecrawl, "Blank Key", Some("   "), None, None, false, false)
        )
        .is_err());
        assert!(create_provider(
            &state,
            input(
                FetchProviderKind::Firecrawl,
                "Huge Key",
                Some(&"k".repeat(4097)),
                None,
                None,
                false,
                false
            )
        )
        .is_err());

        // Optional auth without key and add_to_pipeline=false leaves the pipeline untouched.
        let jina = create_provider(
            &state,
            input(FetchProviderKind::Jina, "Jina Free", None, None, None, true, false),
        )
        .unwrap();
        assert!(!jina.has_key);
        assert_eq!(jina.cost_tier, FetchCostTier::FreeRemote);
        let overview = get_overview(&state).unwrap();
        assert_eq!(overview.config.steps.len(), 2);
        assert_eq!(overview.fetch_providers.len(), 1);

        // Preview reflects key state and cost note; corrupt endpoint surfaces error.
        let preview = fetch_provider_test_preview(state_arg(&state), jina.id.clone()).unwrap();
        assert_eq!(preview.provider_name, "Jina Free");
        assert_eq!(preview.cost_tier, FetchCostTier::FreeRemote);
        assert_eq!(preview.endpoint, "https://r.jina.ai/");
        assert!(preview.potential_cost_note.contains("免费"));
        let keyed = set_provider_key(&state, &jina.id, "jina-key").unwrap();
        assert!(keyed.has_key);
        assert_eq!(keyed.cost_tier, FetchCostTier::PaidApi);
        let preview = fetch_provider_test_preview(state_arg(&state), jina.id.clone()).unwrap();
        assert_eq!(preview.cost_tier, FetchCostTier::PaidApi);
        assert!(preview.potential_cost_note.contains("Token"));
        assert_eq!(
            fetch_provider_test_preview(state_arg(&state), "missing-id".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Update wrapper and missing-provider errors.
        let updated = update_provider(
            &state,
            FetchProviderUpdateInput {
                id: jina.id.clone(),
                name: Some("Jina Renamed".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Jina Renamed");
        assert_eq!(updated.revision, 3);
        assert!(update_provider(
            &state,
            FetchProviderUpdateInput {
                id: "missing".into(),
                name: Some("X".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            }
        )
        .is_err());
        assert!(set_provider_key(&state, "missing", "k").is_err());
        assert!(clear_provider_key(&state, "missing").is_err());
        assert!(delete_provider(&state, "missing").is_err());

        // Command wrappers (non-AppHandle) exercise the public entry points.
        let wrapper_state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let created = fetch_provider_create(
            state_arg(&wrapper_state),
            input(FetchProviderKind::Jina, "Wrapper Jina", None, None, None, true, false),
        )
        .unwrap();
        assert!(!created.has_key);
        let updated = fetch_provider_update(
            state_arg(&wrapper_state),
            FetchProviderUpdateInput {
                id: created.id.clone(),
                name: Some("Wrapper Renamed".into()),
                base_url: None,
                clear_base_url: false,
                account_id: None,
                clear_account_id: false,
                auth_optional: None,
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Wrapper Renamed");
        let keyed = fetch_provider_set_key(
            state_arg(&wrapper_state),
            created.id.clone(),
            "  wrapper-key  ".into(),
        )
        .unwrap();
        assert!(keyed.has_key);
        let cleared = fetch_provider_clear_key(
            state_arg(&wrapper_state),
            created.id.clone(),
        )
        .unwrap();
        assert!(!cleared.has_key);
        fetch_provider_delete(state_arg(&wrapper_state), created.id.clone()).unwrap();
        assert!(get_overview(&wrapper_state).unwrap().fetch_providers.is_empty());
        let pipeline = fetch_pipeline_update(
            state_arg(&wrapper_state),
            FetchPipelineConfig::default(),
        )
        .unwrap();
        assert_eq!(pipeline.config.steps.len(), 2);

        // Corrupt Cloudflare account in storage makes preview endpoint resolution fail.
        let cf = create_provider(
            &state,
            input(
                FetchProviderKind::Cloudflare,
                "CF",
                Some("cf-key"),
                None,
                Some("acc_123"),
                false,
                false,
            ),
        )
        .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            conn.execute(
                "UPDATE fetch_providers SET account_id = 'bad id!' WHERE id = ?1",
                [&cf.id],
            )
            .unwrap();
        }
        assert!(fetch_provider_test_preview(state_arg(&state), cf.id.clone()).is_err());
    }

    #[test]
    fn credential_failures_rollback_and_surface_errors() {
        // create_provider rolls back the DB row when credential set fails.
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.creds = Arc::new(FlakyStore::new(true, false, false));
        let err = create_provider(
            &state,
            input(FetchProviderKind::Firecrawl, "Rollback", Some("k"), None, None, false, true),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(get_overview(&state).unwrap().fetch_providers.is_empty());

        // set key failure leaves provider untouched.
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let rec = create_provider(
            &state,
            input(FetchProviderKind::Jina, "Jina", None, None, None, true, false),
        )
        .unwrap();
        state.creds = Arc::new(FlakyStore::new(true, false, false));
        assert!(set_provider_key(&state, &rec.id, "new-key").is_err());
        assert_eq!(repo::fetch::get(&*lock_db(&state).unwrap(), &rec.id).unwrap().revision, 1);

        // delete failure never removes the provider row.
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let rec = create_provider(
            &state,
            input(FetchProviderKind::Firecrawl, "Delete Fail", Some("k"), None, None, false, false),
        )
        .unwrap();
        state.creds = Arc::new(FlakyStore::new(false, false, true));
        assert!(clear_provider_key(&state, &rec.id).is_err());
        assert!(delete_provider(&state, &rec.id).is_err());
        assert!(repo::fetch::find(&*lock_db(&state).unwrap(), &rec.id).unwrap().is_some());

        // read failure surfaces from build_info/overview.
        state.creds = Arc::new(FlakyStore::new(false, true, false));
        assert!(get_overview(&state).is_err());
        assert!(build_info(
            &state,
            repo::fetch::get(&*lock_db(&state).unwrap(), &rec.id).unwrap()
        )
        .is_err());

        let ok_store = FlakyStore::new(false, false, false);
        ok_store.set("k", "v").unwrap();
        assert_eq!(ok_store.get("k").unwrap().as_deref(), Some("v"));
        ok_store.delete("k").unwrap();
        assert_eq!(ok_store.get("k").unwrap(), None);
    }

    #[tokio::test]
    async fn fetch_provider_test_covers_success_error_cancel_and_offline() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (base, mock, handle) = spawn_fetch_mock().await;
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        crate::commands::settings::register_outbound_db(&state.db);

        let ok = create_provider(
            &state,
            input(
                FetchProviderKind::Firecrawl,
                "Local OK",
                Some("fc-key"),
                Some(&format!("{base}/ok")),
                None,
                false,
                false,
            ),
        )
        .unwrap();
        let result = fetch_provider_test(state_arg(&state), ok.id.clone()).await.unwrap();
        assert_eq!(result.status, FetchTestStatus::Ok);
        assert_eq!(result.title.as_deref(), Some("Local Title"));
        assert_eq!(result.excerpt_chars, "# Local OK

Body text".chars().count());
        assert!(result.message.contains("连接成功"));
        let info = result.provider.unwrap();
        assert_eq!(info.last_test_status, Some(FetchTestStatus::Ok));
        assert!(info.last_test_at.is_some());
        assert_eq!(
            mock.auth_header.lock().unwrap().as_deref(),
            Some("Bearer fc-key")
        );
        assert_eq!(
            mock.request_url.lock().unwrap().as_deref(),
            Some(PROVIDER_TEST_URL)
        );
        assert!(state.inflight.lock().unwrap().is_empty());

        for (path, expected, fragment) in [
            ("/auth", FetchTestStatus::AuthFailed, "鉴权失败"),
            ("/rate", FetchTestStatus::RateLimited, "限流"),
            ("/err", FetchTestStatus::Error, "HTTP 500"),
        ] {
            let rec = create_provider(
                &state,
                input(
                    FetchProviderKind::Firecrawl,
                    &format!("Local {path}"),
                    Some("k"),
                    Some(&format!("{base}{path}")),
                    None,
                    false,
                    false,
                ),
            )
            .unwrap();
            let res = fetch_provider_test(state_arg(&state), rec.id.clone()).await.unwrap();
            assert_eq!(res.status, expected, "path {path}");
            assert!(res.title.is_none());
            assert_eq!(res.excerpt_chars, 0);
            assert!(res.message.contains(fragment), "message: {}", res.message);
            let info = res.provider.unwrap();
            assert_eq!(info.last_test_status, Some(expected));
            assert!(info.last_test_error.unwrap_or_default().contains(fragment));
        }

        // Missing provider and endpoint resolution errors propagate before network.
        assert_eq!(
            fetch_provider_test(state_arg(&state), "missing".into())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        let cf = create_provider(
            &state,
            input(
                FetchProviderKind::Cloudflare,
                "CF",
                Some("k"),
                None,
                Some("acc_123"),
                false,
                false,
            ),
        )
        .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            conn.execute(
                "UPDATE fetch_providers SET account_id = 'bad id!' WHERE id = ?1",
                [&cf.id],
            )
            .unwrap();
        }
        assert!(fetch_provider_test(state_arg(&state), cf.id.clone())
            .await
            .is_err());

        // In-flight cancellation is audited as cancelled and cleanup removes the token.
        let slow = create_provider(
            &state,
            input(
                FetchProviderKind::Firecrawl,
                "Local Slow",
                Some("k"),
                Some(&format!("{base}/slow")),
                None,
                false,
                false,
            ),
        )
        .unwrap();
        let slow_id = slow.id.clone();
        let fut = fetch_provider_test(state_arg(&state), slow_id.clone());
        let mock_for_cancel = mock.clone();
        let cancel_fut = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                if mock_for_cancel
                    .slow_started
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    let token = {
                        let map = state.inflight.lock().unwrap();
                        map.iter()
                            .find(|(k, _)| k.starts_with(&format!("fetch-test:{slow_id}:")))
                            .map(|(_, t)| t.clone())
                    };
                    if let Some(t) = token {
                        t.cancel();
                        break;
                    }
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "fetch test never registered inflight token"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let (cancelled_res, ()) = tokio::join!(fut, cancel_fut);
        let cancelled = cancelled_res.unwrap();
        assert_eq!(cancelled.status, FetchTestStatus::Error);
        assert!(cancelled.message.contains("取消"));
        assert!(state
            .inflight
            .lock()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with(&format!("fetch-test:{slow_id}:"))));
        // Let the in-flight slow handler finish its response body construction.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "allowed" && l.bytes > 0));
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "error" && l.bytes == 0));
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "cancelled"));
        drop(conn);

        // Strict offline blocks before any network request and records blocked_offline.
        let offline = create_provider(
            &state,
            input(
                FetchProviderKind::Firecrawl,
                "Local Offline",
                Some("k"),
                Some(&format!("{base}/ok")),
                None,
                false,
                false,
            ),
        )
        .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let err = fetch_provider_test(state_arg(&state), offline.id.clone())
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"));
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(30)).unwrap();
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "blocked_offline"));
        handle.abort();
    }

    #[tokio::test]
    async fn fetch_reused_preview_and_test_cover_reused_targets_and_errors() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        crate::commands::settings::register_outbound_db(&state.db);
        let (provider_id, tavily_id, brave_id) = {
            let conn = lock_db(&state).unwrap();
            let provider = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Zhipu Reuse".into(),
                    protocol: Protocol::OpenAiChat,
                    base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
                    preset_id: Some("zhipu".into()),
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            let tavily = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily Reuse").unwrap();
            let brave = repo::search::create(&conn, SearchProviderKind::Brave, "Brave Reuse").unwrap();
            (provider.id, tavily.id, brave.id)
        };

        let model_target = FetchStepTarget::ReusedModelProvider {
            provider_id: provider_id.clone(),
            adapter_kind: FetchProviderKind::Zhipu,
        };
        let preview = fetch_reused_test_preview(state_arg(&state), model_target.clone()).unwrap();
        assert_eq!(preview.endpoint, "https://open.bigmodel.cn/api/paas/v4/reader");
        assert_eq!(preview.cost_tier, FetchCostTier::ReusedQuota);
        assert!(preview.provider_name.contains("Zhipu Reuse"));
        assert!(preview.potential_cost_note.contains("智谱"));

        let search_target = FetchStepTarget::ReusedSearchProvider {
            search_provider_id: tavily_id.clone(),
            adapter_kind: FetchProviderKind::Tavily,
        };
        let preview = fetch_reused_test_preview(state_arg(&state), search_target.clone()).unwrap();
        assert_eq!(preview.endpoint, "https://api.tavily.com/extract");
        assert_eq!(preview.cost_tier, FetchCostTier::ReusedQuota);
        assert!(preview.provider_name.contains("Tavily Reuse"));
        assert!(preview.potential_cost_note.contains("Tavily"));

        // Mismatched kinds, unsupported targets and missing providers surface errors.
        assert!(fetch_reused_test_preview(
            state_arg(&state),
            FetchStepTarget::ReusedModelProvider {
                provider_id: provider_id.clone(),
                adapter_kind: FetchProviderKind::Firecrawl,
            }
        )
        .is_err());
        assert!(fetch_reused_test_preview(
            state_arg(&state),
            FetchStepTarget::ReusedSearchProvider {
                search_provider_id: brave_id.clone(),
                adapter_kind: FetchProviderKind::Tavily,
            }
        )
        .is_err());
        assert!(fetch_reused_test_preview(state_arg(&state), FetchStepTarget::LocalHttp).is_err());
        assert!(fetch_reused_test_preview(
            state_arg(&state),
            FetchStepTarget::ReusedModelProvider {
                provider_id: "missing".into(),
                adapter_kind: FetchProviderKind::Zhipu,
            }
        )
        .is_err());

        // Missing credentials still reach the adapter and return an AuthFailed result.
        let res = fetch_reused_test(state_arg(&state), model_target.clone())
            .await
            .unwrap();
        assert!(res.provider.is_none());
        assert_eq!(res.status, FetchTestStatus::AuthFailed);
        assert!(res.message.contains("API Key"));
        assert!(res.title.is_none());
        assert_eq!(res.excerpt_chars, 0);
        assert!(state.inflight.lock().unwrap().is_empty());
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "error"));
        drop(conn);

        let search_res = fetch_reused_test_inner(&state, search_target.clone())
            .await
            .unwrap();
        assert_eq!(search_res.status, FetchTestStatus::AuthFailed);
        assert!(fetch_reused_test_inner(&state, FetchStepTarget::LocalHttp)
            .await
            .is_err());

        // Credential-store error kinds map to RateLimited / generic Error results.
        for (kind, expected) in [
            (ErrorKind::RateLimit, FetchTestStatus::RateLimited),
            (ErrorKind::Provider, FetchTestStatus::Error),
        ] {
            state.creds = Arc::new(GetErrorStore::new(kind));
            let res = fetch_reused_test_inner(&state, model_target.clone())
                .await
                .unwrap();
            assert_eq!(res.status, expected);
            assert!(res.message.contains("simulated get failure"));
        }

        // Strict offline blocks before adapter/network work.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let err = fetch_reused_test_inner(&state, model_target)
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"));
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
        assert!(logs
            .iter()
            .any(|l| l.category == "fetch" && l.outcome == "blocked_offline"));
    }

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
