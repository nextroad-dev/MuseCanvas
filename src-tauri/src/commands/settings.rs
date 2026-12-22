//! Settings commands backed by the SQLite `settings` table.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ErrorKind, OutboundAuditEntry, RuntimePreferences, RuntimePreferencesPatch,
    SettingEntry, ShortcutBinding,
};
use crate::repo;
use crate::AppState;
use std::sync::{Arc, Mutex as StdMutex, OnceLock, RwLock, Weak};
use std::cell::RefCell;
use tauri::State;

type OutboundDb = Arc<StdMutex<rusqlite::Connection>>;

#[cfg(test)]
pub(crate) fn outbound_test_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

static OUTBOUND_DB: OnceLock<RwLock<Option<Weak<StdMutex<rusqlite::Connection>>>>> = OnceLock::new();
fn outbound_db_slot() -> &'static RwLock<Option<Weak<StdMutex<rusqlite::Connection>>>> {
    OUTBOUND_DB.get_or_init(|| RwLock::new(None))
}
thread_local! {
    static TLS_OUTBOUND_DB: RefCell<Option<Weak<StdMutex<rusqlite::Connection>>>> =
        const { RefCell::new(None) };
}

/// Registers the live SQLite connection so tool layers that do not receive `AppState`
/// directly can still enforce DB-backed strict offline and write outbound audit rows.
/// Unit tests are isolated per-thread so parallel test databases never race.
pub(crate) fn register_outbound_db(db: &Arc<StdMutex<rusqlite::Connection>>) {
    if cfg!(test) {
        TLS_OUTBOUND_DB.with(|slot| {
            *slot.borrow_mut() = Some(Arc::downgrade(db));
        });
        return;
    }
    if let Ok(mut slot) = outbound_db_slot().write() {
        *slot = Some(Arc::downgrade(db));
    }
}

pub(crate) fn registered_outbound_db() -> Option<Arc<StdMutex<rusqlite::Connection>>> {
    if cfg!(test) {
        if let Some(db) = TLS_OUTBOUND_DB.with(|slot| {
            slot.borrow().as_ref().and_then(Weak::upgrade)
        }) {
            return Some(db);
        }
    }
    outbound_db_slot()
        .read()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(Weak::upgrade))
}

fn resolve_outbound_db(db: Option<&OutboundDb>) -> Option<OutboundDb> {
    match db {
        Some(db) => Some(db.clone()),
        None => registered_outbound_db(),
    }
}

/// Shared DB + process-atomic strict offline gate. When blocked, `ensure_outbound_allowed`
/// writes a sanitized `blocked_offline` audit row into the DB if one is available.
pub(crate) fn ensure_outbound_allowed_shared(
    db: Option<&OutboundDb>,
    destination: &str,
    category: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) -> AppResult<()> {
    if let Some(db) = resolve_outbound_db(db) {
        let conn = db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        return crate::runtime::ensure_outbound_allowed(
            &conn,
            destination,
            category,
            conversation_id,
            request_id,
        );
    }
    if crate::runtime::is_strict_offline_active() {
        return Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        ));
    }
    Ok(())
}

pub(crate) fn record_outbound_audit_shared(
    db: Option<&OutboundDb>,
    destination: &str,
    category: &str,
    bytes: u64,
    outcome: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) {
    let Some(db) = resolve_outbound_db(db) else {
        return;
    };
    crate::runtime::record_outbound_audit_db(
        db.as_ref(),
        destination,
        category,
        bytes,
        outcome,
        conversation_id,
        request_id,
    );
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>, key: String) -> AppResult<Option<String>> {
    register_outbound_db(&state.db);
    get(&state, &key)
}

fn get(state: &AppState, key: &str) -> AppResult<Option<String>> {
    repo::settings::get(&*lock_db(state)?, key)
}

#[tauri::command]
pub async fn settings_set(state: State<'_, AppState>, key: String, value: String) -> AppResult<()> {
    register_outbound_db(&state.db);
    set(&state, &key, &value).await
}

