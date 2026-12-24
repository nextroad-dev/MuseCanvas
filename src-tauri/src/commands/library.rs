//! Tauri commands for offline local search and the Artifact library.

use crate::commands::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactCopyResult, LibraryListQuery, LibraryListResult,
    LocalSearchCapability, LocalSearchQuery, LocalSearchRebuildResult, LocalSearchResult,
};
use crate::local_search::{self, SearchCancelRegistry};
use crate::AppState;
use std::sync::{Arc, OnceLock};
use tauri::State;

static SEARCH_CANCEL_REGISTRY: OnceLock<SearchCancelRegistry> = OnceLock::new();

pub(crate) fn search_cancel_registry() -> &'static SearchCancelRegistry {
    SEARCH_CANCEL_REGISTRY.get_or_init(SearchCancelRegistry::new)
}

#[tauri::command]
pub fn library_search_capability(state: State<'_, AppState>) -> AppResult<LocalSearchCapability> {
    library_search_capability_impl(&state)
}

fn library_search_capability_impl(state: &AppState) -> AppResult<LocalSearchCapability> {
    Ok(local_search::capability_info(&*lock_db(state)?))
}

#[tauri::command]
pub async fn library_search(
    state: State<'_, AppState>,
    query: LocalSearchQuery,
) -> AppResult<LocalSearchResult> {
    library_search_impl(&state, query).await
}

async fn library_search_impl(
    state: &AppState,
    query: LocalSearchQuery,
) -> AppResult<LocalSearchResult> {
    let search_id = query
        .search_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(crate::repo::new_id);
    let cancel = search_cancel_registry().register(&search_id);
    let db = Arc::clone(&state.db);
    let data_dir = state.data_dir.clone();
    let search_id_done = search_id.clone();

    let result = tokio::task::spawn_blocking(move || {
        let conn = db
            .lock()
            .map_err(|e| AppError::internal(format!("database lock poisoned: {e}")))?;
        local_search::search(&conn, &data_dir, &query, &cancel)
    })
    .await
    .map_err(|e| AppError::internal(format!("search task failed: {e}")))?;

    search_cancel_registry().finish(&search_id_done);
    result
}

#[tauri::command]
pub fn library_search_cancel(search_id: String) -> AppResult<bool> {
    Ok(library_search_cancel_impl(&search_id))
}

fn library_search_cancel_impl(search_id: &str) -> bool {
    search_cancel_registry().cancel(search_id)
}

#[tauri::command]
pub async fn library_search_rebuild(
    state: State<'_, AppState>,
    search_id: Option<String>,
) -> AppResult<LocalSearchRebuildResult> {
    library_search_rebuild_impl(&state, search_id).await
}

async fn library_search_rebuild_impl(
    state: &AppState,
    search_id: Option<String>,
) -> AppResult<LocalSearchRebuildResult> {
    let rebuild_id = search_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "rebuild".to_owned());
    let cancel = search_cancel_registry().register(&rebuild_id);
    let db = Arc::clone(&state.db);
    let data_dir = state.data_dir.clone();
    let rebuild_done = rebuild_id.clone();

    let result = tokio::task::spawn_blocking(move || {
        let conn = db
            .lock()
            .map_err(|e| AppError::internal(format!("database lock poisoned: {e}")))?;
        local_search::rebuild_all(&conn, &data_dir, &cancel)
    })
    .await
    .map_err(|e| AppError::internal(format!("search rebuild task failed: {e}")))?;

    search_cancel_registry().finish(&rebuild_done);
    result
}

#[tauri::command]
pub fn library_list_artifacts(
    state: State<'_, AppState>,
    query: LibraryListQuery,
) -> AppResult<LibraryListResult> {
    library_list_artifacts_impl(&state, &query)
}

fn library_list_artifacts_impl(
    state: &AppState,
    query: &LibraryListQuery,
) -> AppResult<LibraryListResult> {
    local_search::list_artifacts(&*lock_db(state)?, query)
}

#[tauri::command]
pub fn library_copy_artifact(
    state: State<'_, AppState>,
    source_artifact_id: String,
    source_version_id: Option<String>,
    target_conversation_id: String,
) -> AppResult<ArtifactCopyResult> {
    library_copy_artifact_impl(
        &state,
        &source_artifact_id,
        source_version_id.as_deref(),
        &target_conversation_id,
    )
}

