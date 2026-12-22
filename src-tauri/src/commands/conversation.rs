//! Conversation and message commands.

use crate::contract::{
    AppError, AppResult, Conversation, Message, MessageCursor, MessagePage, SystemPromptMode,
    ToolApprovalPolicy,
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
    conversation_list_impl(&state)
}

fn conversation_list_impl(state: &AppState) -> AppResult<Vec<Conversation>> {
    repo::conversation::list(&*lock_db(state)?)
}

/// `title` defaults to "New chat" when omitted or blank.
/// Reuses an existing unassigned/same-project blank default conversation when present.
#[tauri::command]
pub fn conversation_create(
    state: State<'_, AppState>,
    title: Option<String>,
    project_id: Option<String>,
) -> AppResult<Conversation> {
    create(&state, title, project_id)
}

fn create(
    state: &AppState,
    title: Option<String>,
    project_id: Option<String>,
) -> AppResult<Conversation> {
    let title = title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_TITLE);
    repo::conversation::create_or_reuse_empty(&*lock_db(state)?, title, project_id.as_deref())
}

#[tauri::command]
pub fn conversation_set_archived(
    state: State<'_, AppState>,
    conversation_id: String,
    archived: bool,
) -> AppResult<Conversation> {
    conversation_set_archived_impl(&state, &conversation_id, archived)
}

fn conversation_set_archived_impl(
    state: &AppState,
    conversation_id: &str,
    archived: bool,
) -> AppResult<Conversation> {
    repo::conversation::set_archived(&*lock_db(state)?, conversation_id, archived)
}

#[tauri::command]
pub fn conversation_configure(
    state: State<'_, AppState>,
    conversation_id: String,
    system_prompt_mode: SystemPromptMode,
    system_prompt_override: Option<String>,
) -> AppResult<Conversation> {
    conversation_configure_impl(
        &state,
        &conversation_id,
        system_prompt_mode,
        system_prompt_override.as_deref(),
    )
}

fn conversation_configure_impl(
    state: &AppState,
    conversation_id: &str,
    system_prompt_mode: SystemPromptMode,
    system_prompt_override: Option<&str>,
) -> AppResult<Conversation> {
    repo::conversation::configure(
        &*lock_db(state)?,
        conversation_id,
        system_prompt_mode,
        system_prompt_override,
    )
}

#[tauri::command]
pub fn conversation_set_tool_approval_policy(
    state: State<'_, AppState>,
    conversation_id: String,
    policy: ToolApprovalPolicy,
) -> AppResult<Conversation> {
    conversation_set_tool_approval_policy_impl(&state, &conversation_id, policy)
}

fn conversation_set_tool_approval_policy_impl(
    state: &AppState,
    conversation_id: &str,
    policy: ToolApprovalPolicy,
) -> AppResult<Conversation> {
    repo::conversation::set_tool_approval_policy(&*lock_db(state)?, conversation_id, policy)
}

#[tauri::command]
pub fn conversation_set_web_search_enabled(
    state: State<'_, AppState>,
    conversation_id: String,
    enabled: bool,
) -> AppResult<Conversation> {
    conversation_set_web_search_enabled_impl(&state, &conversation_id, enabled)
}

fn conversation_set_web_search_enabled_impl(
    state: &AppState,
    conversation_id: &str,
    enabled: bool,
) -> AppResult<Conversation> {
    repo::conversation::set_web_search_enabled(&*lock_db(state)?, conversation_id, enabled)
}

