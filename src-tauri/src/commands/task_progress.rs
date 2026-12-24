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
    task_progress_list_impl(&state, &conversation_id)
}

fn task_progress_list_impl(
    state: &AppState,
    conversation_id: &str,
) -> AppResult<Vec<ConversationTask>> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    repo::task_progress::list_for_conversation(&conn, conversation_id)
}

#[tauri::command]
pub fn task_progress_cancel(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<ConversationTask> {
    task_progress_cancel_impl(&state, &conversation_id, &task_id)
}

fn task_progress_cancel_impl(
    state: &AppState,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<ConversationTask> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    repo::task_progress::cancel_task(&conn, conversation_id, task_id)
}

#[tauri::command]
pub fn task_progress_prepare_resume(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<TaskResumeContext> {
    task_progress_prepare_resume_impl(&state, &conversation_id, &task_id)
}

fn task_progress_prepare_resume_impl(
    state: &AppState,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<TaskResumeContext> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    repo::task_progress::prepare_resume(&conn, conversation_id, task_id)
}

#[tauri::command]
pub fn task_progress_dismiss(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<()> {
    task_progress_dismiss_impl(&state, &conversation_id, &task_id)
}

fn task_progress_dismiss_impl(
    state: &AppState,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<()> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    repo::task_progress::dismiss_task(&conn, conversation_id, task_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        ErrorKind, InMemoryCredentialStore, TaskStepStatus, TaskStepStatus as StepStatus,
    };
    use crate::repo::task_progress::StepStatusUpdate;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        )
    }

    #[test]
    fn task_progress_commands_cover_list_cancel_resume_and_dismiss() {
        let state = state();
        let (conv_id, other_conv_id) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "任务会话").unwrap();
            let other = repo::conversation::create(&conn, "其他会话").unwrap();
            (conv.id, other.id)
        };

        assert_eq!(
            task_progress_list_impl(&state, "missing-conv")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            task_progress_cancel_impl(&state, "missing-conv", "task")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            task_progress_prepare_resume_impl(&state, "missing-conv", "task")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            task_progress_dismiss_impl(&state, "missing-conv", "task")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let task = {
            let conn = state.db.lock().unwrap();
            repo::task_progress::create_or_replace_plan(
                &conn,
                &conv_id,
                Some("req-1"),
                None,
                "整理资料",
                &["收集".to_string(), "汇总".to_string()],
                Some(1),
            )
            .unwrap()
        };
        assert_eq!(task.status, StepStatus::Running);
        let listed = task_progress_list_impl(&state, &conv_id).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, task.id);
        assert_eq!(listed[0].steps.len(), 2);

        assert_eq!(
            task_progress_prepare_resume_impl(&state, &conv_id, &task.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            task_progress_cancel_impl(&state, &other_conv_id, &task.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let cancelled = task_progress_cancel_impl(&state, &conv_id, &task.id).unwrap();
        assert_eq!(cancelled.status, StepStatus::Cancelled);
        assert!(cancelled
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Cancelled));
        let cancelled_again = task_progress_cancel_impl(&state, &conv_id, &task.id).unwrap();
        assert_eq!(cancelled_again.status, StepStatus::Cancelled);

        let resumed = task_progress_prepare_resume_impl(&state, &conv_id, &task.id).unwrap();
        assert_eq!(resumed.task.status, StepStatus::Pending);
        assert!(resumed.resume_prompt.contains("整理资料"));
        assert!(resumed.resume_prompt.contains("收集"));
        assert!(resumed.resume_prompt.contains("汇总"));

        task_progress_dismiss_impl(&state, &conv_id, &task.id).unwrap();
        assert!(task_progress_list_impl(&state, &conv_id).unwrap().is_empty());
        assert_eq!(
            task_progress_dismiss_impl(&state, &conv_id, &task.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn task_progress_completed_task_rejects_cancel_and_resume() {
        let state = state();
        let conv_id = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "完成任务会话").unwrap();
            let task = repo::task_progress::create_or_replace_plan(
                &conn,
                &conv.id,
                None,
                None,
                "写报告",
                &["草稿".to_string()],
                None,
            )
            .unwrap();
            repo::task_progress::update_steps(
                &conn,
                &conv.id,
                None,
                Some(&task.id),
                &[StepStatusUpdate {
                    seq: 1,
                    status: TaskStepStatus::Completed,
                    detail: Some("done".into()),
                    side_effect_committed: Some(true),
                }],
            )
            .unwrap();
            conv.id
        };
        let tasks = task_progress_list_impl(&state, &conv_id).unwrap();
        assert_eq!(tasks[0].status, StepStatus::Completed);
        assert_eq!(
            task_progress_cancel_impl(&state, &conv_id, &tasks[0].id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            task_progress_prepare_resume_impl(&state, &conv_id, &tasks[0].id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn task_progress_command_wrappers_cover_list_cancel_resume_dismiss() {
        let state = state();
        let conv_id = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "命令任务会话").unwrap();
            let task = repo::task_progress::create_or_replace_plan(
                &conn,
                &conv.id,
                Some("req-command"),
                None,
                "命令任务",
                &["第一步".to_string(), "第二步".to_string()],
                Some(1),
            )
            .unwrap();
            assert_eq!(task.status, TaskStepStatus::Running);
            conv.id
        };
        let listed = task_progress_list(command_state(&state), conv_id.clone()).unwrap();
        assert_eq!(listed.len(), 1);
        let task_id = listed[0].id.clone();

        let cancelled =
            task_progress_cancel(command_state(&state), conv_id.clone(), task_id.clone()).unwrap();
        assert_eq!(cancelled.status, TaskStepStatus::Cancelled);

        let resumed = task_progress_prepare_resume(
            command_state(&state),
            conv_id.clone(),
            task_id.clone(),
        )
        .unwrap();
        assert_eq!(resumed.task.status, TaskStepStatus::Pending);
        assert!(resumed.resume_prompt.contains("命令任务"));

        task_progress_dismiss(command_state(&state), conv_id.clone(), task_id.clone()).unwrap();
        assert!(task_progress_list(command_state(&state), conv_id).unwrap().is_empty());
    }
}
