//! Settings commands backed by the SQLite `settings` table.

use super::conversation::lock_db;
use crate::contract::{
    AppResult, OutboundAuditEntry, RuntimePreferences, RuntimePreferencesPatch, SettingEntry,
};
use crate::repo;
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>, key: String) -> AppResult<Option<String>> {
    get(&state, &key)
}

fn get(state: &AppState, key: &str) -> AppResult<Option<String>> {
    repo::settings::get(&*lock_db(state)?, key)
}

#[tauri::command]
pub fn settings_set(state: State<'_, AppState>, key: String, value: String) -> AppResult<()> {
    set(&state, &key, &value)
}

fn set(state: &AppState, key: &str, value: &str) -> AppResult<()> {
    repo::settings::set(&*lock_db(state)?, key, value)
}

#[tauri::command]
pub fn settings_get_all(state: State<'_, AppState>) -> AppResult<Vec<SettingEntry>> {
    get_all(&state)
}

#[tauri::command]
pub fn runtime_preferences_get(state: State<'_, AppState>) -> AppResult<RuntimePreferences> {
    repo::settings::get_runtime_preferences(&*lock_db(&state)?)
}

#[tauri::command]
pub async fn runtime_preferences_update(
    state: State<'_, AppState>,
    patch: RuntimePreferencesPatch,
) -> AppResult<RuntimePreferences> {
    let updated = {
        let conn = lock_db(&state)?;
        repo::settings::update_runtime_preferences(&conn, &patch)?
    };
    if let Some(strict_offline) = patch.strict_offline {
        apply_strict_offline_runtime(&state, strict_offline).await;
    }
    Ok(updated)
}

async fn apply_strict_offline_runtime(state: &AppState, strict_offline: bool) {
    crate::artifact_preview::set_strict_offline(strict_offline);
    if strict_offline {
        // Cancel all in-flight chat requests immediately.
        if let Ok(mut inflight) = state.inflight.lock() {
            for (_, token) in inflight.drain() {
                token.cancel();
            }
        }
        // Cancel pending OAuth flows.
        if let Ok(mut logins) = state.codex_logins.lock() {
            logins.clear();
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
    repo::settings::list_outbound_audit(&*lock_db(&state)?, limit)
}

#[tauri::command]
pub fn outbound_audit_clear(state: State<'_, AppState>) -> AppResult<u64> {
    repo::settings::clear_outbound_audit(&*lock_db(&state)?)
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

    #[test]
    fn settings_commands_roundtrip() {
        let state = state();
        assert_eq!(get(&state, "appearance").unwrap(), None);
        set(&state, "appearance", r#"{"palette":"warm"}"#).unwrap();
        assert_eq!(
            get(&state, "appearance").unwrap().as_deref(),
            Some(r#"{"palette":"warm"}"#)
        );
        let all = get_all(&state).unwrap();
        assert!(all.contains(&SettingEntry {
            key: "appearance".into(),
            value: r#"{"palette":"warm"}"#.into(),
        }));
        assert_eq!(set(&state, "  ", "x").unwrap_err().kind, ErrorKind::Invalid);
    }
}
