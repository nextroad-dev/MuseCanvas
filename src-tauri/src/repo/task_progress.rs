//! `conversation_tasks` and `conversation_task_steps` repositories.
//!
//! Tracks lightweight multi-step task checklists per conversation. Kept strictly
//! separate from staged `research_runs`: creating a task plan is rejected while
//! a research run is active in the same conversation.

use super::{expect_affected, map_constraint, new_id, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, ConversationTask, TaskProgressStep, TaskResumeContext, TaskStepStatus,
    ToolCallStatus,
};
use rusqlite::{params, Connection, OptionalExtension, Row};

pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_STEP_CHARS: usize = 120;
pub const MAX_STEPS: usize = 12;
pub const MAX_DETAIL_CHARS: usize = 400;

const TASK_COLS: &str =
    "id, conversation_id, title, status, request_id, assistant_message_id, created_at, updated_at";
const STEP_COLS: &str =
    "id, seq, title, status, detail, tool_call_id, side_effect_committed, updated_at";

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

fn validate_label(raw: &str, field: &str, max_chars: usize) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid(format!("{field} must not be empty")));
    }
    if trimmed.chars().count() > max_chars {
        return Err(AppError::invalid(format!(
            "{field} must be at most {max_chars} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

fn step_from_row(row: &Row<'_>) -> rusqlite::Result<TaskProgressStep> {
    let seq_raw: i64 = row.get(1)?;
    let committed_raw: i64 = row.get(6)?;
    Ok(TaskProgressStep {
        id: row.get(0)?,
        seq: u32::try_from(seq_raw).unwrap_or(1),
        title: row.get(2)?,
        status: text_enum_col(row, 3)?,
        detail: row.get(4)?,
        tool_call_id: row.get(5)?,
        side_effect_committed: committed_raw != 0,
        updated_at: row.get(7)?,
    })
}

fn task_from_row(
    row: &Row<'_>,
) -> rusqlite::Result<(
    String,
    String,
    String,
    TaskStepStatus,
    Option<String>,
    Option<String>,
    i64,
    i64,
)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        text_enum_col(row, 3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

fn hydrate_task(conn: &Connection, task_id: &str) -> AppResult<ConversationTask> {
    let row = conn
        .query_row(
            &format!("SELECT {TASK_COLS} FROM conversation_tasks WHERE id = ?1"),
            [task_id],
            task_from_row,
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => {
                AppError::not_found(format!("task {task_id} not found"))
            }
            other => other.into(),
        })?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {STEP_COLS} FROM conversation_task_steps WHERE task_id = ?1 ORDER BY seq ASC"
    ))?;
    let steps: Vec<TaskProgressStep> = stmt
        .query_map([task_id], step_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    let completed_count = steps
        .iter()
        .filter(|s| s.status == TaskStepStatus::Completed)
        .count() as u32;
    let total_count = steps.len() as u32;
    Ok(ConversationTask {
        id: row.0,
        conversation_id: row.1,
        title: row.2,
        status: row.3,
        request_id: row.4,
        assistant_message_id: row.5,
        completed_count,
        total_count,
        steps,
        created_at: row.6,
        updated_at: row.7,
    })
}

fn compute_aggregate_status(steps: &[TaskProgressStep]) -> TaskStepStatus {
    if steps.is_empty() {
        return TaskStepStatus::Pending;
    }
    if steps.iter().all(|s| s.status == TaskStepStatus::Completed) {
        return TaskStepStatus::Completed;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Failed) {
        return TaskStepStatus::Failed;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Running) {
        return TaskStepStatus::Running;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Pending)
        && steps.iter().any(|s| s.status == TaskStepStatus::Completed)
    {
        return TaskStepStatus::Running;
    }
    if steps
        .iter()
        .any(|s| s.status == TaskStepStatus::Interrupted)
    {
        return TaskStepStatus::Interrupted;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Cancelled) {
        return TaskStepStatus::Cancelled;
    }
    TaskStepStatus::Pending
}

fn is_terminal_task_status(status: TaskStepStatus) -> bool {
    matches!(
        status,
        TaskStepStatus::Completed | TaskStepStatus::Failed | TaskStepStatus::Cancelled
    )
}

/// Returns `true` when the conversation currently has an active (non-terminal) `research_runs` row.
pub fn has_active_research_run(conn: &Connection, conversation_id: &str) -> AppResult<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM research_runs
             WHERE conversation_id = ?1
               AND stage IN ('draft', 'awaitingConfirm', 'searching', 'synthesizing', 'generating')
             LIMIT 1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

/// Creates a new task plan for the conversation, cancelling any prior non-terminal task.
/// Rejected when a `research_runs` entry is active in the same conversation.
pub fn create_or_replace_plan(
    conn: &Connection,
    conversation_id: &str,
    request_id: Option<&str>,
    assistant_message_id: Option<&str>,
    title: &str,
    step_titles: &[String],
) -> AppResult<ConversationTask> {
    if has_active_research_run(conn, conversation_id)? {
        return Err(AppError::invalid(
            "当前会话有进行中的专题研究任务，请勿重复创建任务清单",
        ));
    }
    let title = validate_label(title, "title", MAX_TITLE_CHARS)?;
    if step_titles.is_empty() || step_titles.len() > MAX_STEPS {
        return Err(AppError::invalid(format!(
            "steps must contain between 1 and {MAX_STEPS} items"
        )));
    }
    let validated_steps: Vec<String> = step_titles
        .iter()
        .enumerate()
        .map(|(idx, s)| validate_label(s, &format!("steps[{idx}]"), MAX_STEP_CHARS))
        .collect::<AppResult<_>>()?;

    let now = now_ms();
    let tx = conn.unchecked_transaction()?;

    // Cancel any previous active/interrupted tasks in this conversation so only one checklist stays live.
    tx.execute(
        "UPDATE conversation_task_steps
         SET status = 'cancelled', updated_at = ?1
         WHERE task_id IN (
           SELECT id FROM conversation_tasks
           WHERE conversation_id = ?2 AND status IN ('pending', 'running', 'interrupted')
         ) AND status IN ('pending', 'running', 'interrupted')",
        params![now, conversation_id],
    )?;
    tx.execute(
        "UPDATE conversation_tasks
         SET status = 'cancelled', updated_at = ?1
         WHERE conversation_id = ?2 AND status IN ('pending', 'running', 'interrupted')",
        params![now, conversation_id],
    )?;

    let task_id = new_id();
    tx.execute(
        "INSERT INTO conversation_tasks
           (id, conversation_id, title, status, request_id, assistant_message_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, ?7)",
        params![
            task_id,
            conversation_id,
            title,
            request_id,
            assistant_message_id,
            now,
            now
        ],
    )
    .map_err(|e| map_constraint(e, "conversation", "duplicate task id"))?;

    for (idx, step_title) in validated_steps.iter().enumerate() {
        let step_id = new_id();
        let seq = (idx + 1) as i64;
        tx.execute(
            "INSERT INTO conversation_task_steps
               (id, task_id, seq, title, status, detail, tool_call_id, side_effect_committed, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'pending', NULL, NULL, 0, ?5)",
            params![step_id, task_id, seq, step_title, now],
        )?;
    }

    tx.commit()?;
    hydrate_task(conn, &task_id)
}

pub fn list_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Vec<ConversationTask>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM conversation_tasks
         WHERE conversation_id = ?1
         ORDER BY updated_at DESC, id DESC",
    )?;
    let ids: Vec<String> = stmt
        .query_map([conversation_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.into_iter().map(|id| hydrate_task(conn, &id)).collect()
}

pub fn get(conn: &Connection, task_id: &str) -> AppResult<ConversationTask> {
    hydrate_task(conn, task_id)
}

pub fn get_active_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Option<ConversationTask>> {
    let task_id: Option<String> = conn
        .query_row(
            "SELECT id FROM conversation_tasks
             WHERE conversation_id = ?1 AND status IN ('pending', 'running')
             ORDER BY updated_at DESC, id DESC
             LIMIT 1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    task_id.map(|id| hydrate_task(conn, &id)).transpose()
}

/// Applies a real tool lifecycle event to the conversation's active task checklist.
/// Idempotent for duplicate `(tool_call_id, status)` events.
#[allow(clippy::too_many_arguments)]
pub fn apply_tool_event(
    conn: &Connection,
    conversation_id: &str,
    request_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    status: ToolCallStatus,
    summary: &str,
    side_effect_committed: bool,
) -> AppResult<Option<ConversationTask>> {
    if tool_name == "task.plan" {
        return get_active_for_conversation(conn, conversation_id);
    }
    let Some(mut task) = get_active_for_conversation(conn, conversation_id)? else {
        return Ok(None);
    };

    let detail_opt = {
        let trimmed = summary.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_chars(trimmed, MAX_DETAIL_CHARS))
        }
    };

    let (target_status, target_detail) = match status {
        ToolCallStatus::Running => (TaskStepStatus::Running, detail_opt),
        ToolCallStatus::AwaitingApproval => (TaskStepStatus::Running, Some("等待授权".to_owned())),
        ToolCallStatus::Completed => (TaskStepStatus::Completed, detail_opt),
        ToolCallStatus::Failed => (TaskStepStatus::Failed, detail_opt),
        ToolCallStatus::Cancelled | ToolCallStatus::Rejected => {
            (TaskStepStatus::Cancelled, detail_opt)
        }
    };

    let matched_idx = task
        .steps
        .iter()
        .position(|s| s.tool_call_id.as_deref() == Some(tool_call_id));

    if let Some(idx) = matched_idx {
        let step = &task.steps[idx];
        let next_committed = step.side_effect_committed || side_effect_committed;
        if step.status == target_status && step.side_effect_committed == next_committed {
            // Strictly idempotent: duplicate status events do not mutate state.
            return Ok(Some(task));
        }
        let now = now_ms();
        let next_detail = target_detail.or_else(|| step.detail.clone());
        conn.execute(
            "UPDATE conversation_task_steps
             SET status = ?1, detail = ?2, side_effect_committed = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                target_status.as_str(),
                next_detail,
                if next_committed { 1i64 } else { 0i64 },
                now,
                step.id
            ],
        )?;
        task.steps[idx].status = target_status;
        task.steps[idx].detail = next_detail;
        task.steps[idx].side_effect_committed = next_committed;
        task.steps[idx].updated_at = now;
    } else {
        // Bind unmatched tool_call_id to the first running step, or the next pending step.
        let bind_idx = task
            .steps
            .iter()
            .position(|s| s.status == TaskStepStatus::Running && s.tool_call_id.is_none())
            .or_else(|| {
                task.steps
                    .iter()
                    .position(|s| s.status == TaskStepStatus::Pending)
            });
        let Some(idx) = bind_idx else {
            return Ok(Some(task));
        };
        let now = now_ms();
        let step_id = task.steps[idx].id.clone();
        let next_committed = task.steps[idx].side_effect_committed || side_effect_committed;
        conn.execute(
            "UPDATE conversation_task_steps
             SET status = ?1, detail = ?2, tool_call_id = ?3, side_effect_committed = ?4, updated_at = ?5
             WHERE id = ?6",
            params![
                target_status.as_str(),
                target_detail,
                tool_call_id,
                if next_committed { 1i64 } else { 0i64 },
                now,
                step_id
            ],
        )?;
        task.steps[idx].status = target_status;
        task.steps[idx].detail = target_detail;
        task.steps[idx].tool_call_id = Some(tool_call_id.to_owned());
        task.steps[idx].side_effect_committed = next_committed;
        task.steps[idx].updated_at = now;
    }

    let next_task_status = compute_aggregate_status(&task.steps);
    let now = now_ms();
    conn.execute(
        "UPDATE conversation_tasks
         SET status = ?1, request_id = ?2, updated_at = ?3
         WHERE id = ?4",
        params![next_task_status.as_str(), request_id, now, task.id],
    )?;
    Ok(Some(hydrate_task(conn, &task.id)?))
}

/// Finalizes an active task linked to `request_id` when the chat request ends.
/// Never marks unexecuted steps as completed.
pub fn mark_request_finished(
    conn: &Connection,
    conversation_id: &str,
    request_id: &str,
    cancelled: bool,
    failed: bool,
) -> AppResult<Option<ConversationTask>> {
    let task_id: Option<String> = conn
        .query_row(
            "SELECT id FROM conversation_tasks
             WHERE conversation_id = ?1
               AND request_id = ?2
               AND status IN ('pending', 'running')
             ORDER BY updated_at DESC, id DESC
             LIMIT 1",
            params![conversation_id, request_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(task_id) = task_id else {
        return Ok(None);
    };

    let task = hydrate_task(conn, &task_id)?;
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;

    let next_status = if cancelled {
        tx.execute(
            "UPDATE conversation_task_steps
             SET status = 'cancelled', updated_at = ?1
             WHERE task_id = ?2 AND status = 'running'",
            params![now, task_id],
        )?;
        TaskStepStatus::Cancelled
    } else if failed {
        tx.execute(
            "UPDATE conversation_task_steps
             SET status = 'failed', updated_at = ?1
             WHERE task_id = ?2 AND status = 'running'",
            params![now, task_id],
        )?;
        TaskStepStatus::Failed
    } else if task
        .steps
        .iter()
        .all(|s| s.status == TaskStepStatus::Completed)
    {
        TaskStepStatus::Completed
    } else {
        tx.execute(
            "UPDATE conversation_task_steps
             SET status = 'interrupted', updated_at = ?1
             WHERE task_id = ?2 AND status = 'running'",
            params![now, task_id],
        )?;
        TaskStepStatus::Interrupted
    };

    tx.execute(
        "UPDATE conversation_tasks
         SET status = ?1, updated_at = ?2
         WHERE id = ?3",
        params![next_status.as_str(), now, task_id],
    )?;
    tx.commit()?;
    Ok(Some(hydrate_task(conn, &task_id)?))
}

/// Startup recovery hook: marks any `running` tasks and steps as `interrupted`.
pub fn mark_running_interrupted_on_restart(conn: &Connection) -> AppResult<usize> {
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE conversation_task_steps
         SET status = 'interrupted', updated_at = ?1
         WHERE status = 'running'",
        params![now],
    )?;
    let updated = tx.execute(
        "UPDATE conversation_tasks
         SET status = 'interrupted', updated_at = ?1
         WHERE status = 'running'",
        params![now],
    )?;
    tx.commit()?;
    Ok(updated)
}

pub fn cancel_task(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    if task.status == TaskStepStatus::Completed {
        return Err(AppError::invalid("已完成的任务无法取消"));
    }
    if is_terminal_task_status(task.status) {
        return Ok(task);
    }
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE conversation_task_steps
         SET status = 'cancelled', updated_at = ?1
         WHERE task_id = ?2 AND status IN ('pending', 'running')",
        params![now, task_id],
    )?;
    tx.execute(
        "UPDATE conversation_tasks
         SET status = 'cancelled', updated_at = ?1
         WHERE id = ?2",
        params![now, task_id],
    )?;
    tx.commit()?;
    hydrate_task(conn, task_id)
}

/// Prepares a structured resume prompt for an interrupted/cancelled/failed task and resets
/// its status to `pending` so the user's subsequent `chat_send` re-enters normal tool authorization.
pub fn prepare_resume(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<TaskResumeContext> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    if task.status == TaskStepStatus::Completed {
        return Err(AppError::invalid("已完成的任务无需继续"));
    }
    if task.status == TaskStepStatus::Running {
        return Err(AppError::invalid("任务正在执行中，请勿重复继续"));
    }

    let completed: Vec<&TaskProgressStep> = task
        .steps
        .iter()
        .filter(|s| s.status == TaskStepStatus::Completed)
        .collect();
    let remaining: Vec<&TaskProgressStep> = task
        .steps
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                TaskStepStatus::Pending
                    | TaskStepStatus::Interrupted
                    | TaskStepStatus::Failed
                    | TaskStepStatus::Cancelled
            )
        })
        .collect();
    let committed_side_effects: Vec<&TaskProgressStep> = task
        .steps
        .iter()
        .filter(|s| s.side_effect_committed)
        .collect();

    let mut lines = Vec::new();
    lines.push(format!("请继续执行任务：「{}」", task.title));
    lines.push(String::new());

    if !completed.is_empty() {
        lines.push("已完成步骤（请勿重复执行）：".to_owned());
        for step in &completed {
            let suffix = if step.side_effect_committed {
                " [已产生外部副作用，严禁重复执行]"
            } else {
                ""
            };
            lines.push(format!("- [✓] {}. {}{}", step.seq, step.title, suffix));
        }
        lines.push(String::new());
    }

    if !committed_side_effects.is_empty() {
        let non_completed_committed: Vec<&&TaskProgressStep> = committed_side_effects
            .iter()
            .filter(|s| s.status != TaskStepStatus::Completed)
            .collect();
        if !non_completed_committed.is_empty() {
            lines.push("警告：以下步骤已记录副作用提交，请勿直接重试写操作：".to_owned());
            for step in non_completed_committed {
                lines.push(format!("- {}. {}", step.seq, step.title));
            }
            lines.push(String::new());
        }
    }

    if !remaining.is_empty() {
        lines.push("待继续步骤：".to_owned());
        for step in &remaining {
            lines.push(format!("- [ ] {}. {}", step.seq, step.title));
        }
        lines.push(String::new());
    }

    lines.push("后续需要调用工具时，仍按当前会话授权策略执行。".to_owned());
    let resume_prompt = lines.join("\n");

    let now = now_ms();
    conn.execute(
        "UPDATE conversation_tasks
         SET status = 'pending', request_id = NULL, updated_at = ?1
         WHERE id = ?2",
        params![now, task_id],
    )?;

    let updated = hydrate_task(conn, task_id)?;
    Ok(TaskResumeContext {
        task: updated,
        resume_prompt,
    })
}

