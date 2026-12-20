//! Tauri commands for conversation task progress checklists.

use super::conversation::lock_db;
use crate::contract::{AppResult, ConversationTask, TaskResumeContext};
use crate::repo;
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn task_progress_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ConversationTask>> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    repo::task_progress::list_for_conversation(&conn, &conversation_id)
}

#[tauri::command]
pub fn task_progress_cancel(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    repo::task_progress::cancel_task(&conn, &conversation_id, &task_id)
}

#[tauri::command]
pub fn task_progress_prepare_resume(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<TaskResumeContext> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    repo::task_progress::prepare_resume(&conn, &conversation_id, &task_id)
}

#[tauri::command]
pub fn task_progress_dismiss(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<()> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    repo::task_progress::dismiss_task(&conn, &conversation_id, &task_id)
}
