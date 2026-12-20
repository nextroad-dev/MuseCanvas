//! Settings commands backed by the SQLite `settings` table.

use super::conversation::lock_db;
use crate::contract::{
    AppResult, RuntimePreferences, RuntimePreferencesPatch, SettingEntry,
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
pub fn runtime_preferences_update(
    state: State<'_, AppState>,
    patch: RuntimePreferencesPatch,
) -> AppResult<RuntimePreferences> {
    repo::settings::update_runtime_preferences(&*lock_db(&state)?, &patch)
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