/// Writes a setting. `privacy.strict_offline` is normalized and routed through
/// `apply_strict_offline_runtime` so blockers, preview CSP and in-flight cancellation can never
/// be bypassed by writing the raw settings key.
async fn set(state: &AppState, key: &str, value: &str) -> AppResult<()> {
    register_outbound_db(&state.db);
    let trimmed_key = key.trim();
    if trimmed_key == repo::settings::KEY_STRICT_OFFLINE {
        let offline = match value.trim().to_ascii_lowercase().as_str() {
            "true" => true,
            "false" => false,
            _ => {
                return Err(AppError::invalid(
                    "privacy.strict_offline must be \"true\" or \"false\"",
                ))
            }
        };
        {
            let conn = lock_db(state)?;
            repo::settings::set_strict_offline(&conn, offline)?;
        }
        apply_strict_offline_runtime(state, offline).await;
        return Ok(());
    }
    repo::settings::set(&*lock_db(state)?, trimmed_key, value)
}

#[tauri::command]
pub fn settings_get_all(state: State<'_, AppState>) -> AppResult<Vec<SettingEntry>> {
    register_outbound_db(&state.db);
    get_all(&state)
}

#[tauri::command]
pub fn runtime_preferences_get(state: State<'_, AppState>) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    repo::settings::get_runtime_preferences(&*lock_db(&state)?)
}

#[tauri::command]
pub async fn runtime_preferences_update(
    state: State<'_, AppState>,
    patch: RuntimePreferencesPatch,
) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    let updated = {
        let conn = lock_db(&state)?;
        repo::settings::update_runtime_preferences(&conn, &patch)?
    };
    if let Some(strict_offline) = patch.strict_offline {
        apply_strict_offline_runtime(&state, strict_offline).await;
    }
    Ok(updated)
}

pub(crate) async fn apply_strict_offline_runtime(state: &AppState, strict_offline: bool) {
    register_outbound_db(&state.db);
    crate::runtime::set_strict_offline_active(strict_offline);
    crate::artifact_preview::set_strict_offline(strict_offline);
    if strict_offline {
        // Cancel all in-flight chat, research, sync, image, probe, fetch, MCP, OAuth, memory and
        // parallel compare tasks immediately.
        if let Ok(mut inflight) = state.inflight.lock() {
            for (_, token) in inflight.drain() {
                token.cancel();
            }
        }
        // Cancel all in-flight manual web searches.
        crate::commands::web_search::cancel_all_inflight_searches();
        // Pause any active research runs in DB so none resume automatically.
        if let Ok(conn) = lock_db(state) {
            let _ = crate::research::pause_active_runs_for_restart(&conn);
        }
        // Cancel pending OAuth flows & shut down loopback listeners before clearing!
        if let Ok(mut logins) = state.codex_logins.lock() {
            for (_, pending) in logins.drain() {
                pending.cancel.cancel();
            }
        }
        // Disconnect all MCP servers so no background transport remains active.
        let server_ids: Vec<String> = lock_db(state)
            .ok()
            .and_then(|conn| repo::mcp::list(&conn).ok())
            .map(|servers| servers.into_iter().map(|s| s.config.id).collect())
            .unwrap_or_default();
        for sid in server_ids {
            let _ = state.mcp.disconnect(&sid).await;
        }
    }
}

#[tauri::command]
pub async fn strict_offline_set(
    state: State<'_, AppState>,
    offline: bool,
) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    let updated = {
        let conn = lock_db(&state)?;
        repo::settings::set_strict_offline(&conn, offline)?
    };
    apply_strict_offline_runtime(&state, offline).await;
    Ok(updated)
}

