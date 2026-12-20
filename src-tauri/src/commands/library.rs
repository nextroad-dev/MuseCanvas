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
    Ok(local_search::capability_info(&*lock_db(&state)?))
}

#[tauri::command]
pub async fn library_search(
    state: State<'_, AppState>,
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
    Ok(search_cancel_registry().cancel(&search_id))
}

#[tauri::command]
pub async fn library_search_rebuild(
    state: State<'_, AppState>,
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
    local_search::list_artifacts(&*lock_db(&state)?, &query)
}

#[tauri::command]
pub fn library_copy_artifact(
    state: State<'_, AppState>,
    source_artifact_id: String,
    source_version_id: Option<String>,
    target_conversation_id: String,
) -> AppResult<ArtifactCopyResult> {
    let conn = lock_db(&state)?;
    local_search::copy_artifact_to_conversation(
        &conn,
        &state.data_dir,
        &source_artifact_id,
        source_version_id.as_deref(),
        &target_conversation_id,
    )
}
