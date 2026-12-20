//! Conversation and message commands.

use crate::contract::{
    AppError, AppResult, Conversation, Message, SystemPromptMode, ToolApprovalPolicy,
};
use crate::repo;
use crate::AppState;
use rusqlite::Connection;
use std::sync::MutexGuard;
use tauri::State;

const DEFAULT_TITLE: &str = "New chat";

/// Locks the database. Callers must drop the guard before any `.await`.
pub(crate) fn lock_db(state: &AppState) -> AppResult<MutexGuard<'_, Connection>> {
    state
        .db
        .lock()
        .map_err(|e| AppError::internal(format!("database lock poisoned: {e}")))
}

#[tauri::command]
pub fn conversation_list(state: State<'_, AppState>) -> AppResult<Vec<Conversation>> {
    repo::conversation::list(&*lock_db(&state)?)
}

/// `title` defaults to "New chat" when omitted or blank.
#[tauri::command]
pub fn conversation_create(
    state: State<'_, AppState>,
    title: Option<String>,
) -> AppResult<Conversation> {
    create(&state, title)
}

fn create(state: &AppState, title: Option<String>) -> AppResult<Conversation> {
    let title = title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_TITLE);
    repo::conversation::create(&*lock_db(state)?, title)
}

#[tauri::command]
pub fn conversation_configure(
    state: State<'_, AppState>,
    conversation_id: String,
    system_prompt_mode: SystemPromptMode,
    system_prompt_override: Option<String>,
) -> AppResult<Conversation> {
    repo::conversation::configure(
        &*lock_db(&state)?,
        &conversation_id,
        system_prompt_mode,
        system_prompt_override.as_deref(),
    )
}

#[tauri::command]
pub fn conversation_set_tool_approval_policy(
    state: State<'_, AppState>,
    conversation_id: String,
    policy: ToolApprovalPolicy,
) -> AppResult<Conversation> {
    repo::conversation::set_tool_approval_policy(&*lock_db(&state)?, &conversation_id, policy)
}

#[tauri::command]
pub fn conversation_set_web_search_enabled(
    state: State<'_, AppState>,
    conversation_id: String,
    enabled: bool,
) -> AppResult<Conversation> {
    repo::conversation::set_web_search_enabled(&*lock_db(&state)?, &conversation_id, enabled)
}

#[tauri::command]
pub fn conversation_rename(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> AppResult<Conversation> {
    repo::conversation::rename(&*lock_db(&state)?, &id, &title)
}

#[tauri::command]
pub fn conversation_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete_conversation(&state, &id)
}

fn delete_conversation(state: &AppState, id: &str) -> AppResult<()> {
    let conn = lock_db(state)?;
    // Collect referenced assets before the cascade removes messages/message_assets.
    let asset_ids = repo::asset::asset_ids_for_conversation(&conn, id)?;
    let artifact_files = repo::artifact::file_paths_for_conversation(&conn, &state.data_dir, id)?;
    repo::conversation::delete(&conn, id)?;
    // Best-effort post-delete cleanup: once the conversation row is deleted it
    // cannot be rolled back, so asset purge and FTS removal are not part of an
    // explicit transaction and their errors are intentionally swallowed. A stale
    // `ref_count` or orphaned blob here self-heals on the next reference
    // recompute / restart orphan sweep; FK cascades themselves are atomic.
    let _ = repo::asset::purge_assets_by_ids(&conn, &state.data_dir, &asset_ids);
    let _ = crate::local_search::index::delete_conversation(&conn, id);
    repo::artifact::remove_files(&artifact_files)
}

#[tauri::command]
pub fn message_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<Message>> {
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
    fn deleting_conversation_removes_artifact_files_and_tolerates_missing_blobs() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "musecanvas-conversation-artifacts-{}",
                repo::new_id()
            ));
        std::fs::create_dir_all(&root).unwrap();
        let mut state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = root.clone();

        let conversation =
            repo::conversation::create(&*state.db.lock().unwrap(), "stored").unwrap();
        let stored = repo::artifact::create(
            &*state.db.lock().unwrap(),
            &root,
            &conversation.id,
            crate::contract::ArtifactType::Markdown,
            "large",
            &"x".repeat(300 * 1024),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let files = repo::artifact::file_paths_for_conversation(
            &*state.db.lock().unwrap(),
            &root,
            &conversation.id,
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].exists());
        delete_conversation(&state, &conversation.id).unwrap();
        assert!(!files[0].exists());
        assert!(repo::artifact::history(&*state.db.lock().unwrap(), &stored.id).is_err());

        let missing_conversation =
            repo::conversation::create(&*state.db.lock().unwrap(), "missing blob").unwrap();
        repo::artifact::create(
            &*state.db.lock().unwrap(),
            &root,
            &missing_conversation.id,
            crate::contract::ArtifactType::Markdown,
            "large",
            &"y".repeat(300 * 1024),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let missing_files = repo::artifact::file_paths_for_conversation(
            &*state.db.lock().unwrap(),
            &root,
            &missing_conversation.id,
        )
        .unwrap();
        std::fs::remove_file(&missing_files[0]).unwrap();
        delete_conversation(&state, &missing_conversation.id).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_defaults_blank_title() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        assert_eq!(create(&state, None).unwrap().title, DEFAULT_TITLE);
        assert_eq!(
            create(&state, Some("   ".into())).unwrap().title,
            DEFAULT_TITLE
        );
        assert_eq!(
            create(&state, Some(" Ideas ".into())).unwrap().title,
            "Ideas"
        );
    }
}