fn library_copy_artifact_impl(
    state: &AppState,
    source_artifact_id: &str,
    source_version_id: Option<&str>,
    target_conversation_id: &str,
) -> AppResult<ArtifactCopyResult> {
    let conn = lock_db(state)?;
    local_search::copy_artifact_to_conversation(
        &conn,
        &state.data_dir,
        source_artifact_id,
        source_version_id,
        target_conversation_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        ArtifactType, ErrorKind, InMemoryCredentialStore, LocalSearchQuery, MessageRole,
        MessageStatus, SearchEntityKind, SearchScope,
    };
    use crate::repo;
    use std::path::PathBuf;

    fn temp_data_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-commands-library-{label}-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_with_dir(dir: &PathBuf) -> AppState {
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.data_dir = dir.clone();
        state
    }

    fn search_query(text: &str, search_id: Option<&str>) -> LocalSearchQuery {
        LocalSearchQuery {
            query: text.to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::All,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(20),
            offset: Some(0),
            search_id: search_id.map(str::to_owned),
        }
    }

    #[test]
    fn capability_and_cancel_commands_round_trip() {
        let dir = temp_data_dir("capability");
        let state = state_with_dir(&dir);

        let cap = library_search_capability_impl(&state).unwrap();
        assert!(!cap.note.is_empty());
        assert!(cap.fts5_available || matches!(cap.mode, crate::contract::LocalSearchMode::LikeFallback));

        let id = format!("cancel-{}", repo::new_id());
        let token = search_cancel_registry().register(&id);
        assert!(!token.is_cancelled());
        assert!(library_search_cancel_impl(&id));
        assert!(token.is_cancelled());
        search_cancel_registry().finish(&id);
        assert!(!library_search_cancel_impl(&id));
        assert!(!library_search_cancel_impl(&format!("missing-{}", repo::new_id())));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn search_command_returns_hits_and_finishes_search_id() {
        let dir = temp_data_dir("search");
        let state = state_with_dir(&dir);
        let msg = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "检索会话").unwrap();
            repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "季度复盘 alpha-token-93 增长分析",
                MessageStatus::Done,
                None,
            )
            .unwrap()
        };

        let sid = format!("search-{}", repo::new_id());
        let result = library_search_impl(&state, search_query("alpha-token-93", Some(&sid)))
            .await
            .unwrap();
        assert!(!result.cancelled);
        assert!(result.hits.iter().any(|hit| hit.entity_id == msg.id));
        assert!(!search_cancel_registry().cancel(&sid));

        // Blank search_id falls back to a generated id and still succeeds.
        let blank_id = library_search_impl(&state, search_query("alpha-token-93", Some("   ")))
            .await
            .unwrap();
        assert!(!blank_id.cancelled);
        assert!(blank_id.hits.iter().any(|hit| hit.entity_id == msg.id));

        // Empty query performs the unfiltered listing branch.
        let empty = library_search_impl(&state, search_query("", None))
            .await
            .unwrap();
        assert!(!empty.cancelled);
        assert!(empty.hits.iter().any(|hit| hit.entity_id == msg.id));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rebuild_command_indexes_messages_and_cleans_registry() {
        let dir = temp_data_dir("rebuild");
        let state = state_with_dir(&dir);
        {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "重建会话").unwrap();
            repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "重建索引内容",
                MessageStatus::Done,
                None,
            )
            .unwrap();
        }

        let sid = format!("rebuild-{}", repo::new_id());
        let result = library_search_rebuild_impl(&state, Some(sid.clone()))
            .await
            .unwrap();
        assert!(result.indexed_messages >= 1);
        assert_eq!(result.indexed_artifacts, 0);
        assert!(!search_cancel_registry().cancel(&sid));

        let default_result = library_search_rebuild_impl(&state, Some("  ".into()))
            .await
            .unwrap();
        assert!(default_result.indexed_messages >= 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn list_and_copy_artifact_commands_cover_success_and_errors() {
        let dir = temp_data_dir("library");
        let state = state_with_dir(&dir);
        let (project, conv_a, conv_b, artifact, artifact_v2) = {
            let conn = state.db.lock().unwrap();
            let project_a = crate::projects::repo::create(&conn, "项目甲", None, None).unwrap();
            let conv_a = repo::conversation::create(&conn, "甲会话").unwrap();
            let conv_b = repo::conversation::create(&conn, "乙会话").unwrap();
            crate::projects::repo::move_conversation(&conn, &conv_a.id, Some(&project_a.id))
                .unwrap();
            let artifact = repo::artifact::create(
                &conn,
                &dir,
                &conv_a.id,
                ArtifactType::Markdown,
                "季度复盘",
                "# 第一版",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let artifact_v2 = repo::artifact::update(
                &conn,
                &dir,
                &artifact.id,
                &artifact.version_id,
                "# 第二版",
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (project_a, conv_a, conv_b, artifact, artifact_v2)
        };

        // All-scope listing includes the artifact, and query filtering works.
        let all = library_list_artifacts_impl(&state, &LibraryListQuery::default()).unwrap();
        assert_eq!(all.total, 1);
        assert_eq!(all.items[0].artifact_id, artifact.id);
        assert_eq!(all.items[0].project_name.as_deref(), Some("项目甲"));
        let filtered = library_list_artifacts_impl(
            &state,
            &LibraryListQuery {
                query: Some("季度".into()),
                artifact_type: Some(ArtifactType::Markdown),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(filtered.items.len(), 1);
        let miss = library_list_artifacts_impl(
            &state,
            &LibraryListQuery {
                artifact_type: Some(ArtifactType::Chart),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(miss.items.is_empty());

        // Invalid scoped listing queries are rejected.
        let invalid_project = library_list_artifacts_impl(
            &state,
            &LibraryListQuery {
                scope: SearchScope::Project,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(invalid_project.kind, ErrorKind::Invalid);
        let invalid_conv = library_list_artifacts_impl(
            &state,
            &LibraryListQuery {
                scope: SearchScope::Conversation,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(invalid_conv.kind, ErrorKind::Invalid);

        // Copying a specific historical version preserves provenance.
        let copied = library_copy_artifact_impl(
            &state,
            &artifact.id,
            Some(&artifact.version_id),
            &conv_b.id,
        )
        .unwrap();
        assert_ne!(copied.artifact.id, artifact.id);
        assert_eq!(copied.artifact.conversation_id, conv_b.id);
        assert_eq!(copied.artifact.content, "# 第一版");
        assert_eq!(copied.copied_from_artifact_id, artifact.id);
        assert_eq!(copied.copied_from_version_id, artifact.version_id);
        assert_eq!(copied.copied_from_conversation_id, conv_a.id);
        // Latest version is unchanged by the copy.
        let latest = {
            let conn = state.db.lock().unwrap();
            repo::artifact::read(&conn, &dir, &artifact.id, None).unwrap()
        };
        assert_eq!(latest.version_id, artifact_v2.version_id);
        let _ = project;

        // Missing target conversation / source artifact propagate NotFound.
        assert_eq!(
            library_copy_artifact_impl(&state, &artifact.id, None, "missing-conv")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            library_copy_artifact_impl(&state, "missing-artifact", None, &conv_b.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn poisoned_lock_reports_internal_errors() {
        let state = state_with_dir(&temp_data_dir("poison"));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.db.lock().unwrap();
            panic!("poison db lock");
        }));
        assert_eq!(
            library_search_impl(&state, search_query("x", None))
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
        assert_eq!(
            library_search_rebuild_impl(&state, None)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
        assert_eq!(
            library_search_capability_impl(&state).unwrap_err().kind,
            ErrorKind::Internal
        );
    }

    #[tokio::test]
    async fn tauri_state_wrappers_delegate_to_impls() {
        use tauri::State;

        fn state_ref<'a>(state: &'a AppState) -> State<'a, AppState> {
            assert_eq!(
                std::mem::size_of::<State<'_, AppState>>(),
                std::mem::size_of::<&AppState>()
            );
            unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
        }

        let dir = temp_data_dir("wrappers");
        let state = state_with_dir(&dir);

        let capability = library_search_capability(state_ref(&state)).unwrap();
        assert!(!capability.note.is_empty());

        let sid = format!("wrapper-search-{}", repo::new_id());
        let found = library_search(state_ref(&state), search_query("wrapper", Some(&sid)))
            .await
            .unwrap();
        assert!(!found.cancelled);
        assert!(!library_search_cancel(sid).unwrap());
        let cancel_id = format!("wrapper-cancel-{}", repo::new_id());
        let token = search_cancel_registry().register(&cancel_id);
        assert!(library_search_cancel(cancel_id.clone()).unwrap());
        assert!(token.is_cancelled());
        search_cancel_registry().finish(&cancel_id);

        let rebuilt = library_search_rebuild(state_ref(&state), Some("  ".into()))
            .await
            .unwrap();
        assert_eq!(rebuilt.indexed_artifacts, 0);

        let listed = library_list_artifacts(state_ref(&state), LibraryListQuery::default()).unwrap();
        assert_eq!(listed.total, 0);

        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "目标会话").unwrap()
        };
        let artifact = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                "源文档",
                "# 内容",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let target = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "复制目标").unwrap()
        };
        let copied = library_copy_artifact(
            state_ref(&state),
            artifact.id.clone(),
            None,
            target.id.clone(),
        )
        .unwrap();
        assert_eq!(copied.artifact.conversation_id, target.id);
        assert_eq!(copied.copied_from_artifact_id, artifact.id);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
