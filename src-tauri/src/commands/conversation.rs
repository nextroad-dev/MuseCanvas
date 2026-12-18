//! Conversation and message commands.

use crate::contract::{AppError, AppResult, Conversation, Message};
use crate::repo;
use crate::AppState;
use rusqlite::Connection;
use std::sync::MutexGuard;
use tauri::State;

const DEFAULT_TITLE: &str = "New chat";

/// Locks the database. Callers must drop the guard before any `.await`.
pub(crate) fn lock_db(state: &AppState) -> AppResult<MutexGuard<'_, Connection>> {
    state.db.lock().map_err(|e| AppError::internal(format!("database lock poisoned: {e}")))
}

#[tauri::command]
pub fn conversation_list(state: State<'_, AppState>) -> AppResult<Vec<Conversation>> {
    repo::conversation::list(&*lock_db(&state)?)
}

/// `title` defaults to "New chat" when omitted or blank.
#[tauri::command]
pub fn conversation_create(state: State<'_, AppState>, title: Option<String>) -> AppResult<Conversation> {
    create(&state, title)
}

fn create(state: &AppState, title: Option<String>) -> AppResult<Conversation> {
    let title = title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(DEFAULT_TITLE);
    repo::conversation::create(&*lock_db(state)?, title)
}

#[tauri::command]
pub fn conversation_rename(state: State<'_, AppState>, id: String, title: String) -> AppResult<Conversation> {
    repo::conversation::rename(&*lock_db(&state)?, &id, &title)
}

#[tauri::command]
pub fn conversation_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    repo::conversation::delete(&*lock_db(&state)?, &id)
}

#[tauri::command]
pub fn message_list(state: State<'_, AppState>, conversation_id: String) -> AppResult<Vec<Message>> {
    let conn = lock_db(&state)?;
    // Distinguish "no messages yet" from "no such conversation".
    repo::conversation::get(&conn, &conversation_id)?;
    repo::message::list(&conn, &conversation_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use std::sync::Arc;

    #[test]
    fn create_defaults_blank_title() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        assert_eq!(create(&state, None).unwrap().title, DEFAULT_TITLE);
        assert_eq!(create(&state, Some("   ".into())).unwrap().title, DEFAULT_TITLE);
        assert_eq!(create(&state, Some(" Ideas ".into())).unwrap().title, "Ideas");
    }
}