#[tauri::command]
pub fn conversation_rename(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> AppResult<Conversation> {
    conversation_rename_impl(&state, &id, &title)
}

fn conversation_rename_impl(state: &AppState, id: &str, title: &str) -> AppResult<Conversation> {
    repo::conversation::rename(&*lock_db(state)?, id, title)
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
    message_list_impl(&state, &conversation_id)
}

fn message_list_impl(state: &AppState, conversation_id: &str) -> AppResult<Vec<Message>> {
    let conn = lock_db(state)?;
    // Distinguish "no messages yet" from "no such conversation".
    repo::conversation::get(&conn, conversation_id)?;
    repo::message::list(&conn, conversation_id)
}

#[tauri::command]
pub fn message_list_page(
    state: State<'_, AppState>,
    conversation_id: String,
    before: Option<MessageCursor>,
    after: Option<MessageCursor>,
    limit: Option<u32>,
) -> AppResult<MessagePage> {
    message_list_page_inner(&state, &conversation_id, before.as_ref(), after.as_ref(), limit)
}

pub(crate) fn message_list_page_inner(
    state: &AppState,
    conversation_id: &str,
    before: Option<&MessageCursor>,
    after: Option<&MessageCursor>,
    limit: Option<u32>,
) -> AppResult<MessagePage> {
    if before.is_some() && after.is_some() {
        return Err(AppError::invalid(
            "before 和 after 游标不能同时指定",
        ));
    }
    let page_limit = limit
        .map(|v| v as usize)
        .unwrap_or(repo::message::DEFAULT_MESSAGE_PAGE_LIMIT);
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    match after {
        Some(cursor) => repo::message::list_page_after(&conn, conversation_id, cursor, page_limit),
        None => repo::message::list_page_before(&conn, conversation_id, before, page_limit),
    }
}

#[tauri::command]
pub fn message_list_around(
    state: State<'_, AppState>,
    conversation_id: String,
    target_message_id: String,
    before_limit: Option<u32>,
    after_limit: Option<u32>,
) -> AppResult<MessagePage> {
    message_list_around_inner(
        &state,
        &conversation_id,
        &target_message_id,
        before_limit,
        after_limit,
    )
}

pub(crate) fn message_list_around_inner(
    state: &AppState,
    conversation_id: &str,
    target_message_id: &str,
    before_limit: Option<u32>,
    after_limit: Option<u32>,
) -> AppResult<MessagePage> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    repo::message::list_page_around(
        &conn,
        conversation_id,
        target_message_id,
        before_limit.map(|v| v as usize).unwrap_or(50),
        after_limit.map(|v| v as usize).unwrap_or(50),
    )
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
    fn create_defaults_blank_title_and_reuses_empty_default() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let first = create(&state, None, None).unwrap();
        assert_eq!(first.title, DEFAULT_TITLE);
        let second = create(&state, Some("   ".into()), None).unwrap();
        assert_eq!(second.title, DEFAULT_TITLE);
        assert_eq!(second.id, first.id);
        let named = create(&state, Some(" Ideas ".into()), None).unwrap();
        assert_eq!(named.title, "Ideas");
        assert_ne!(named.id, first.id);
    }

    #[test]
    fn message_list_page_and_around_validate_inputs_and_serialize_camel_case() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let conv = create(&state, Some("Paged".into()), None).unwrap();
        let m1 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "first",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let _m2 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "second",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        // Missing conversation -> NotFound
        assert_eq!(
            message_list_page_inner(&state, "missing", None, None, Some(10))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        // Both before and after -> Invalid
        let cur = MessageCursor {
            created_at: m1.created_at,
            id: m1.id.clone(),
        };
        assert_eq!(
            message_list_page_inner(&state, &conv.id, Some(&cur), Some(&cur), Some(10))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        let page = message_list_page_inner(&state, &conv.id, None, None, Some(1)).unwrap();
        assert_eq!(page.messages.len(), 1);
        assert!(page.has_older);
        assert!(!page.has_newer);
        let json = serde_json::to_string(&page).unwrap();
        assert!(json.contains("\"hasOlder\""));
        assert!(json.contains("\"hasNewer\""));
        assert!(json.contains("\"oldestCursor\""));
        assert!(json.contains("\"newestCursor\""));
        assert!(json.contains("\"createdAt\""));

        let around = message_list_around_inner(&state, &conv.id, &m1.id, Some(5), Some(5)).unwrap();
        assert_eq!(around.messages.len(), 2);
        assert!(!around.has_older);
        assert!(!around.has_newer);
    }
    #[test]
    fn conversation_and_message_commands_cover_success_and_error_paths() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        assert!(conversation_list_impl(&state).unwrap().is_empty());

        let conv = create(&state, Some("Chat".into()), None).unwrap();
        assert_eq!(conversation_list_impl(&state).unwrap().len(), 1);

        let archived = conversation_set_archived_impl(&state, &conv.id, true).unwrap();
        assert!(archived.archived);
        let unarchived = conversation_set_archived_impl(&state, &conv.id, false).unwrap();
        assert!(!unarchived.archived);
        assert_eq!(
            conversation_set_archived_impl(&state, "missing", true)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        let configured = conversation_configure_impl(
            &state,
            &conv.id,
            crate::contract::SystemPromptMode::Replace,
            Some("custom prompt"),
        )
        .unwrap();
        assert_eq!(configured.system_prompt_mode, crate::contract::SystemPromptMode::Replace);
        assert_eq!(configured.system_prompt_override.as_deref(), Some("custom prompt"));
        let appended = conversation_configure_impl(
            &state,
            &conv.id,
            crate::contract::SystemPromptMode::Append,
            Some("more"),
        )
        .unwrap();
        assert_eq!(appended.system_prompt_override.as_deref(), Some("more"));
        let inherited =
            conversation_configure_impl(&state, &conv.id, crate::contract::SystemPromptMode::Inherit, None)
                .unwrap();
        assert_eq!(inherited.system_prompt_override, None);
        let empty = conversation_configure_impl(
            &state,
            &conv.id,
            crate::contract::SystemPromptMode::Empty,
            Some("ignored"),
        )
        .unwrap();
        assert_eq!(empty.system_prompt_override.as_deref(), Some(""));
        assert!(conversation_configure_impl(
            &state,
            "missing",
            crate::contract::SystemPromptMode::Inherit,
            None
        )
        .is_err());

        let allowed = conversation_set_tool_approval_policy_impl(
            &state,
            &conv.id,
            crate::contract::ToolApprovalPolicy::Allow,
        )
        .unwrap();
        assert_eq!(allowed.tool_approval_policy, crate::contract::ToolApprovalPolicy::Allow);
        let denied = conversation_set_tool_approval_policy_impl(
            &state,
            &conv.id,
            crate::contract::ToolApprovalPolicy::Deny,
        )
        .unwrap();
        assert_eq!(denied.tool_approval_policy, crate::contract::ToolApprovalPolicy::Deny);
        assert!(conversation_set_tool_approval_policy_impl(
            &state,
            "missing",
            crate::contract::ToolApprovalPolicy::Ask
        )
        .is_err());

        let off = conversation_set_web_search_enabled_impl(&state, &conv.id, false).unwrap();
        assert!(!off.web_search_enabled);
        let on = conversation_set_web_search_enabled_impl(&state, &conv.id, true).unwrap();
        assert!(on.web_search_enabled);
        assert!(conversation_set_web_search_enabled_impl(&state, "missing", true).is_err());

        let renamed = conversation_rename_impl(&state, &conv.id, "  Renamed  ").unwrap();
        assert_eq!(renamed.title, "Renamed");
        assert!(conversation_rename_impl(&state, &conv.id, "   ").is_err());
        assert!(conversation_rename_impl(&state, "missing", "Title").is_err());

        assert_eq!(
            message_list_impl(&state, "missing").unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );
        assert!(message_list_impl(&state, &conv.id).unwrap().is_empty());

        let m1 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "one",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let m2 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "two",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let _m3 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "three",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        assert_eq!(message_list_impl(&state, &conv.id).unwrap().len(), 3);

        // after cursor branch and default limit branch
        let cursor = MessageCursor {
            created_at: m1.created_at,
            id: m1.id.clone(),
        };
        let after_page = message_list_page_inner(&state, &conv.id, None, Some(&cursor), Some(2)).unwrap();
        assert!(after_page.messages.iter().all(|m| m.id != m1.id));
        assert_eq!(after_page.messages.len(), 2);
        let default_page = message_list_page_inner(&state, &conv.id, None, None, None).unwrap();
        assert_eq!(default_page.messages.len(), 3);
        let before_cursor = MessageCursor {
            created_at: m2.created_at,
            id: m2.id.clone(),
        };
        let before_page = message_list_page_inner(&state, &conv.id, Some(&before_cursor), None, Some(1)).unwrap();
        assert_eq!(before_page.messages.len(), 1);

        assert_eq!(
            message_list_around_inner(&state, "missing", &m1.id, None, None)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
        let around_default = message_list_around_inner(&state, &conv.id, &m2.id, None, None).unwrap();
        assert_eq!(around_default.messages.len(), 3);

        assert!(delete_conversation(&state, "missing").is_err());
        delete_conversation(&state, &conv.id).unwrap();
        assert!(conversation_list_impl(&state).unwrap().is_empty());
    }
}
