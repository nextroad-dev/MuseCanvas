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

fn search_provider_test_preview_impl(
    state: &AppState,
    id: &str,
) -> AppResult<SearchProviderTestPreview> {
    let conn = lock_db(state)?;
    let rec = repo::search::get(&conn, id)?;
    Ok(SearchProviderTestPreview {
        provider_id: rec.id,
        provider_name: rec.name,
        kind: rec.kind,
        endpoint: endpoint_for(rec.kind).to_owned(),
        test_query: PROVIDER_TEST_QUERY.to_owned(),
        potential_cost_note: "本次测试将向上述官方端点发送 1 次基础检索请求，可能按服务商套餐扣减额度（非实际账单报价）。".to_owned(),
    })
}

/// Returns a non-network preview of the explicit connection test before spending a request.
#[tauri::command]
pub fn search_provider_test_preview(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<SearchProviderTestPreview> {
    search_provider_test_preview_impl(&state, &id)
}

fn classify_search_test_result(
    result: AppResult<WebSearchResult>,
) -> (SearchTestStatus, Option<String>, String) {
    match result {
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
    }
}

async fn search_provider_test_impl(
    state: &AppState,
    id: &str,
) -> AppResult<SearchProviderTestResult> {
    let (pinned, default_id) = {
        let conn = lock_db(state)?;
        let rec = repo::search::get(&conn, id)?;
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
    let (status, error_msg, message) = classify_search_test_result(result);
    let updated = {
        let conn = lock_db(state)?;
        repo::search::record_test_result(&conn, id, status, error_msg.as_deref())?
    };
    Ok(SearchProviderTestResult {
        provider: build_info(state, updated, default_id.as_deref())?,
        status,
        duration_ms,
        message,
    })
}

#[tauri::command]
pub async fn search_provider_test(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<SearchProviderTestResult> {
    search_provider_test_impl(&state, &id).await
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

#[allow(clippy::too_many_arguments)]
async fn web_search_execute_impl(
    state: &AppState,
    provider_id: Option<String>,
    expected_revision: Option<u32>,
    query: String,
    language: Option<String>,
    time_range: Option<String>,
    max_results: Option<u8>,
    strict_language_filter: Option<bool>,
    search_id: Option<String>,
) -> AppResult<WebSearchResult> {
    let pinned = {
        let conn = lock_db(state)?;
        let prefs = repo::settings::get_runtime_preferences(&conn)?;
        if prefs.web_search_mode == WebSearchMode::Off {
            return Err(AppError::invalid(
                "联网检索当前已关闭，请在「工具与连接 → 联网检索」中切换为「仅手动」或「允许模型请求」。",
            ));
        }
        let pinned = resolve_pinned_search_provider(&conn, provider_id.as_deref())?;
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
    let tracking_id = search_id.filter(|s| !s.trim().is_empty());
    if let Some(ref sid) = tracking_id {
        if let Ok(mut map) = inflight_searches().lock() {
            map.insert(sid.clone(), cancel.clone());
        }
    }
    let adapter = provider_from_record(&pinned, state.creds.clone())?;
    let result = adapter.search(&parsed_query, cancel).await;
    if let Some(ref sid) = tracking_id {
        if let Ok(mut map) = inflight_searches().lock() {
            map.remove(sid);
        }
    }
    result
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
    web_search_execute_impl(
        &state,
        provider_id,
        expected_revision,
        query,
        language,
        time_range,
        max_results,
        strict_language_filter,
        search_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{InMemoryCredentialStore, SearchProviderKind};
    use crate::AppState;
    use std::sync::Arc;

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
        let token = CancellationToken::new();
        {
            let mut map = inflight_searches().lock().unwrap();
            map.insert("test-search-1".into(), token.clone());
        }
        assert!(!token.is_cancelled());
        web_search_cancel("test-search-1".into()).unwrap();
        assert!(token.is_cancelled());
        inflight_searches().lock().unwrap().remove("test-search-1");
    }

    use crate::contract::{CredentialStore, AppError};

    #[derive(Default)]
    struct FailingStore {
        inner: InMemoryCredentialStore,
        fail_set: bool,
    }

    impl CredentialStore for FailingStore {
        fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
            if self.fail_set {
                return Err(AppError::internal("store set failed"));
            }
            self.inner.set(provider_id, secret)
        }
        fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
            self.inner.get(provider_id)
        }
        fn delete(&self, provider_id: &str) -> AppResult<()> {
            self.inner.delete(provider_id)
        }
    }

    fn create_input(kind: SearchProviderKind, name: &str, set_default: bool) -> SearchProviderCreateInput {
        SearchProviderCreateInput {
            kind,
            name: name.into(),
            api_key: "sk-test".into(),
            set_default,
        }
    }

    #[test]
    fn validation_update_branches_and_credential_rollback() {
        let creds = Arc::new(InMemoryCredentialStore::new());
        let state = AppState::new(repo::test_conn(), creds);

        // Invalid keys are rejected before insert.
        let mut bad = create_input(SearchProviderKind::Tavily, "Bad", false);
        bad.api_key = "   ".into();
        assert_eq!(create_provider(&state, bad).unwrap_err().kind, ErrorKind::Invalid);
        let mut too_long = create_input(SearchProviderKind::Tavily, "Bad2", false);
        too_long.api_key = "k".repeat(MAX_KEY_CHARS + 1);
        assert_eq!(create_provider(&state, too_long).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(validate_key("  abc ").unwrap(), "abc");

        let first = create_provider(&state, create_input(SearchProviderKind::Tavily, "First", true)).unwrap();
        let second = create_provider(&state, create_input(SearchProviderKind::Exa, "Second", false)).unwrap();
        let listed = list_providers(&state).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().find(|p| p.id == first.id).unwrap().is_default);
        assert!(!listed.iter().find(|p| p.id == second.id).unwrap().is_default);

        // Rename without set_default keeps the current default.
        let renamed = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: second.id.clone(),
                name: Some("Renamed".into()),
                set_default: None,
            },
        )
        .unwrap();
        assert_eq!(renamed.name, "Renamed");
        assert!(!renamed.is_default);

        // Explicitly setting a new default moves it; clearing a non-default leaves it intact.
        let promoted = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: second.id.clone(),
                name: None,
                set_default: Some(true),
            },
        )
        .unwrap();
        assert!(promoted.is_default);
        let cleared_other = update_provider(
            &state,
            SearchProviderUpdateInput {
                id: first.id.clone(),
                name: None,
                set_default: Some(false),
            },
        )
        .unwrap();
        assert!(!cleared_other.is_default);
        let prefs = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(prefs.default_search_provider_id.as_deref(), Some(second.id.as_str()));

        // Clearing the actual default removes the preference.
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
        assert_eq!(
            repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap())
                .unwrap()
                .default_search_provider_id,
            None
        );
        assert_eq!(
            update_provider(
                &state,
                SearchProviderUpdateInput {
                    id: "missing".into(),
                    name: None,
                    set_default: None,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            update_provider(
                &state,
                SearchProviderUpdateInput {
                    id: "missing".into(),
                    name: Some("x".into()),
                    set_default: None,
                }
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // Key errors and missing provider paths.
        assert_eq!(
            set_provider_key(&state, &first.id, "").unwrap_err().kind,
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
        assert_eq!(
            delete_provider(&state, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Preview resolves endpoint metadata and missing id errors.
        let preview = search_provider_test_preview_impl(&state, &first.id).unwrap();
        assert_eq!(preview.provider_id, first.id);
        assert_eq!(preview.test_query, PROVIDER_TEST_QUERY);
        assert_eq!(preview.endpoint, endpoint_for(SearchProviderKind::Tavily));
        assert_eq!(
            search_provider_test_preview_impl(&state, "missing")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Deleting a non-default provider leaves the configured default alone.
        repo::settings::set(
            &*lock_db(&state).unwrap(),
            repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID,
            &first.id,
        )
        .unwrap();
        delete_provider(&state, &second.id).unwrap();
        let still = repo::settings::get_runtime_preferences(&*lock_db(&state).unwrap()).unwrap();
        assert_eq!(still.default_search_provider_id.as_deref(), Some(first.id.as_str()));

        // Failing credential store rolls back the newly inserted provider row.
        let failing = Arc::new(FailingStore {
            fail_set: true,
            ..Default::default()
        });
        let state2 = AppState::new(repo::test_conn(), failing);
        let err = create_provider(&state2, create_input(SearchProviderKind::Brave, "Fail", false)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(repo::search::list(&*lock_db(&state2).unwrap()).unwrap().is_empty());
    }

    #[test]
    fn classify_test_result_and_resolve_pinned_edge_cases() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let ok: WebSearchResult = serde_json::from_value(serde_json::json!({
            "provider": "tavily",
            "searchDepth": "basic",
            "retrievedAt": 1,
            "sources": [{
                "id": "1", "title": "t", "url": "https://x", "snippet": "s", "retrievedAt": 1
            }]
        }))
        .unwrap();
        let (status, error, message) = classify_search_test_result(Ok(ok));
        assert_eq!(status, SearchTestStatus::Ok);
        assert!(error.is_none());
        assert!(message.contains('1'));
        assert_eq!(
            classify_search_test_result(Err(AppError::new(ErrorKind::RateLimit, "429"))).0,
            SearchTestStatus::RateLimited
        );
        let (status, error, _) =
            classify_search_test_result(Err(AppError::new(ErrorKind::Auth, "bad key")));
        assert_eq!(status, SearchTestStatus::AuthFailed);
        assert_eq!(error.as_deref(), Some("bad key"));
        assert_eq!(
            classify_search_test_result(Err(AppError::internal("boom"))).0,
            SearchTestStatus::Error
        );

        let conn = lock_db(&state).unwrap();
        assert_eq!(
            resolve_pinned_search_provider(&conn, None).unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            resolve_pinned_search_provider(&conn, Some("  ")).unwrap_err().kind,
            ErrorKind::Invalid
        );
        repo::settings::set(
            &conn,
            repo::settings::KEY_DEFAULT_SEARCH_PROVIDER_ID,
            "gone",
        )
        .unwrap();
        assert_eq!(
            resolve_pinned_search_provider(&conn, None).unwrap_err().kind,
            ErrorKind::NotFound
        );
        let prov = repo::search::create(&conn, SearchProviderKind::Brave, "B").unwrap();
        let padded = format!("  {}  ", prov.id);
        let resolved = resolve_pinned_search_provider(&conn, Some(&padded)).unwrap();
        assert_eq!(resolved.id, prov.id);
    }
}