#[tauri::command]
pub fn outbound_audit_list(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> AppResult<Vec<OutboundAuditEntry>> {
    register_outbound_db(&state.db);
    repo::settings::list_outbound_audit(&*lock_db(&state)?, limit)
}

#[tauri::command]
pub fn outbound_audit_clear(state: State<'_, AppState>) -> AppResult<u64> {
    register_outbound_db(&state.db);
    repo::settings::clear_outbound_audit(&*lock_db(&state)?)
}

const KEY_SHORTCUT_BINDINGS: &str = "shortcuts.bindings.v1";

#[tauri::command]
pub fn shortcut_bindings_get(state: State<'_, AppState>) -> AppResult<Vec<ShortcutBinding>> {
    register_outbound_db(&state.db);
    let conn = lock_db(&state)?;
    let raw = repo::settings::get(&conn, KEY_SHORTCUT_BINDINGS)?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Vec<ShortcutBinding>>(&s).ok())
        .unwrap_or_default())
}

#[tauri::command]
pub fn shortcut_bindings_set(
    state: State<'_, AppState>,
    bindings: Vec<ShortcutBinding>,
) -> AppResult<Vec<ShortcutBinding>> {
    register_outbound_db(&state.db);
    let mut normalized = bindings;
    // Detect chord conflicts within the same scope.
    for i in 0..normalized.len() {
        let mut conflict = None;
        for j in 0..normalized.len() {
            if i != j
                && normalized[i].scope == normalized[j].scope
                && normalized[i].chord.eq_ignore_ascii_case(&normalized[j].chord)
            {
                conflict = Some(normalized[j].command_id.clone());
                break;
            }
        }
        normalized[i].conflict_with = conflict;
    }
    let raw = serde_json::to_string(&normalized)?;
    repo::settings::set(&*lock_db(&state)?, KEY_SHORTCUT_BINDINGS, &raw)?;
    Ok(normalized)
}

fn get_all(state: &AppState) -> AppResult<Vec<SettingEntry>> {
    repo::settings::list_all(&*lock_db(state)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, InMemoryCredentialStore};
    use std::sync::Arc;

    fn state() -> AppState {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        AppState::new(conn, Arc::new(InMemoryCredentialStore::new()))
    }

    struct ResetStrictOffline;
    impl Drop for ResetStrictOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
            crate::artifact_preview::set_strict_offline(false);
        }
    }

    #[tokio::test]
    async fn settings_commands_roundtrip() {
        let state = state();
        assert_eq!(get(&state, "appearance").unwrap(), None);
        set(&state, "appearance", r#"{"palette":"warm"}"#).await.unwrap();
        assert_eq!(
            get(&state, "appearance").unwrap().as_deref(),
            Some(r#"{"palette":"warm"}"#)
        );
        let all = get_all(&state).unwrap();
        assert!(all.contains(&SettingEntry {
            key: "appearance".into(),
            value: r#"{"palette":"warm"}"#.into(),
        }));
        assert_eq!(set(&state, "  ", "x").await.unwrap_err().kind, ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn settings_set_strict_offline_applies_runtime_side_effects_and_cancels_inflight() {
        let _guard = ResetStrictOffline;
        let state = state();
        crate::runtime::set_strict_offline_active(false);
        crate::artifact_preview::set_strict_offline(false);
        let token = tokio_util::sync::CancellationToken::new();
        state
            .inflight
            .lock()
            .unwrap()
            .insert("pending-op".into(), token.clone());

        set(&state, " privacy.strict_offline ", " TRUE ").await.unwrap();

        {
            let conn = lock_db(&state).unwrap();
            assert!(repo::settings::is_strict_offline(&conn));
            assert_eq!(
                repo::settings::get(&conn, repo::settings::KEY_STRICT_OFFLINE)
                    .unwrap()
                    .as_deref(),
                Some("true")
            );
        }
        assert!(crate::runtime::is_strict_offline_active());
        assert!(crate::artifact_preview::is_strict_offline());
        assert!(token.is_cancelled());
        assert!(state.inflight.lock().unwrap().is_empty());

        // Invalid raw values are rejected instead of corrupting the offline state.
        let err = set(&state, "privacy.strict_offline", "yes").await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        set(&state, "privacy.strict_offline", "false").await.unwrap();
        assert!(!crate::runtime::is_strict_offline_active());
        assert!(!crate::artifact_preview::is_strict_offline());
        let conn = lock_db(&state).unwrap();
        assert!(!repo::settings::is_strict_offline(&conn));
    }
}
