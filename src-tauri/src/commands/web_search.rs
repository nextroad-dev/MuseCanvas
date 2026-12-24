//! Multi-provider web search commands (Tavily, Exa, Brave Search).
//! API keys only cross the Tauri boundary into `CredentialStore` and are never returned.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ErrorKind, SearchProviderCreateInput, SearchProviderInfo,
    SearchProviderTestPreview, SearchProviderTestResult, SearchProviderUpdateInput,
    SearchTestStatus, WebSearchMode, WebSearchResult,
};
use crate::repo;
use crate::tools::web_search::{endpoint_for, provider_from_record, PinnedSearchProvider, SearchQuery};
use crate::AppState;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;

const MAX_KEY_CHARS: usize = 4_096;
const PROVIDER_TEST_QUERY: &str = "MuseCanvas";

fn inflight_searches() -> &'static Mutex<HashMap<String, CancellationToken>> {
    static MAP: OnceLock<Mutex<HashMap<String, CancellationToken>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn cancel_all_inflight_searches() {
    if let Ok(mut map) = inflight_searches().lock() {
        for (_, token) in map.drain() {
            token.cancel();
        }
    }
}

fn has_non_empty_key(state: &AppState, cred_ref: &str) -> AppResult<bool> {
    Ok(state
        .creds
        .get(cred_ref)?
        .is_some_and(|key| !key.trim().is_empty()))
}

fn validate_key(key: &str) -> AppResult<&str> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_KEY_CHARS {
        return Err(AppError::invalid(
            "search API key must be between 1 and 4096 characters",
        ));
    }
    Ok(trimmed)
}

fn build_info(
    state: &AppState,
    rec: repo::search::SearchProviderRecord,
    default_id: Option<&str>,
) -> AppResult<SearchProviderInfo> {
    let has_key = has_non_empty_key(state, &rec.credential_ref)?;
    let is_default = default_id.is_some_and(|d| d == rec.id);
    Ok(rec.into_info(has_key, is_default))
}

#[tauri::command]
pub fn search_provider_list(state: State<'_, AppState>) -> AppResult<Vec<SearchProviderInfo>> {
    list_providers(&state)
}

fn list_providers(state: &AppState) -> AppResult<Vec<SearchProviderInfo>> {
    let (records, default_id) = {
        let conn = lock_db(state)?;
        let prefs = repo::settings::get_runtime_preferences(&conn)?;
        let records = repo::search::list(&conn)?;
        (records, prefs.default_search_provider_id)
    };
    records
        .into_iter()
        .map(|rec| build_info(state, rec, default_id.as_deref()))
        .collect()
}

#[tauri::command]
pub fn search_provider_create(
    state: State<'_, AppState>,
    input: SearchProviderCreateInput,
) -> AppResult<SearchProviderInfo> {
    create_provider(&state, input)
}

fn create_provider(
    state: &AppState,
    input: SearchProviderCreateInput,
) -> AppResult<SearchProviderInfo> {
    let key = validate_key(&input.api_key)?.to_owned();
    let rec = {
        let conn = lock_db(state)?;
        repo::search::create(&conn, input.kind, &input.name)?
    };
    if let Err(err) = state.creds.set(&rec.credential_ref, &key) {
        if let Ok(conn) = lock_db(state) {
            let _ = repo::search::delete(&conn, &rec.id);
        }
        return Err(err);
    }
    let default_id = {
        let conn = lock_db(state)?;
        if input.set_default {
            repo::settings::set(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID, &rec.id)?;
            Some(rec.id.clone())
        } else {
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?
        }
    };
    build_info(state, rec, default_id.as_deref())
}

#[tauri::command]
pub fn search_provider_update(
    state: State<'_, AppState>,
    input: SearchProviderUpdateInput,
) -> AppResult<SearchProviderInfo> {
    update_provider(&state, input)
}