pub fn dismiss_task(conn: &Connection, conversation_id: &str, task_id: &str) -> AppResult<()> {
    let n = conn.execute(
        "DELETE FROM conversation_tasks WHERE id = ?1 AND conversation_id = ?2",
        params![task_id, conversation_id],
    )?;
    expect_affected(n, "task", task_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::conversation;

    fn test_conn() -> Connection {
        let conn = crate::repo::test_conn();
        let has_table: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='conversation_tasks'",
                [],
                |r| r.get(0),
            )
            .optional()
            .expect("query sqlite_master");
        if has_table.is_none() {
            conn.execute_batch(include_str!(
                "../../migrations/0018_conversation_task_progress.sql"
            ))
            .expect("apply 0018 migration");
        }
        conn
    }

    fn steps(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn create_replace_and_research_guard() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Task test").unwrap();

        let first = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "重构导出模块",
            &steps(&["分析代码", "编写补丁", "运行测试"]),
        )
        .unwrap();
        assert_eq!(first.status, TaskStepStatus::Running);
        assert_eq!(first.completed_count, 0);
        assert_eq!(first.total_count, 3);
        assert!(first
            .steps
            .iter()
            .all(|s| s.status == TaskStepStatus::Pending));

        // Replacing cancels the previous active task.
        let second = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-2"),
            None,
            "生成报告",
            &steps(&["收集数据", "撰写摘要"]),
        )
        .unwrap();
        let reloaded_first = get(&conn, &first.id).unwrap();
        assert_eq!(reloaded_first.status, TaskStepStatus::Cancelled);
        assert_eq!(second.status, TaskStepStatus::Running);

        // Active research run blocks task.plan creation.
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, created_at, updated_at)
             VALUES (?1, ?2, 'research', 'searching', ?3, ?3)",
            params![new_id(), conv.id, now_ms()],
        )
        .unwrap();
        let err = create_or_replace_plan(&conn, &conv.id, None, None, "冲突任务", &steps(&["a"]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn cross_turn_tool_updates_and_idempotency() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Cross turn").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "创建页面",
            &steps(&["搜索资料", "生成 HTML"]),
        )
        .unwrap();

        // Awaiting approval sets running with 等待授权 detail.
        let t1 = apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-1",
            "web.search",
            ToolCallStatus::AwaitingApproval,
            "搜索",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(t1.steps[0].status, TaskStepStatus::Running);
        assert_eq!(t1.steps[0].detail.as_deref(), Some("等待授权"));
        assert_eq!(t1.steps[1].status, TaskStepStatus::Pending);

        // Completing call-1 marks only step 1 completed; task stays running.
        let t2 = apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-1",
            "web.search",
            ToolCallStatus::Completed,
            "找到 5 条来源",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(t2.steps[0].status, TaskStepStatus::Completed);
        assert_eq!(t2.steps[1].status, TaskStepStatus::Pending);
        assert_eq!(t2.completed_count, 1);
        assert_eq!(t2.status, TaskStepStatus::Running);

        // Duplicate completed event is strictly idempotent.
        let updated_before = t2.steps[0].updated_at;
        let t2_dup = apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-1",
            "web.search",
            ToolCallStatus::Completed,
            "重复事件",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(t2_dup.steps[0].updated_at, updated_before);
        assert_eq!(t2_dup.steps[0].detail.as_deref(), Some("找到 5 条来源"));

        // Second turn binds call-2 with side_effect_committed = true and completes task.
        let t3 = apply_tool_event(
            &conn,
            &conv.id,
            "req-2",
            "call-2",
            "artifact.create",
            ToolCallStatus::Completed,
            "已创建页面",
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(t3.id, task.id);
        assert_eq!(t3.status, TaskStepStatus::Completed);
        assert_eq!(t3.completed_count, 2);
        assert!(t3.steps[1].side_effect_committed);
    }

    #[test]
    fn restart_recovery_and_manual_resume_prompt() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Resume").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "发布方案",
            &steps(&["写入草稿", "校验格式"]),
        )
        .unwrap();

        apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-1",
            "artifact.create",
            ToolCallStatus::Completed,
            "草稿已写入",
            true,
        )
        .unwrap();
        apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-2",
            "code.run",
            ToolCallStatus::Running,
            "校验中",
            false,
        )
        .unwrap();

        let recovered = mark_running_interrupted_on_restart(&conn).unwrap();
        assert_eq!(recovered, 1);

        let interrupted = get(&conn, &task.id).unwrap();
        assert_eq!(interrupted.status, TaskStepStatus::Interrupted);
        assert_eq!(interrupted.steps[0].status, TaskStepStatus::Completed);
        assert_eq!(interrupted.steps[1].status, TaskStepStatus::Interrupted);

        let resumed = prepare_resume(&conn, &conv.id, &task.id).unwrap();
        assert_eq!(resumed.task.status, TaskStepStatus::Pending);
        assert!(resumed.task.request_id.is_none());
        assert!(resumed.resume_prompt.contains("已产生外部副作用"));
        assert!(resumed.resume_prompt.contains("写入草稿"));
        assert!(resumed.resume_prompt.contains("校验格式"));
    }

    #[test]
    fn cancel_dismiss_and_cascade_delete() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Cascade").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "清理",
            &steps(&["步骤 A", "步骤 B"]),
        )
        .unwrap();

        let cancelled = cancel_task(&conn, &conv.id, &task.id).unwrap();
        assert_eq!(cancelled.status, TaskStepStatus::Cancelled);
        assert!(cancelled
            .steps
            .iter()
            .all(|s| s.status == TaskStepStatus::Cancelled));

        dismiss_task(&conn, &conv.id, &task.id).unwrap();
        assert!(list_for_conversation(&conn, &conv.id).unwrap().is_empty());

        let task2 = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            None,
            "级联删除验证",
            &steps(&["唯一一步"]),
        )
        .unwrap();
        conversation::delete(&conn, &conv.id).unwrap();

        let remaining_tasks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_tasks WHERE id = ?1",
                [&task2.id],
                |r| r.get(0),
            )
            .unwrap();
        let remaining_steps: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_task_steps WHERE task_id = ?1",
                [&task2.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_tasks, 0);
        assert_eq!(remaining_steps, 0);
    }

    #[test]
    fn request_finished_marks_incomplete_task_interrupted() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Finish").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "部分完成",
            &steps(&["步骤 1", "步骤 2"]),
        )
        .unwrap();

        apply_tool_event(
            &conn,
            &conv.id,
            "req-1",
            "call-1",
            "web.search",
            ToolCallStatus::Completed,
            "ok",
            false,
        )
        .unwrap();

        let finished = mark_request_finished(&conn, &conv.id, "req-1", false, false)
            .unwrap()
            .unwrap();
        assert_eq!(finished.id, task.id);
        assert_eq!(finished.status, TaskStepStatus::Interrupted);
        assert_eq!(finished.steps[0].status, TaskStepStatus::Completed);
        assert_eq!(finished.steps[1].status, TaskStepStatus::Pending);
    }
}
