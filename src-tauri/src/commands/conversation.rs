//! Conversation and message commands.

use crate::contract::{
    AppError, AppResult, Conversation, ConversationBatchInput, ConversationBatchResult,
    ConversationPurgeInput, Message, MessageCursor, MessagePage, SmartFilter, SystemPromptMode,
    ToolApprovalPolicy,
};
use crate::repo;
use crate::AppState;
use rusqlite::Connection;
use std::sync::MutexGuard;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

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
    repo::conversation::set_archived(&*lock_db(&state)?, &conversation_id, archived)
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
pub fn conversation_set_preferred_model(
    state: State<'_, AppState>,
    conversation_id: String,
    model_id: Option<String>,
) -> AppResult<Conversation> {
    repo::conversation::set_preferred_model(&*lock_db(&state)?, &conversation_id, model_id.as_deref())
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

#[tauri::command]
pub fn message_set_favorite(
    state: State<'_, AppState>,
    message_id: String,
    favorite: bool,
) -> AppResult<Message> {
    repo::message::set_favorite(&*lock_db(&state)?, &message_id, favorite)
}

#[tauri::command]
pub fn message_list_favorites(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> AppResult<Vec<Message>> {
    repo::message::list_favorites(&*lock_db(&state)?, project_id.as_deref())
}

/// Opens the OS native folder picker for authorized batch conversation export directories (A10).
#[tauri::command]
pub async fn conversation_pick_export_dir(
    app: AppHandle,
    window: WebviewWindow,
) -> AppResult<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_parent(&window)
        .set_title("选择批量导出目录")
        .pick_folder(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| AppError::internal("系统文件夹选择器当前不可用"))?;
    let Some(folder) = picked else {
        return Ok(None);
    };
    let path_buf = folder
        .into_path()
        .map_err(|e| AppError::invalid(format!("无法读取所选目录：{e}")))?;
    let path_str = path_buf
        .to_str()
        .ok_or_else(|| AppError::invalid("所选目录包含无法识别的字符"))?
        .to_owned();
    Ok(Some(path_str))
}

#[tauri::command]
pub fn smart_filter_list(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> AppResult<Vec<SmartFilter>> {
    repo::message::smart_filter_list(&*lock_db(&state)?, project_id.as_deref())
}

#[tauri::command]
pub fn smart_filter_save(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    project_id: Option<String>,
    filter_ast: serde_json::Value,
) -> AppResult<SmartFilter> {
    repo::message::smart_filter_save(
        &*lock_db(&state)?,
        id.as_deref(),
        &name,
        project_id.as_deref(),
        &filter_ast,
    )
}

#[tauri::command]
pub fn smart_filter_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    repo::message::smart_filter_delete(&*lock_db(&state)?, &id)
}

#[tauri::command]
pub fn conversation_batch_action(
    state: State<'_, AppState>,
    input: ConversationBatchInput,
) -> AppResult<ConversationBatchResult> {
    repo::conversation::batch_action(&*lock_db(&state)?, &input)
}

#[tauri::command]
pub fn conversation_list_trash(state: State<'_, AppState>) -> AppResult<Vec<Conversation>> {
    repo::conversation::list_trash(&*lock_db(&state)?)
}

#[tauri::command]
pub fn conversation_trash(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Conversation> {
    repo::conversation::trash(&*lock_db(&state)?, &conversation_id)
}

#[tauri::command]
pub fn conversation_restore(
    state: State<'_, AppState>,
    conversation_id: String,
    fallback_project_id: Option<String>,
) -> AppResult<Conversation> {
    let conn = lock_db(&state)?;
    let restored = repo::conversation::restore(
        &conn,
        &conversation_id,
        fallback_project_id.as_deref(),
    )?;
    // A11: rebuild this conversation's search/library index entries after leaving the recycle bin.
    crate::local_search::index::reindex_conversation(&conn, &state.data_dir, &conversation_id)?;
    Ok(restored)
}

#[tauri::command]
pub fn conversation_purge(
    state: State<'_, AppState>,
    input: ConversationPurgeInput,
) -> AppResult<()> {
    if !input.purge_confirmed {
        return Err(AppError::invalid("永久删除会话前必须完成二次确认 (purgeConfirmed=true)"));
    }
    delete_conversation(&state, &input.conversation_id)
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

    fn state_arg<'a>(state: &'a AppState) -> State<'a, AppState> {
        // SAFETY: `tauri::State` is a single-reference wrapper around a managed value;
        // tests construct it directly instead of booting a full Tauri runtime.
        unsafe { std::mem::transmute::<&'a AppState, State<'a, AppState>>(state) }
    }

    #[test]
    fn conversation_command_wrappers_cover_crud_settings_and_messages() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        assert!(conversation_list(state_arg(&state)).unwrap().is_empty());

        let conv = conversation_create(state_arg(&state), None, None).unwrap();
        assert_eq!(conv.title, DEFAULT_TITLE);
        assert_eq!(conversation_list(state_arg(&state)).unwrap().len(), 1);

        let project = crate::projects::repo::create(
            &*state.db.lock().unwrap(),
            "Project",
            None,
            None,
        )
        .unwrap();
        let scoped = conversation_create(
            state_arg(&state),
            Some("Scoped".into()),
            Some(project.id.clone()),
        )
        .unwrap();
        assert_eq!(scoped.project_id.as_deref(), Some(project.id.as_str()));

        let configured = conversation_configure(
            state_arg(&state),
            conv.id.clone(),
            SystemPromptMode::Append,
            Some("extra".into()),
        )
        .unwrap();
        assert_eq!(configured.system_prompt_mode, SystemPromptMode::Append);
        assert_eq!(configured.system_prompt_override.as_deref(), Some("extra"));
        let inherited = conversation_configure(
            state_arg(&state),
            conv.id.clone(),
            SystemPromptMode::Inherit,
            None,
        )
        .unwrap();
        assert_eq!(inherited.system_prompt_override, None);
        assert_eq!(
            conversation_configure(
                state_arg(&state),
                "missing".into(),
                SystemPromptMode::Inherit,
                None,
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::NotFound
        );

        let archived =
            conversation_set_archived(state_arg(&state), conv.id.clone(), true).unwrap();
        assert!(archived.archived);
        assert!(!conversation_set_archived(state_arg(&state), conv.id.clone(), false)
            .unwrap()
            .archived);

        let allow = conversation_set_tool_approval_policy(
            state_arg(&state),
            conv.id.clone(),
            ToolApprovalPolicy::Allow,
        )
        .unwrap();
        assert_eq!(allow.tool_approval_policy, ToolApprovalPolicy::Allow);

        let searched =
            conversation_set_web_search_enabled(state_arg(&state), conv.id.clone(), true).unwrap();
        assert!(searched.web_search_enabled);

        let preferred = conversation_set_preferred_model(
            state_arg(&state),
            conv.id.clone(),
            Some("model-1".into()),
        )
        .unwrap();
        assert_eq!(preferred.preferred_model_id.as_deref(), Some("model-1"));
        let cleared =
            conversation_set_preferred_model(state_arg(&state), conv.id.clone(), None).unwrap();
        assert_eq!(cleared.preferred_model_id, None);

        let renamed =
            conversation_rename(state_arg(&state), conv.id.clone(), "Renamed".into()).unwrap();
        assert_eq!(renamed.title, "Renamed");
        assert_eq!(
            conversation_rename(state_arg(&state), conv.id.clone(), "   ".into())
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        let msg1 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "one",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg2 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "two",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg3 = repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "three",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        let fav = message_set_favorite(state_arg(&state), msg1.id.clone(), true).unwrap();
        assert!(fav.favorite);
        let favorites = message_list_favorites(state_arg(&state), None).unwrap();
        assert_eq!(favorites.len(), 1);
        assert_eq!(favorites[0].id, msg1.id);
        assert!(message_list_favorites(state_arg(&state), Some(project.id.clone()))
            .unwrap()
            .is_empty());

        assert_eq!(message_list(state_arg(&state), conv.id.clone()).unwrap().len(), 3);
        assert_eq!(
            message_list(state_arg(&state), "missing".into())
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        let page_before = message_list_page(
            state_arg(&state),
            conv.id.clone(),
            Some(MessageCursor {
                created_at: msg3.created_at,
                id: msg3.id.clone(),
            }),
            None,
            Some(1),
        )
        .unwrap();
        assert_eq!(page_before.messages.len(), 1);
        assert!(page_before.has_older);
        let page_after = message_list_page(
            state_arg(&state),
            conv.id.clone(),
            None,
            Some(MessageCursor {
                created_at: msg1.created_at,
                id: msg1.id.clone(),
            }),
            None,
        )
        .unwrap();
        assert_eq!(page_after.messages.len(), 2);

        let around = message_list_around(
            state_arg(&state),
            conv.id.clone(),
            msg2.id.clone(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(around.messages.len(), 3);

        let saved = smart_filter_save(
            state_arg(&state),
            None,
            "Filter".into(),
            Some(project.id.clone()),
            serde_json::json!({"q": "one"}),
        )
        .unwrap();
        assert_eq!(smart_filter_list(state_arg(&state), Some(project.id.clone()))
            .unwrap()
            .len(), 1);
        let updated = smart_filter_save(
            state_arg(&state),
            Some(saved.id.clone()),
            "Filter 2".into(),
            None,
            serde_json::json!({"q": "two"}),
        )
        .unwrap();
        assert_eq!(updated.name, "Filter 2");
        smart_filter_delete(state_arg(&state), saved.id.clone()).unwrap();
        assert!(smart_filter_list(state_arg(&state), None).unwrap().is_empty());

        let batch = conversation_batch_action(
            state_arg(&state),
            ConversationBatchInput {
                ids: vec![conv.id.clone()],
                action: "archive".into(),
                target: None,
                request_id: "batch-1".into(),
            },
        )
        .unwrap();
        assert!(batch.item_results[0].ok);
        assert!(!batch.idempotent_replay);

        let trashed = conversation_trash(state_arg(&state), conv.id.clone()).unwrap();
        assert!(trashed.deleted_at.is_some());
        assert_eq!(conversation_list_trash(state_arg(&state)).unwrap().len(), 1);
        let restored =
            conversation_restore(state_arg(&state), conv.id.clone(), None).unwrap();
        assert!(restored.deleted_at.is_none());

        assert_eq!(
            conversation_purge(
                state_arg(&state),
                ConversationPurgeInput {
                    conversation_id: conv.id.clone(),
                    purge_confirmed: false,
                },
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );
        conversation_purge(
            state_arg(&state),
            ConversationPurgeInput {
                conversation_id: conv.id.clone(),
                purge_confirmed: true,
            },
        )
        .unwrap();
        assert!(conversation_list(state_arg(&state))
            .unwrap()
            .iter()
            .all(|c| c.id != conv.id));

        conversation_delete(state_arg(&state), scoped.id.clone()).unwrap();
        assert_eq!(
            conversation_delete(state_arg(&state), scoped.id.clone())
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
    }

    #[test]
    fn conversation_restore_reindexes_with_data_dir() {
        let root = std::env::temp_dir().join(format!("mc-conversation-restore-{}", repo::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut state =
            AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = root.clone();
        let conv = create(&state, Some("Restore me".into()), None).unwrap();
        repo::message::insert(
            &*state.db.lock().unwrap(),
            &conv.id,
            crate::contract::MessageRole::User,
            "searchable body",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        conversation_trash(state_arg(&state), conv.id.clone()).unwrap();
        let restored = conversation_restore(state_arg(&state), conv.id.clone(), None).unwrap();
        assert_eq!(restored.id, conv.id);
        assert!(restored.deleted_at.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lock_db_reports_poisoned_mutex() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.db.lock().unwrap();
            panic!("poison database lock");
        }));
        let err = lock_db(&state).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);
        assert!(err.message.contains("database lock poisoned"));
    }
}