fn update_provider(
    state: &AppState,
    input: SearchProviderUpdateInput,
) -> AppResult<SearchProviderInfo> {
    let (rec, default_id) = {
        let conn = lock_db(state)?;
        let rec = if let Some(ref name) = input.name {
            repo::search::rename(&conn, &input.id, name)?
        } else {
            repo::search::get(&conn, &input.id)?
        };
        let default_id = match input.set_default {
            Some(true) => {
                repo::settings::set(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID, &rec.id)?;
                Some(rec.id.clone())
            }
            Some(false) => {
                let current =
                    repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
                if current.as_deref() == Some(rec.id.as_str()) {
                    repo::settings::delete(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
                    None
                } else {
                    current
                }
            }
            None => repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?,
        };
        (rec, default_id)
    };
    build_info(state, rec, default_id.as_deref())
}

#[tauri::command]
pub fn search_provider_set_key(
    state: State<'_, AppState>,
    id: String,
    key: String,
) -> AppResult<SearchProviderInfo> {
    set_provider_key(&state, &id, &key)
}

fn set_provider_key(state: &AppState, id: &str, key: &str) -> AppResult<SearchProviderInfo> {
    let key = validate_key(key)?;
    let rec = repo::search::get(&*lock_db(state)?, id)?;
    state.creds.set(&rec.credential_ref, key)?;
    let (updated, default_id) = {
        let conn = lock_db(state)?;
        let updated = repo::search::bump_revision(&conn, id)?;
        let default_id =
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
        (updated, default_id)
    };
    build_info(state, updated, default_id.as_deref())
}

#[tauri::command]
pub fn search_provider_clear_key(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<SearchProviderInfo> {
    clear_provider_key(&state, &id)
}

fn clear_provider_key(state: &AppState, id: &str) -> AppResult<SearchProviderInfo> {
    let rec = repo::search::get(&*lock_db(state)?, id)?;
    state.creds.delete(&rec.credential_ref)?;
    let (updated, default_id) = {
        let conn = lock_db(state)?;
        let updated = repo::search::bump_revision(&conn, id)?;
        let default_id =
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
        (updated, default_id)
    };
    build_info(state, updated, default_id.as_deref())
}

#[tauri::command]
pub fn search_provider_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete_provider(&state, &id)
}

fn delete_provider(state: &AppState, id: &str) -> AppResult<()> {
    let rec = repo::search::get(&*lock_db(state)?, id)?;
    // Delete secret first so a credential store failure never leaves orphaned credentials behind.
    state.creds.delete(&rec.credential_ref)?;
    let conn = lock_db(state)?;
    repo::search::delete(&conn, id)?;
    let _ = repo::fetch::remove_steps_for_search_provider(&conn, id);
    let current_default =
        repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
    if current_default.as_deref() == Some(id) {
        // Never silently promote another provider as default; require explicit user selection.
        repo::settings::delete(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
    }
    Ok(())
}

/// Returns a non-network preview of the explicit connection test before spending a request.
#[tauri::command]
pub fn search_provider_test_preview(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<SearchProviderTestPreview> {
    let conn = lock_db(&state)?;
    let rec = repo::search::get(&conn, &id)?;
    Ok(SearchProviderTestPreview {
        provider_id: rec.id,
        provider_name: rec.name,
        kind: rec.kind,
        endpoint: endpoint_for(rec.kind).to_owned(),
        test_query: PROVIDER_TEST_QUERY.to_owned(),
        potential_cost_note: "本次测试将向上述官方端点发送 1 次基础检索请求，可能按服务商套餐扣减额度（非实际账单报价）。".to_owned(),
    })
}

#[tauri::command]
pub async fn search_provider_test(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<SearchProviderTestResult> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let (pinned, default_id) = {
        let conn = lock_db(&state)?;
        let rec = repo::search::get(&conn, &id)?;
        crate::runtime::ensure_outbound_allowed(&conn, endpoint_for(rec.kind), "search", None, None)?;
        let default_id =
            repo::settings::get(&conn, repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)?;
        (
            PinnedSearchProvider {
                id: rec.id,
                kind: rec.kind,
                name: rec.name,
                revision: rec.revision,
                credential_ref: rec.credential_ref,
            },
            default_id,
        )
    };
    let adapter = provider_from_record(&pinned, state.creds.clone())?;
    let query = SearchQuery::new(PROVIDER_TEST_QUERY, None, None, Some(1))?;
    let started = Instant::now();
    let result = adapter.search(&query, CancellationToken::new()).await;
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let (status, error_msg, message) = match result {
        Ok(res) => (
            SearchTestStatus::Ok,
            None,
            format!("连接成功，返回 {} 条测试结果。", res.sources.len()),
        ),
        Err(err) => {
            let status = match err.kind {
                ErrorKind::Auth => SearchTestStatus::AuthFailed,
                ErrorKind::RateLimit => SearchTestStatus::RateLimited,
                _ => SearchTestStatus::Error,
            };
            let msg = err.message;
            (status, Some(msg.clone()), msg)
        }
    };
    let updated = {
        let conn = lock_db(&state)?;
        repo::search::record_test_result(&conn, &id, status, error_msg.as_deref())?
    };
    Ok(SearchProviderTestResult {
        provider: build_info(&state, updated, default_id.as_deref())?,
        status,
        duration_ms,
        message,
    })
}

/// Resolves the target search provider instance for a manual search or model run.
/// Never falls back silently to another configured provider.
pub fn resolve_pinned_search_provider(
    conn: &rusqlite::Connection,
    override_id: Option<&str>,
) -> AppResult<PinnedSearchProvider> {
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    let chosen_id = override_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(prefs.default_search_provider_id.as_deref())
        .ok_or_else(|| {
            AppError::invalid("尚未选择默认联网检索服务商，请前往「工具与连接 → 联网检索」设置。")
        })?;
    let rec = repo::search::find(conn, chosen_id)?.ok_or_else(|| {
        AppError::not_found("所选搜索服务商已删除，请重新选择默认或本次服务商。")
    })?;
    Ok(PinnedSearchProvider {
        id: rec.id,
        kind: rec.kind,
        name: rec.name,
        revision: rec.revision,
        credential_ref: rec.credential_ref,
    })
}

#[tauri::command]
pub fn web_search_cancel(search_id: String) -> AppResult<()> {
    let map = inflight_searches()
        .lock()
        .map_err(|_| AppError::internal("search cancellation lock poisoned"))?;
    if let Some(token) = map.get(&search_id) {
        token.cancel();
    }
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn web_search_execute(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    expected_revision: Option<u32>,
    query: String,
    language: Option<String>,
    time_range: Option<String>,
    max_results: Option<u8>,
    strict_language_filter: Option<bool>,
    search_id: Option<String>,
) -> AppResult<WebSearchResult> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let pinned = {
        let conn = lock_db(&state)?;
        let prefs = repo::settings::get_runtime_preferences(&conn)?;
        if prefs.web_search_mode == WebSearchMode::Off {
            return Err(AppError::invalid(
                "联网检索当前已关闭，请在「工具与连接 → 联网检索」中切换为「仅手动」或「允许模型请求」。",
            ));
        }
        let pinned = resolve_pinned_search_provider(&conn, provider_id.as_deref())?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            endpoint_for(pinned.kind),
            "search",
            None,
            search_id.as_deref(),
        )?;
        if let Some(expected) = expected_revision {
            if pinned.revision != expected {
                return Err(AppError::invalid(
                    "搜索服务配置已变更，请重新核对后再发起检索。",
                ));
            }
        }
        pinned
    };
    let parsed_query = SearchQuery::with_options(
        &query,
        language.as_deref(),
        time_range.as_deref(),
        max_results.map(usize::from),
        strict_language_filter.unwrap_or(false),
    )?;
    let cancel = CancellationToken::new();
    let tracking_id = search_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(repo::new_id);
    if let Ok(mut map) = inflight_searches().lock() {
        map.insert(tracking_id.clone(), cancel.clone());
    }
    let adapter = provider_from_record(&pinned, state.creds.clone())?;
    let result = adapter.search(&parsed_query, cancel.clone()).await;
    if let Ok(mut map) = inflight_searches().lock() {
        map.remove(&tracking_id);
    }
    let endpoint = endpoint_for(pinned.kind);
    match &result {
        Ok(res) => {
            let bytes = serde_json::to_vec(res).map(|v| v.len() as u64).unwrap_or(0);
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                endpoint,
                "search",
                bytes,
                "allowed",
                None,
                Some(&tracking_id),
            );
        }
        Err(_) => {
            let outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                endpoint,
                "search",
                0,
                outcome,
                None,
                Some(&tracking_id),
            );
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CredentialStore, InMemoryCredentialStore, SearchProviderKind};
    use crate::AppState;
    use std::sync::{Arc, Mutex};

    static CANCEL_TEST_LOCK: Mutex<()> = Mutex::new(());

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

    #[test]
    fn crud_isolates_credentials_and_clearing_default_never_falls_back() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds.clone());

        let exa = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Exa,
                name: "Exa Work".into(),
                api_key: "  exa-secret  ".into(),
                set_default: true,
            },
        )
        .unwrap();
        assert!(exa.has_key);
        assert!(exa.is_default);

        let brave = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Brave,
                name: "Brave Personal".into(),
                api_key: "brave-secret".into(),
                set_default: false,
            },
        )
        .unwrap();
        assert!(brave.has_key);
        assert!(!brave.is_default);

        // No secret ever reaches SQLite.
        let dump: String = lock_db(&state)
            .unwrap()
            .query_row(
                "SELECT group_concat(id || name || credential_ref) FROM search_providers",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!dump.contains("exa-secret"));
        assert!(!dump.contains("brave-secret"));

        // Deleting default provider clears default instead of silently picking Brave.
        delete_provider(&state, &exa.id).unwrap();
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id, None);
        assert_eq!(list_providers(&state).unwrap().len(), 1);
        assert!(resolve_pinned_search_provider(&*lock_db(&state).unwrap(), None).is_err());
        assert_eq!(
            resolve_pinned_search_provider(&*lock_db(&state).unwrap(), Some(&brave.id))
                .unwrap()
                .name,
            "Brave Personal"
        );
    }

    #[test]
    fn key_update_bumps_revision_and_invalidates_stale_confirmation() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds.clone());
        let tv = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Tavily,
                name: "Tavily".into(),
                api_key: "tv-old".into(),
                set_default: true,
            },
        )
        .unwrap();
        assert_eq!(tv.revision, 1);
        let updated = set_provider_key(&state, &tv.id, "tv-new").unwrap();
        assert_eq!(updated.revision, 2);
        assert!(updated.has_key);
        let cleared = clear_provider_key(&state, &tv.id).unwrap();
        assert_eq!(cleared.revision, 3);
        assert!(!cleared.has_key);
    }

    #[test]
    fn cancel_command_triggers_registered_token() {
        let _guard = CANCEL_TEST_LOCK.lock().unwrap();
        let token = CancellationToken::new();
        {
            let mut map = inflight_searches().lock().unwrap();
            map.insert("test-search-1".into(), token.clone());
        }
        assert!(!token.is_cancelled());
        web_search_cancel("test-search-1".into()).unwrap();
        assert!(token.is_cancelled());
        // Cancelling an unknown id is a no-op.
        web_search_cancel("missing-search".into()).unwrap();
        assert!(token.is_cancelled());
        inflight_searches().lock().unwrap().remove("test-search-1");
    }

    #[test]
    fn cancel_all_inflight_searches_drains_and_cancels_every_token() {
        let _guard = CANCEL_TEST_LOCK.lock().unwrap();
        let t1 = CancellationToken::new();
        let t2 = CancellationToken::new();
        {
            let mut map = inflight_searches().lock().unwrap();
            map.insert("cancel-all-1".into(), t1.clone());
            map.insert("cancel-all-2".into(), t2.clone());
        }
        cancel_all_inflight_searches();
        assert!(t1.is_cancelled());
        assert!(t2.is_cancelled());
        assert!(inflight_searches().lock().unwrap().is_empty());
    }

    #[test]
    fn validate_key_and_provider_crud_branches() {
        assert_eq!(validate_key("  key  ").unwrap(), "key");
        assert!(validate_key("   ").is_err());
        assert!(validate_key(&"x".repeat(4097)).is_err());

        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert!(search_provider_list(state_arg(&state)).unwrap().is_empty());

        // Invalid key rejected before creating a row.
        assert!(create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Tavily,
                name: "Bad".into(),
                api_key: "   ".into(),
                set_default: false,
            }
        )
        .is_err());

        // Wrapper create with default true.
        let first = search_provider_create(
            state_arg(&state),
            SearchProviderCreateInput {
                kind: SearchProviderKind::Tavily,
                name: "Tavily".into(),
                api_key: "tv-key".into(),
                set_default: true,
            },
        )
        .unwrap();
        assert!(first.has_key);
        assert!(first.is_default);

        // Non-default create keeps the existing default and marks is_default false.
        let second = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Exa,
                name: "Exa".into(),
                api_key: "exa-key".into(),
                set_default: false,
            },
        )
        .unwrap();
        assert!(!second.is_default);
        assert!(list_providers(&state)
            .unwrap()
            .iter()
            .find(|p| p.id == first.id)
            .unwrap()
            .is_default);

        // Update without name and without default change.
        let unchanged = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: second.id.clone(),
                name: None,
                set_default: None,
            },
        )
        .unwrap();
        assert_eq!(unchanged.name, "Exa");
        assert!(!unchanged.is_default);

        // Update rename + set_default true.
        let promoted = search_provider_update(
            state_arg(&state),
            SearchProviderUpdateInput {
                id: second.id.clone(),
                name: Some("Exa Renamed".into()),
                set_default: Some(true),
            },
        )
        .unwrap();
        assert_eq!(promoted.name, "Exa Renamed");
        assert!(promoted.is_default);
        assert_eq!(promoted.revision, 2);

        // set_default false on non-default provider leaves the current default intact.
        let not_default = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: first.id.clone(),
                name: None,
                set_default: Some(false),
            },
        )
        .unwrap();
        assert!(!not_default.is_default);
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id.as_deref(), Some(second.id.as_str()));

        // set_default false on the current default clears it.
        let cleared_default = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: second.id.clone(),
                name: None,
                set_default: Some(false),
            },
        )
        .unwrap();
        assert!(!cleared_default.is_default);
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id, None);

        // Update missing id errors on both rename and plain paths.
        assert!(update_provider(
            &state,
            SearchProviderUpdateInput {
                id: "missing".into(),
                name: Some("X".into()),
                set_default: None,
            }
        )
        .is_err());
        assert!(update_provider(
            &state,
            SearchProviderUpdateInput {
                id: "missing".into(),
                name: None,
                set_default: None,
            }
        )
        .is_err());

        // Key set/clear wrappers and validation errors.
        assert!(set_provider_key(&state, &first.id, "   ").is_err());
        assert!(set_provider_key(&state, "missing", "key").is_err());
        let keyed = search_provider_set_key(
            state_arg(&state),
            first.id.clone(),
            "  new-key  ".into(),
        )
        .unwrap();
        assert!(keyed.has_key);
        assert_eq!(keyed.revision, 2);
        let cleared = search_provider_clear_key(state_arg(&state), first.id.clone()).unwrap();
        assert!(!cleared.has_key);
        assert_eq!(cleared.revision, 3);
        assert!(clear_provider_key(&state, "missing").is_err());

        // Whitespace-only stored credential is treated as absent.
        {
            let conn = lock_db(&state).unwrap();
            let rec = repo::search::get(&conn, &first.id).unwrap();
            drop(conn);
            state.creds.set(&rec.credential_ref, "   ").unwrap();
        }
        let listed = list_providers(&state).unwrap();
        assert!(!listed.iter().find(|p| p.id == first.id).unwrap().has_key);

        // Deleting non-default provider preserves default; deleting default clears it.
        let third = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Brave,
                name: "Brave".into(),
                api_key: "br-key".into(),
                set_default: true,
            },
        )
        .unwrap();
        search_provider_delete(state_arg(&state), first.id.clone()).unwrap();
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id.as_deref(), Some(third.id.as_str()));
        delete_provider(&state, &third.id).unwrap();
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id, None);
        assert!(delete_provider(&state, "missing").is_err());
    }

    #[test]
    fn credential_failures_rollback_and_surface_errors() {
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.creds = Arc::new(FlakyStore::new(true, false, false));
        let err = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Tavily,
                name: "Rollback".into(),
                api_key: "k".into(),
                set_default: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(list_providers(&state).unwrap().is_empty());

        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let rec = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Exa,
                name: "Exa".into(),
                api_key: "k".into(),
                set_default: false,
            },
        )
        .unwrap();
        state.creds = Arc::new(FlakyStore::new(true, false, false));
        assert!(set_provider_key(&state, &rec.id, "new").is_err());
        assert_eq!(
            repo::search::get(&*lock_db(&state).unwrap(), &rec.id)
                .unwrap()
                .revision,
            1
        );

        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let rec = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Brave,
                name: "Brave".into(),
                api_key: "k".into(),
                set_default: false,
            },
        )
        .unwrap();
        state.creds = Arc::new(FlakyStore::new(false, false, true));
        assert!(clear_provider_key(&state, &rec.id).is_err());
        assert!(delete_provider(&state, &rec.id).is_err());
        assert!(repo::search::find(&*lock_db(&state).unwrap(), &rec.id)
            .unwrap()
            .is_some());

        state.creds = Arc::new(FlakyStore::new(false, true, false));
        assert!(list_providers(&state).is_err());
        assert!(build_info(
            &state,
            repo::search::get(&*lock_db(&state).unwrap(), &rec.id).unwrap(),
            None
        )
        .is_err());

        let ok_store = FlakyStore::new(false, false, false);
        ok_store.set("k", "v").unwrap();
        assert_eq!(ok_store.get("k").unwrap().as_deref(), Some("v"));
        ok_store.delete("k").unwrap();
        assert_eq!(ok_store.get("k").unwrap(), None);
    }

    #[test]
    fn resolve_pinned_search_provider_validates_override_default_and_deleted() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let conn = lock_db(&state).unwrap();
        let err = resolve_pinned_search_provider(&conn, None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("尚未选择"));
        assert!(resolve_pinned_search_provider(&conn, Some("   ")).is_err());
        assert_eq!(
            resolve_pinned_search_provider(&conn, Some("missing"))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        drop(conn);

        let provider = create_provider(
            &state,
            SearchProviderCreateInput {
                kind: SearchProviderKind::Tavily,
                name: "Default".into(),
                api_key: "k".into(),
                set_default: true,
            },
        )
        .unwrap();
        let conn = lock_db(&state).unwrap();
        assert_eq!(
            resolve_pinned_search_provider(&conn, None).unwrap().id,
            provider.id
        );
        assert_eq!(
            resolve_pinned_search_provider(&conn, Some("   "))
                .unwrap()
                .id,
            provider.id
        );
        assert_eq!(
            resolve_pinned_search_provider(&conn, Some(&format!("  {}  ", provider.id)))
                .unwrap()
                .name,
            "Default"
        );
        // Deleting the row directly leaves the default pointer dangling -> NotFound.
        repo::search::delete(&conn, &provider.id).unwrap();
        assert_eq!(
            resolve_pinned_search_provider(&conn, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn provider_test_preview_and_test_errors_and_offline() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        crate::commands::settings::register_outbound_db(&state.db);
        let provider = {
            let conn = lock_db(&state).unwrap();
            let rec = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily Test").unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Manual),
                    default_search_provider_id: Some(rec.id.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
            rec
        };

        let preview =
            search_provider_test_preview(state_arg(&state), provider.id.clone()).unwrap();
        assert_eq!(preview.provider_id, provider.id);
        assert_eq!(preview.provider_name, "Tavily Test");
        assert_eq!(preview.kind, SearchProviderKind::Tavily);
        assert_eq!(preview.endpoint, endpoint_for(SearchProviderKind::Tavily));
        assert_eq!(preview.test_query, PROVIDER_TEST_QUERY);
        assert!(preview.potential_cost_note.contains("测试"));
        assert_eq!(
            search_provider_test_preview(state_arg(&state), "missing".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Missing key yields an AuthFailed test result without network.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let res = rt
            .block_on(search_provider_test(state_arg(&state), provider.id.clone()))
            .unwrap();
        assert_eq!(res.status, SearchTestStatus::AuthFailed);
        assert!(res.message.contains("API key is not configured"));
        assert_eq!(res.provider.last_test_status, Some(SearchTestStatus::AuthFailed));
        assert!(res.provider.last_test_error.unwrap_or_default().contains("API key"));
        assert!(res.provider.last_test_at.is_some());

        // Credential-store errors of other kinds map to RateLimited / generic Error.
        for (kind, expected) in [
            (ErrorKind::RateLimit, SearchTestStatus::RateLimited),
            (ErrorKind::Internal, SearchTestStatus::Error),
        ] {
            state.creds = Arc::new(GetErrorStore::new(kind));
            let res = rt
                .block_on(search_provider_test(state_arg(&state), provider.id.clone()))
                .unwrap();
            assert_eq!(res.status, expected);
            assert!(res.message.contains("simulated get failure"));
        }

        // Missing provider id errors.
        assert_eq!(
            rt.block_on(search_provider_test(state_arg(&state), "missing".into()))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Strict offline blocks before adapter execution and audits blocked_offline.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let err = rt
            .block_on(search_provider_test(state_arg(&state), provider.id.clone()))
            .unwrap_err();
        assert!(err.message.contains("离线"));
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs
            .iter()
            .any(|l| l.category == "search" && l.outcome == "blocked_offline"));
    }

    #[tokio::test]
    async fn web_search_execute_covers_gates_and_error_audit() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        crate::commands::settings::register_outbound_db(&state.db);

        // Mode Off rejects before provider resolution.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Off),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let err = web_search_execute(
            state_arg(&state),
            None,
            None,
            "hello".into(),
            None,
            None,
            None,
            None,
            Some("off-id".into()),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("关闭"));

        // Manual mode with no default provider fails resolution.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Manual),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let err = web_search_execute(
            state_arg(&state),
            None,
            None,
            "hello".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("尚未选择"));

        // Create provider (without key) as default for subsequent checks.
        let provider = {
            let conn = lock_db(&state).unwrap();
            let rec = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily").unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    default_search_provider_id: Some(rec.id.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
            rec
        };

        // Expected revision mismatch is rejected before dispatch.
        let err = web_search_execute(
            state_arg(&state),
            Some(provider.id.clone()),
            Some(999),
            "hello".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("配置已变更"));

        // Strict offline blocks with audit including request id.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let err = web_search_execute(
            state_arg(&state),
            Some(provider.id.clone()),
            Some(provider.revision),
            "hello".into(),
            None,
            None,
            None,
            None,
            Some("exec-offline".into()),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("离线"));
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert!(logs.iter().any(|l| {
                l.category == "search"
                    && l.outcome == "blocked_offline"
                    && l.request_id.as_deref() == Some("exec-offline")
            }));
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        // Invalid query fails validation.
        let err = web_search_execute(
            state_arg(&state),
            Some(provider.id.clone()),
            None,
            "   ".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Missing credential runs the full execution path and audits an error outcome.
        let err = web_search_execute(
            state_arg(&state),
            Some(provider.id.clone()),
            Some(provider.revision),
            "hello".into(),
            None,
            None,
            None,
            None,
            Some("exec-missing-key".into()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(state.inflight.lock().unwrap().is_empty());
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            assert!(logs.iter().any(|l| {
                l.category == "search"
                    && l.outcome == "error"
                    && l.request_id.as_deref() == Some("exec-missing-key")
            }));
        }

        // Blank search_id generates a fresh non-empty tracking id and cleans it up.
        let err = web_search_execute(
            state_arg(&state),
            Some(provider.id.clone()),
            None,
            "hello".into(),
            None,
            None,
            None,
            None,
            Some("   ".into()),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(state.inflight.lock().unwrap().is_empty());
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(30)).unwrap();
            let latest = logs
                .iter()
                .find(|l| l.category == "search" && l.outcome == "error")
                .expect("error audit");
            let rid = latest.request_id.as_deref().unwrap_or("");
            assert!(!rid.trim().is_empty());
        }
    }
}
