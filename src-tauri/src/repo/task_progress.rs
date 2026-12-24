//! `conversation_tasks` and `conversation_task_steps` repositories.
//!
//! Tracks lightweight multi-step task checklists per conversation. Kept strictly
//! separate from staged `research_runs`: creating a task plan is rejected while
//! a research run is active in the same conversation.

use super::{expect_affected, map_constraint, new_id, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, ConversationTask, TaskProgressStep, TaskResumeContext, TaskStepStatus,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepStatusUpdate {
    pub seq: u32,
    pub status: TaskStepStatus,
    pub detail: Option<String>,
    pub side_effect_committed: Option<bool>,
}

pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_STEP_CHARS: usize = 120;
pub const MAX_STEPS: usize = 12;
pub const MAX_DETAIL_CHARS: usize = 400;

const TASK_COLS: &str =
    "id, conversation_id, title, status, request_id, assistant_message_id, created_at, updated_at";
const STEP_COLS: &str =
    "id, seq, title, status, detail, tool_call_id, side_effect_committed, revision, checkpoint, attempt, output_version_id, updated_at";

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
    let rev_raw: i64 = row.get(7)?;
    let attempt_raw: i64 = row.get(9)?;
    Ok(TaskProgressStep {
        id: row.get(0)?,
        seq: u32::try_from(seq_raw).unwrap_or(1),
        title: row.get(2)?,
        status: text_enum_col(row, 3)?,
        detail: row.get(4)?,
        tool_call_id: row.get(5)?,
        side_effect_committed: committed_raw != 0,
        revision: u32::try_from(rev_raw).unwrap_or(1),
        checkpoint: row.get(8)?,
        attempt: u32::try_from(attempt_raw).unwrap_or(0),
        output_version_id: row.get(10)?,
        updated_at: row.get(11)?,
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
    // D03: Only a step that is actually executing may promote the aggregate task to `running`.
    // Previously, Completed + Cancelled (skipped optional) + Pending aggregated to Running,
    // which then caused prepare_resume to reject the task as "still executing".
    if steps.iter().any(|s| s.status == TaskStepStatus::Running) {
        return TaskStepStatus::Running;
    }
    if steps
        .iter()
        .any(|s| s.status == TaskStepStatus::Interrupted)
    {
        return TaskStepStatus::Interrupted;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Pending) {
        return TaskStepStatus::Pending;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Failed) {
        return TaskStepStatus::Failed;
    }
    if steps.iter().any(|s| s.status == TaskStepStatus::Completed) {
        return TaskStepStatus::Completed;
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
    active_step: Option<u32>,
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
    if let Some(active) = active_step {
        if active == 0 || (active as usize) > step_titles.len() {
            return Err(AppError::invalid(format!(
                "activeStep must be between 1 and {}",
                step_titles.len()
            )));
        }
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
        let initial_status = if active_step == Some((idx + 1) as u32) {
            TaskStepStatus::Running.as_str()
        } else {
            TaskStepStatus::Pending.as_str()
        };
        tx.execute(
            "INSERT INTO conversation_task_steps
               (id, task_id, seq, title, status, detail, tool_call_id, side_effect_committed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, 0, ?6)",
            params![step_id, task_id, seq, step_title, initial_status, now],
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

fn find_updatable_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<ConversationTask> {
    let latest_id: Option<String> = conn
        .query_row(
            "SELECT id FROM conversation_tasks
             WHERE conversation_id = ?1
             ORDER BY updated_at DESC, id DESC
             LIMIT 1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(task_id) = latest_id else {
        return Err(AppError::invalid(
            "当前会话没有任务清单，请先调用 task.plan 创建任务计划",
        ));
    };
    let task = hydrate_task(conn, &task_id)?;
    if matches!(
        task.status,
        TaskStepStatus::Completed | TaskStepStatus::Cancelled
    ) {
        return Err(AppError::invalid(
            "当前会话没有进行中的任务清单，请先调用 task.plan 创建新的任务计划",
        ));
    }
    Ok(task)
}

/// Explicitly updates one or more steps on a conversation task as requested by the Agent.
/// `side_effect_committed` is monotonic (once `true`, never cleared back to `false`).
pub fn update_steps(
    conn: &Connection,
    conversation_id: &str,
    request_id: Option<&str>,
    task_id: Option<&str>,
    updates: &[StepStatusUpdate],
) -> AppResult<ConversationTask> {
    if updates.is_empty() || updates.len() > MAX_STEPS {
        return Err(AppError::invalid(format!(
            "updates must contain between 1 and {MAX_STEPS} items"
        )));
    }
    let mut seen_seqs = HashSet::with_capacity(updates.len());
    for update in updates {
        if !seen_seqs.insert(update.seq) {
            return Err(AppError::invalid(format!(
                "duplicate step seq {} in updates",
                update.seq
            )));
        }
        if update.status == TaskStepStatus::Interrupted {
            return Err(AppError::invalid(
                "interrupted status is managed by the system and cannot be set directly",
            ));
        }
    }

    let mut task = match task_id {
        Some(id) => {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(AppError::invalid("taskId must not be empty"));
            }
            let hydrated = hydrate_task(conn, trimmed)?;
            if hydrated.conversation_id != conversation_id {
                return Err(AppError::not_found(format!("task {trimmed} not found")));
            }
            if matches!(
                hydrated.status,
                TaskStepStatus::Completed | TaskStepStatus::Cancelled
            ) {
                return Err(AppError::invalid(
                    "该任务已结束，无法继续更新；如需新计划请调用 task.plan",
                ));
            }
            hydrated
        }
        None => find_updatable_for_conversation(conn, conversation_id)?,
    };

    for update in updates {
        if update.seq == 0 || update.seq > task.total_count {
            return Err(AppError::invalid(format!(
                "step seq {} out of range (1..={})",
                update.seq, task.total_count
            )));
        }
    }

    let now = now_ms();
    let tx = conn.unchecked_transaction()?;

    for update in updates {
        let Some(step) = task.steps.iter_mut().find(|s| s.seq == update.seq) else {
            return Err(AppError::invalid(format!(
                "step seq {} not found in task",
                update.seq
            )));
        };
        if step.side_effect_committed
            && (matches!(update.status, TaskStepStatus::Running | TaskStepStatus::Pending)
                || (update.side_effect_committed == Some(true)
                    && step.status == TaskStepStatus::Completed))
        {
            return Err(AppError::invalid(format!(
                "步骤 {}「{}」已提交不可逆副作用，严禁重放",
                step.seq, step.title
            )));
        }
        let next_detail = match update.detail.as_deref() {
            None => step.detail.clone(),
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(truncate_chars(trimmed, MAX_DETAIL_CHARS))
                }
            }
        };
        let next_committed = step.side_effect_committed || update.side_effect_committed.unwrap_or(false);
        tx.execute(
            "UPDATE conversation_task_steps
             SET status = ?1, detail = ?2, side_effect_committed = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                update.status.as_str(),
                next_detail,
                if next_committed { 1i64 } else { 0i64 },
                now,
                step.id
            ],
        )?;
        step.status = update.status;
        step.detail = next_detail;
        step.side_effect_committed = next_committed;
        step.updated_at = now;
    }

    let next_task_status = compute_aggregate_status(&task.steps);
    let next_request_id = request_id.or(task.request_id.as_deref());
    tx.execute(
        "UPDATE conversation_tasks
         SET status = ?1, request_id = ?2, updated_at = ?3
         WHERE id = ?4",
        params![next_task_status.as_str(), next_request_id, now, task.id],
    )?;
    tx.commit()?;
    hydrate_task(conn, &task.id)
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

    let has_unfinished_steps = task.steps.iter().any(|s| {
        matches!(
            s.status,
            TaskStepStatus::Pending | TaskStepStatus::Running | TaskStepStatus::Interrupted
        )
    });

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
    } else if !has_unfinished_steps {
        compute_aggregate_status(&task.steps)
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
    // D03: Reject resume only when a step is genuinely executing. A legacy/inconsistent
    // `running` task row with no running step (for example after skipping an optional step)
    // is recoverable instead of being permanently stuck behind "任务正在执行中".
    let has_running_step = task
        .steps
        .iter()
        .any(|s| s.status == TaskStepStatus::Running);
    if task.status == TaskStepStatus::Running && has_running_step {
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
            let mut extras = Vec::new();
            if let Some(d) = step.detail.as_deref().filter(|s| !s.trim().is_empty()) {
                extras.push(format!("补充要求: {d}"));
            }
            if let Some(cp) = step.checkpoint.as_deref().filter(|s| !s.trim().is_empty()) {
                extras.push(format!("检查点: {cp}"));
            }
            if let Some(ov) = step.output_version_id.as_deref().filter(|s| !s.trim().is_empty()) {
                extras.push(format!("已存中间产物版本: {ov}"));
            }
            let suffix = if extras.is_empty() {
                String::new()
            } else {
                format!(" ({})", extras.join("；"))
            };
            lines.push(format!("- [ ] {}. {}{}", step.seq, step.title, suffix));
        }
        lines.push(String::new());
    }

    let skipped: Vec<&TaskProgressStep> = task
        .steps
        .iter()
        .filter(|s| s.status == TaskStepStatus::Cancelled)
        .collect();
    if !skipped.is_empty() {
        lines.push("已跳过步骤（请勿执行）：".to_owned());
        for step in &skipped {
            lines.push(format!("- [-] {}. {}", step.seq, step.title));
        }
        lines.push(String::new());
    }

    lines.push(format!(
        "当前任务清单已保留（任务 ID：{}），继续推进时请直接调用 task.update 按步骤编号更新状态，无需重新调用 task.plan 覆盖已有进度。",
        task.id
    ));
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

/// Returns `true` when the conversation currently has an actively executing `research_runs` row.
pub fn has_running_research_run(conn: &Connection, conversation_id: &str) -> AppResult<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM research_runs
             WHERE conversation_id = ?1
               AND stage IN ('searching', 'synthesizing', 'generating')
             LIMIT 1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

pub fn dismiss_task(conn: &Connection, conversation_id: &str, task_id: &str) -> AppResult<()> {
    let n = conn.execute(
        "DELETE FROM conversation_tasks WHERE id = ?1 AND conversation_id = ?2",
        params![task_id, conversation_id],
    )?;
    expect_affected(n, "task", task_id)
}

/// Removes task checklists bound to any truncated assistant message in `conversation_id`.
/// `conversation_task_steps` cascade-deletes automatically.
pub fn delete_for_assistant_messages(
    conn: &Connection,
    conversation_id: &str,
    assistant_message_ids: &[String],
) -> AppResult<usize> {
    if assistant_message_ids.is_empty() {
        return Ok(0);
    }
    let mut total = 0usize;
    for chunk in assistant_message_ids.chunks(super::asset::SQL_IN_CHUNK_SIZE) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "DELETE FROM conversation_tasks
             WHERE conversation_id = ?
               AND assistant_message_id IN ({placeholders})"
        );
        let mut values: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        values.push(&conversation_id);
        for id in chunk {
            values.push(id);
        }
        total += conn.execute(&sql, values.as_slice())?;
    }
    Ok(total)
}

/// D03: Pauses a running task, optionally persists a real openable intermediate Markdown artifact
/// when a checkpoint note is provided without an explicit `output_version_id`, and saves checkpoint state.
pub fn pause_task_with_intermediate_artifact(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    task_id: &str,
    checkpoint: Option<&str>,
    output_version_id: Option<&str>,
) -> AppResult<ConversationTask> {
    // Validate task ownership BEFORE creating any intermediate artifact or mutating state.
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let mut created_artifact: Option<(String, String)> = None;
    let resolved_output_version = if output_version_id.is_some() {
        output_version_id.map(str::to_owned)
    } else if let Some(cp) = checkpoint.map(str::trim).filter(|s| !s.is_empty()) {
        let mut md = format!("# 任务中间产物 · {}\n\n检查点：{}\n\n", task.title, cp);
        for s in &task.steps {
            md.push_str(&format!("- [{}] {}. {}\n", s.status.as_str(), s.seq, s.title));
        }
        let doc = super::artifact::create(
            conn,
            data_dir,
            conversation_id,
            crate::contract::ArtifactType::Markdown,
            &format!("{} · 中间产物", task.title),
            &md,
            None,
            "user",
            None,
            None,
            None,
            None,
        )?;
        created_artifact = Some((doc.id.clone(), doc.version_id.clone()));
        Some(doc.version_id)
    } else {
        None
    };
    let pause_result = pause_task(
        conn,
        conversation_id,
        task_id,
        checkpoint,
        resolved_output_version.as_deref(),
    );
    match pause_result {
        Ok(done) => Ok(done),
        Err(err) => {
            // Compensate if the pause transaction fails after the intermediate artifact was
            // created, so the artifact and task state never diverge.
            if let Some((artifact_id, version_id)) = created_artifact {
                let _ = conn.execute(
                    "DELETE FROM artifact_version_sources WHERE artifact_id = ?1",
                    [&artifact_id],
                );
                let _ = conn.execute(
                    "DELETE FROM artifact_versions WHERE artifact_id = ?1",
                    [&artifact_id],
                );
                let _ = conn.execute("DELETE FROM artifacts WHERE id = ?1", [&artifact_id]);
                let _ = std::fs::remove_file(
                    data_dir.join("artifacts").join(format!("{version_id}.txt")),
                );
            }
            Err(err)
        }
    }
}

/// D03: Builds a structured runtime directive injected into `runtime.rs` so the real agent loop
/// honors paused checkpoints, edited/supplemented steps, skipped steps, and anti-replay constraints.
pub fn build_active_task_runtime_directive(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Option<String>> {
    let tasks = list_for_conversation(conn, conversation_id)?;
    let Some(task) = tasks.into_iter().find(|t| {
        !matches!(t.status, TaskStepStatus::Completed | TaskStepStatus::Cancelled)
    }) else {
        return Ok(None);
    };
    let mut lines = vec![format!(
        "[活动任务控制指令 taskId={} title=\"{}\" status={}]",
        task.id,
        task.title,
        task.status.as_str()
    )];
    for step in &task.steps {
        let guard = if step.side_effect_committed {
            " [已提交副作用-严禁重放]"
        } else if step.status == TaskStepStatus::Cancelled {
            " [已跳过-禁止执行]"
        } else {
            ""
        };
        let detail = step
            .detail
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|d| format!(" | 补充: {d}"))
            .unwrap_or_default();
        let cp = step
            .checkpoint
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|c| format!(" | 检查点: {c}"))
            .unwrap_or_default();
        let out = step
            .output_version_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|v| format!(" | 中间产物版本: {v}"))
            .unwrap_or_default();
        lines.push(format!(
            "- {}. [{} r{} attempt={}] {}{}{}{}{}",
            step.seq,
            step.status.as_str(),
            step.revision,
            step.attempt,
            step.title,
            guard,
            detail,
            cp,
            out
        ));
    }
    Ok(Some(lines.join("\n")))
}

/// D03: Pauses a running task and saves an optional checkpoint / intermediate output version.
pub fn pause_task(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
    checkpoint: Option<&str>,
    output_version_id: Option<&str>,
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let tx = conn.unchecked_transaction()?;
    pause_task_in_tx(&tx, conversation_id, task_id, checkpoint, output_version_id)?;
    tx.commit()?;
    hydrate_task(conn, task_id)
}

/// Transactional pause body shared by `pause_task` and `pause_task_with_intermediate_artifact`.
/// Caller must already have validated task ownership and opened a transaction.
pub(crate) fn pause_task_in_tx(
    tx: &Connection,
    conversation_id: &str,
    task_id: &str,
    checkpoint: Option<&str>,
    output_version_id: Option<&str>,
) -> AppResult<()> {
    let task = hydrate_task(tx, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let now = now_ms();
    let updated_running = tx.execute(
        "UPDATE conversation_task_steps
         SET status = 'interrupted',
             checkpoint = COALESCE(?1, checkpoint),
             output_version_id = COALESCE(?2, output_version_id),
             updated_at = ?3
         WHERE task_id = ?4 AND status = 'running'",
        params![checkpoint, output_version_id, now, task_id],
    )?;
    if updated_running == 0 && (checkpoint.is_some() || output_version_id.is_some()) {
        // Paused between steps: preserve checkpoint / intermediate artifact on the next incomplete step.
        let next_step_id: Option<String> = tx
            .query_row(
                "SELECT id FROM conversation_task_steps
                 WHERE task_id = ?1 AND status NOT IN ('completed', 'cancelled')
                 ORDER BY seq ASC LIMIT 1",
                params![task_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(step_id) = next_step_id {
            tx.execute(
                "UPDATE conversation_task_steps
                 SET checkpoint = COALESCE(?1, checkpoint),
                     output_version_id = COALESCE(?2, output_version_id),
                     updated_at = ?3
                 WHERE id = ?4",
                params![checkpoint, output_version_id, now, step_id],
            )?;
        }
    }
    tx.execute(
        "UPDATE conversation_tasks SET status = 'interrupted', updated_at = ?1 WHERE id = ?2",
        params![now, task_id],
    )?;
    Ok(())
}

/// D03: Resumes a paused/interrupted task without replaying steps whose side effects were committed.
pub fn resume_task(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;
    if let Some(next_step) = task.steps.iter().find(|s| {
        matches!(s.status, TaskStepStatus::Interrupted | TaskStepStatus::Pending)
            && !s.side_effect_committed
    }) {
        tx.execute(
            "UPDATE conversation_task_steps SET status = 'running', attempt = attempt + 1, updated_at = ?1 WHERE id = ?2",
            params![now, next_step.id],
        )?;
        tx.execute(
            "UPDATE conversation_tasks SET status = 'running', updated_at = ?1 WHERE id = ?2",
            params![now, task_id],
        )?;
    }
    tx.commit()?;
    hydrate_task(conn, task_id)
}

/// D03: Skips an optional step (marks it cancelled) while leaving completed steps intact.
pub fn skip_step(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
    step_id: &str,
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let step = task
        .steps
        .iter()
        .find(|s| s.id == step_id)
        .ok_or_else(|| AppError::not_found(format!("step {step_id} not found")))?;
    if step.status == TaskStepStatus::Completed {
        return Err(AppError::invalid("已完成的步骤不能跳过"));
    }
    let now = now_ms();
    conn.execute(
        "UPDATE conversation_task_steps SET status = 'cancelled', detail = COALESCE(detail, '已由用户跳过'), updated_at = ?1 WHERE id = ?2",
        params![now, step_id],
    )?;
    let updated = hydrate_task(conn, task_id)?;
    let agg = compute_aggregate_status(&updated.steps);
    conn.execute(
        "UPDATE conversation_tasks SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![agg.as_str(), now, task_id],
    )?;
    hydrate_task(conn, task_id)
}

/// D03: Retries a failed/interrupted step while refusing to replay committed side effects.
pub fn retry_step(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
    step_id: &str,
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let step = task
        .steps
        .iter()
        .find(|s| s.id == step_id)
        .ok_or_else(|| AppError::not_found(format!("step {step_id} not found")))?;
    if step.side_effect_committed {
        return Err(AppError::invalid("该步骤已产生不可逆副作用，严禁重复执行"));
    }
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE conversation_task_steps
         SET status = 'interrupted', attempt = attempt + 1, updated_at = ?1
         WHERE id = ?2",
        params![now, step_id],
    )?;
    tx.execute(
        "UPDATE conversation_tasks SET status = 'interrupted', updated_at = ?1 WHERE id = ?2",
        params![now, task_id],
    )?;
    tx.commit()?;
    hydrate_task(conn, task_id)
}

/// D03: Edits upcoming step titles and bumps step revision, invalidating downstream pending steps.
pub fn edit_steps_titles(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
    edits: &[(String, String)],
) -> AppResult<ConversationTask> {
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;
    let mut min_edited_seq: Option<u32> = None;
    for (step_id, new_title) in edits {
        let title = validate_label(new_title, "stepTitle", MAX_STEP_CHARS)?;
        let Some(step) = task.steps.iter().find(|s| s.id == *step_id) else {
            return Err(AppError::not_found(format!("step {step_id} not found")));
        };
        if step.side_effect_committed {
            return Err(AppError::invalid("已提交副作用的步骤不可编辑重放"));
        }
        min_edited_seq = Some(min_edited_seq.map_or(step.seq, |m| m.min(step.seq)));
        tx.execute(
            "UPDATE conversation_task_steps SET title = ?1, revision = revision + 1, status = 'pending', updated_at = ?2 WHERE id = ?3",
            params![title, now, step_id],
        )?;
    }
    if let Some(seq_cut) = min_edited_seq {
        tx.execute(
            "UPDATE conversation_task_steps
             SET status = 'pending', revision = revision + 1, updated_at = ?1
             WHERE task_id = ?2 AND seq > ?3 AND side_effect_committed = 0",
            params![now, task_id, seq_cut as i64],
        )?;
    }
    tx.commit()?;
    hydrate_task(conn, task_id)
}

/// D03: Appends a user supplement instruction affecting subsequent pending steps without replaying committed work.
pub fn supplement_task(
    conn: &Connection,
    conversation_id: &str,
    task_id: &str,
    note: &str,
) -> AppResult<ConversationTask> {
    let clean = validate_label(note, "supplement", MAX_DETAIL_CHARS)?;
    let task = hydrate_task(conn, task_id)?;
    if task.conversation_id != conversation_id {
        return Err(AppError::not_found(format!("task {task_id} not found")));
    }
    let now = now_ms();
    conn.execute(
        "UPDATE conversation_task_steps
         SET detail = CASE WHEN detail IS NULL OR detail = '' THEN ?1 ELSE detail || ' | ' || ?1 END,
             revision = revision + 1,
             updated_at = ?2
         WHERE task_id = ?3 AND status IN ('pending', 'interrupted') AND side_effect_committed = 0",
        params![clean, now, task_id],
    )?;
    hydrate_task(conn, task_id)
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
    fn create_replace_active_step_and_research_guard() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Task test").unwrap();

        let first = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "重构导出模块",
            &steps(&["分析代码", "编写补丁", "运行测试"]),
            None,
        )
        .unwrap();
        assert_eq!(first.status, TaskStepStatus::Running);
        assert_eq!(first.completed_count, 0);
        assert_eq!(first.total_count, 3);
        assert!(first
            .steps
            .iter()
            .all(|s| s.status == TaskStepStatus::Pending));

        // Replacing cancels the previous active task and can mark activeStep running.
        let second = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-2"),
            None,
            "生成报告",
            &steps(&["收集数据", "撰写摘要"]),
            Some(1),
        )
        .unwrap();
        let reloaded_first = get(&conn, &first.id).unwrap();
        assert_eq!(reloaded_first.status, TaskStepStatus::Cancelled);
        assert_eq!(second.status, TaskStepStatus::Running);
        assert_eq!(second.steps[0].status, TaskStepStatus::Running);
        assert_eq!(second.steps[1].status, TaskStepStatus::Pending);

        // Out-of-range activeStep is rejected.
        let range_err = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            None,
            "越界",
            &steps(&["一步"]),
            Some(2),
        )
        .unwrap_err();
        assert_eq!(range_err.kind, ErrorKind::Invalid);

        // Active research run blocks task.plan creation.
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, created_at, updated_at)
             VALUES (?1, ?2, 'research', 'searching', ?3, ?3)",
            params![new_id(), conv.id, now_ms()],
        )
        .unwrap();
        let err = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            None,
            "冲突任务",
            &steps(&["a"]),
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn explicit_batch_updates_detail_and_monotonic_side_effect() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Explicit updates").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "创建页面",
            &steps(&["搜索资料", "生成 HTML", "整理交付"]),
            Some(1),
        )
        .unwrap();

        // Batch update: complete step 1 with detail, start step 2.
        let t1 = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[
                StepStatusUpdate {
                    seq: 1,
                    status: TaskStepStatus::Completed,
                    detail: Some("找到 5 条来源".into()),
                    side_effect_committed: None,
                },
                StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Running,
                    detail: Some("调用 artifact.create 中".into()),
                    side_effect_committed: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(t1.status, TaskStepStatus::Running);
        assert_eq!(t1.completed_count, 1);
        assert_eq!(t1.steps[0].status, TaskStepStatus::Completed);
        assert_eq!(t1.steps[0].detail.as_deref(), Some("找到 5 条来源"));
        assert_eq!(t1.steps[1].status, TaskStepStatus::Running);
        assert_eq!(t1.steps[1].detail.as_deref(), Some("调用 artifact.create 中"));
        assert_eq!(t1.steps[2].status, TaskStepStatus::Pending);

        // Omitting detail preserves existing detail; side_effect_committed is monotonic.
        let t2 = update_steps(
            &conn,
            &conv.id,
            Some("req-2"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 2,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: Some(true),
            }],
        )
        .unwrap();
        assert_eq!(t2.steps[1].detail.as_deref(), Some("调用 artifact.create 中"));
        assert!(t2.steps[1].side_effect_committed);

        // Clearing detail via empty string works; passing false never clears side_effect_committed.
        let t3 = update_steps(
            &conn,
            &conv.id,
            Some("req-2"),
            None,
            &[
                StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Completed,
                    detail: Some("   ".into()),
                    side_effect_committed: Some(false),
                },
                StepStatusUpdate {
                    seq: 3,
                    status: TaskStepStatus::Cancelled,
                    detail: Some("无需额外说明".into()),
                    side_effect_committed: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(t3.steps[1].detail, None);
        assert!(t3.steps[1].side_effect_committed);
        // Completed + Cancelled (skipped) settles the task as Completed.
        assert_eq!(t3.status, TaskStepStatus::Completed);
        assert_eq!(t3.completed_count, 2);

        // Completed task rejects further updates without a new task.plan.
        let err = update_steps(
            &conn,
            &conv.id,
            Some("req-3"),
            None,
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Running,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn failed_step_with_active_fallback_stays_running_and_validations_hold() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Fallback").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "获取数据并绘图",
            &steps(&["静态抓取网页", "浏览器回退抓取", "生成图表"]),
            Some(1),
        )
        .unwrap();

        // Step 1 fails while step 2 starts as fallback -> overall task remains Running.
        let t1 = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[
                StepStatusUpdate {
                    seq: 1,
                    status: TaskStepStatus::Failed,
                    detail: Some("页面需要 JS 渲染".into()),
                    side_effect_committed: None,
                },
                StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Running,
                    detail: None,
                    side_effect_committed: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(t1.status, TaskStepStatus::Running);
        assert_eq!(t1.steps[0].status, TaskStepStatus::Failed);
        assert_eq!(t1.steps[1].status, TaskStepStatus::Running);

        // Duplicate seq, out-of-range seq, and interrupted status are rejected.
        assert_eq!(
            update_steps(
                &conn,
                &conv.id,
                Some("req-1"),
                None,
                &[
                    StepStatusUpdate {
                        seq: 2,
                        status: TaskStepStatus::Completed,
                        detail: None,
                        side_effect_committed: None,
                    },
                    StepStatusUpdate {
                        seq: 2,
                        status: TaskStepStatus::Failed,
                        detail: None,
                        side_effect_committed: None,
                    },
                ],
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update_steps(
                &conn,
                &conv.id,
                Some("req-1"),
                None,
                &[StepStatusUpdate {
                    seq: 4,
                    status: TaskStepStatus::Completed,
                    detail: None,
                    side_effect_committed: None,
                }],
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update_steps(
                &conn,
                &conv.id,
                Some("req-1"),
                None,
                &[StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Interrupted,
                    detail: None,
                    side_effect_committed: None,
                }],
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        // Once all remaining steps finish, an unresolved failed step settles the task to Failed.
        let t2 = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            Some(&task.id),
            &[
                StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Completed,
                    detail: None,
                    side_effect_committed: None,
                },
                StepStatusUpdate {
                    seq: 3,
                    status: TaskStepStatus::Completed,
                    detail: None,
                    side_effect_committed: Some(true),
                },
            ],
        )
        .unwrap();
        assert_eq!(t2.status, TaskStepStatus::Failed);

        // Agent can still repair a failed step on a failed task (e.g., mark step 1 cancelled/superseded).
        let t3 = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Cancelled,
                detail: Some("已由步骤 2 替代".into()),
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_eq!(t3.status, TaskStepStatus::Completed);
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
            None,
        )
        .unwrap();

        update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[
                StepStatusUpdate {
                    seq: 1,
                    status: TaskStepStatus::Completed,
                    detail: Some("草稿已写入".into()),
                    side_effect_committed: Some(true),
                },
                StepStatusUpdate {
                    seq: 2,
                    status: TaskStepStatus::Running,
                    detail: Some("校验中".into()),
                    side_effect_committed: None,
                },
            ],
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
        assert!(resumed.resume_prompt.contains("task.update"));
        assert!(resumed.resume_prompt.contains(&task.id));

        // Agent can resume with task.update directly on the preserved pending task.
        let continued = update_steps(
            &conn,
            &conv.id,
            Some("req-2"),
            None,
            &[StepStatusUpdate {
                seq: 2,
                status: TaskStepStatus::Completed,
                detail: Some("校验通过".into()),
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_eq!(continued.id, task.id);
        assert_eq!(continued.status, TaskStepStatus::Completed);
        assert_eq!(continued.request_id.as_deref(), Some("req-2"));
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
            None,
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
            None,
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
            None,
        )
        .unwrap();

        update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: Some("ok".into()),
                side_effect_committed: None,
            }],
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

    fn status_steps(statuses: &[TaskStepStatus]) -> Vec<TaskProgressStep> {
        statuses
            .iter()
            .enumerate()
            .map(|(i, status)| TaskProgressStep {
                id: format!("s{i}"),
                seq: (i + 1) as u32,
                title: "t".into(),
                status: *status,
                detail: None,
                tool_call_id: None,
                side_effect_committed: false,
                revision: 1,
                checkpoint: None,
                attempt: 0,
                output_version_id: None,
                updated_at: 0,
            })
            .collect()
    }

    #[test]
    fn validation_status_aggregation_and_missing_task_paths() {
        use crate::contract::{ErrorKind, TaskStepStatus as S};

        let conn = test_conn();
        assert_eq!(compute_aggregate_status(&[]), S::Pending);
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Pending, S::Pending])),
            S::Pending
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Pending, S::Completed])),
            S::Pending
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Running, S::Pending])),
            S::Running
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Interrupted, S::Completed])),
            S::Interrupted
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Failed, S::Completed])),
            S::Failed
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Completed, S::Completed])),
            S::Completed
        );
        assert_eq!(
            compute_aggregate_status(&status_steps(&[S::Cancelled, S::Cancelled])),
            S::Cancelled
        );

        let conv = conversation::create(&conn, "Validation").unwrap();
        let other = conversation::create(&conn, "Other").unwrap();

        // Label validation for plan title and step titles.
        assert_eq!(
            create_or_replace_plan(&conn, &conv.id, None, None, "   ", &steps(&["a"]), None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            create_or_replace_plan(
                &conn,
                &conv.id,
                None,
                None,
                &"t".repeat(MAX_TITLE_CHARS + 1),
                &steps(&["a"]),
                None
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            create_or_replace_plan(&conn, &conv.id, None, None, "plan", &[], None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let too_many: Vec<String> = (0..=MAX_STEPS).map(|i| format!("step {i}")).collect();
        assert_eq!(
            create_or_replace_plan(&conn, &conv.id, None, None, "plan", &too_many, None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            create_or_replace_plan(&conn, &conv.id, None, None, "plan", &steps(&["   "]), None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            create_or_replace_plan(
                &conn,
                &conv.id,
                None,
                None,
                "plan",
                &[("s").repeat(MAX_STEP_CHARS + 1)],
                None
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        // FK failure maps to NotFound for a missing conversation.
        assert_eq!(
            create_or_replace_plan(&conn, "missing-conv", None, None, "plan", &steps(&["a"]), None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            get(&conn, "missing-task").unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Active task lookup: None before creation, Some while active, None once cancelled.
        let conv_active = conversation::create(&conn, "Active lookup").unwrap();
        assert_eq!(
            get_active_for_conversation(&conn, &conv_active.id)
                .unwrap()
                .map(|t| t.id),
            None
        );
        let active = create_or_replace_plan(
            &conn,
            &conv_active.id,
            Some("req"),
            None,
            "Active fallback",
            &steps(&["一", "二"]),
            Some(1),
        )
        .unwrap();
        let found = get_active_for_conversation(&conn, &conv_active.id)
            .unwrap()
            .unwrap();
        assert_eq!(found.id, active.id);
        cancel_task(&conn, &conv_active.id, &active.id).unwrap();
        assert!(get_active_for_conversation(&conn, &conv_active.id)
            .unwrap()
            .is_none());

        // update_steps input validation.
        let empty_conv = conversation::create(&conn, "No task").unwrap();
        assert_eq!(
            update_steps(&conn, &empty_conv.id, None, None, &[])
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let too_many_updates = vec![
            StepStatusUpdate {
                seq: 1,
                status: S::Pending,
                detail: None,
                side_effect_committed: None,
            };
            MAX_STEPS + 1
        ];
        assert_eq!(
            update_steps(&conn, &empty_conv.id, None, None, &too_many_updates)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update_steps(
                &conn,
                &empty_conv.id,
                None,
                Some("   "),
                &[StepStatusUpdate {
                    seq: 1,
                    status: S::Pending,
                    detail: None,
                    side_effect_committed: None,
                }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update_steps(
                &conn,
                &empty_conv.id,
                None,
                None,
                &[StepStatusUpdate {
                    seq: 1,
                    status: S::Pending,
                    detail: None,
                    side_effect_committed: None,
                }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            update_steps(
                &conn,
                &empty_conv.id,
                None,
                Some("missing"),
                &[StepStatusUpdate {
                    seq: 1,
                    status: S::Pending,
                    detail: None,
                    side_effect_committed: None,
                }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req"),
            None,
            "三步骤",
            &steps(&["step1", "step2", "step3"]),
            None,
        )
        .unwrap();
        // Task id belonging to another conversation is NotFound.
        assert_eq!(
            update_steps(
                &conn,
                &other.id,
                None,
                Some(&task.id),
                &[StepStatusUpdate {
                    seq: 1,
                    status: S::Running,
                    detail: None,
                    side_effect_committed: None,
                }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // Detail longer than MAX_DETAIL_CHARS is truncated.
        let long_detail = "d".repeat(MAX_DETAIL_CHARS + 25);
        let updated = update_steps(
            &conn,
            &conv.id,
            None,
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: S::Running,
                detail: Some(long_detail),
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_eq!(
            updated.steps[0].detail.as_deref().unwrap().chars().count(),
            MAX_DETAIL_CHARS
        );

        // Removing a step row creates a gap; updating the missing in-range seq is rejected.
        conn.execute(
            "DELETE FROM conversation_task_steps WHERE task_id = ?1 AND seq = 2",
            [&task.id],
        )
        .unwrap();
        let gap_err = update_steps(
            &conn,
            &conv.id,
            None,
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 2,
                status: S::Completed,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap_err();
        assert_eq!(gap_err.kind, ErrorKind::Invalid);

        // Completed tasks reject further updates when addressed by id.
        let final_task = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            None,
            "done",
            &steps(&["only"]),
            None,
        )
        .unwrap();
        update_steps(
            &conn,
            &conv.id,
            None,
            Some(&final_task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: S::Completed,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_eq!(
            update_steps(
                &conn,
                &conv.id,
                None,
                Some(&final_task.id),
                &[StepStatusUpdate {
                    seq: 1,
                    status: S::Running,
                    detail: None,
                    side_effect_committed: None,
                }]
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
    }

    #[test]
    fn request_finish_branches_and_running_research_guard() {
        use crate::contract::ErrorKind;
        use crate::contract::TaskStepStatus as S;

        let conn = test_conn();
        // No matching task for request id returns None.
        let no_task_conv = conversation::create(&conn, "No task finish").unwrap();
        assert!(mark_request_finished(&conn, &no_task_conv.id, "req-x", false, false)
            .unwrap()
            .is_none());

        let conv_cancel = conversation::create(&conn, "Cancel branch").unwrap();
        let task_cancel = create_or_replace_plan(
            &conn,
            &conv_cancel.id,
            Some("req-cancel"),
            None,
            "cancel",
            &steps(&["a", "b"]),
            Some(1),
        )
        .unwrap();
        let cancelled = mark_request_finished(&conn, &conv_cancel.id, "req-cancel", true, false)
            .unwrap()
            .unwrap();
        assert_eq!(cancelled.id, task_cancel.id);
        assert_eq!(cancelled.status, S::Cancelled);
        assert_eq!(cancelled.steps[0].status, S::Cancelled);
        assert_eq!(cancelled.steps[1].status, S::Pending);

        let conv_fail = conversation::create(&conn, "Fail branch").unwrap();
        let task_fail = create_or_replace_plan(
            &conn,
            &conv_fail.id,
            Some("req-fail"),
            None,
            "fail",
            &steps(&["a", "b"]),
            Some(1),
        )
        .unwrap();
        let failed = mark_request_finished(&conn, &conv_fail.id, "req-fail", false, true)
            .unwrap()
            .unwrap();
        assert_eq!(failed.id, task_fail.id);
        assert_eq!(failed.status, S::Failed);
        assert_eq!(failed.steps[0].status, S::Failed);
        assert_eq!(failed.steps[1].status, S::Pending);

        // Terminal failed task: cancel_task is an idempotent no-op.
        let same = cancel_task(&conn, &conv_fail.id, &task_fail.id).unwrap();
        assert_eq!(same.status, S::Failed);
        assert_eq!(
            cancel_task(&conn, &conv_cancel.id, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            cancel_task(&conn, "other-conv", &task_fail.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // All steps already completed but task still marked active -> settles as Completed.
        let conv_done = conversation::create(&conn, "Completed branch").unwrap();
        let task_done = create_or_replace_plan(
            &conn,
            &conv_done.id,
            Some("req-done"),
            None,
            "done",
            &steps(&["a"]),
            None,
        )
        .unwrap();
        update_steps(
            &conn,
            &conv_done.id,
            None,
            Some(&task_done.id),
            &[StepStatusUpdate {
                seq: 1,
                status: S::Completed,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap();
        conn.execute(
            "UPDATE conversation_tasks SET status = 'running' WHERE id = ?1",
            [&task_done.id],
        )
        .unwrap();
        let settled = mark_request_finished(&conn, &conv_done.id, "req-done", false, false)
            .unwrap()
            .unwrap();
        assert_eq!(settled.status, S::Completed);

        // Running research guard checks only active execution stages.
        assert!(!has_running_research_run(&conn, &conv_fail.id).unwrap());
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, created_at, updated_at)
             VALUES (?1, ?2, 'research', 'synthesizing', 1, 1)",
            params![new_id(), conv_fail.id],
        )
        .unwrap();
        assert!(has_running_research_run(&conn, &conv_fail.id).unwrap());
        conn.execute(
            "UPDATE research_runs SET stage = 'completed' WHERE conversation_id = ?1",
            [&conv_fail.id],
        )
        .unwrap();
        assert!(!has_running_research_run(&conn, &conv_fail.id).unwrap());

        // Completed task id passed to cancel_task is rejected.
        assert_eq!(
            cancel_task(&conn, &conv_done.id, &task_done.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
    }

    #[test]
    fn resume_prompt_committed_warnings_edge_cases_and_cleanup() {
        use crate::contract::{ErrorKind, TaskStepStatus as S};
        use crate::repo::message;

        let conn = test_conn();
        let conv = conversation::create(&conn, "Resume variants").unwrap();
        let other = conversation::create(&conn, "Resume other").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            "发布方案",
            &steps(&["步骤一", "步骤二", "步骤三"]),
            Some(1),
        )
        .unwrap();

        update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            None,
            &[
                StepStatusUpdate {
                    seq: 1,
                    status: S::Completed,
                    detail: None,
                    side_effect_committed: None,
                },
                StepStatusUpdate {
                    seq: 2,
                    status: S::Running,
                    detail: None,
                    side_effect_committed: Some(true),
                },
            ],
        )
        .unwrap();
        mark_running_interrupted_on_restart(&conn).unwrap();

        assert_eq!(
            prepare_resume(&conn, &other.id, &task.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        let resumed = prepare_resume(&conn, &conv.id, &task.id).unwrap();
        assert!(resumed.resume_prompt.contains("已完成步骤"));
        assert!(resumed.resume_prompt.contains("步骤一"));
        assert!(!resumed.resume_prompt.contains("步骤一 [已产生外部副作用"));
        assert!(resumed.resume_prompt.contains("警告：以下步骤已记录副作用提交"));
        assert!(resumed.resume_prompt.contains("步骤二"));
        assert!(resumed.resume_prompt.contains("待继续步骤"));
        assert!(resumed.resume_prompt.contains("步骤三"));

        // Running task cannot be resumed; completed task is also rejected.
        let running = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-running"),
            None,
            "运行中",
            &steps(&["步骤"]),
            Some(1),
        )
        .unwrap();
        assert_eq!(
            prepare_resume(&conn, &conv.id, &running.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let completed = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-completed"),
            None,
            "已完成",
            &steps(&["步骤"]),
            None,
        )
        .unwrap();
        update_steps(
            &conn,
            &conv.id,
            None,
            Some(&completed.id),
            &[StepStatusUpdate {
                seq: 1,
                status: S::Completed,
                detail: None,
                side_effect_committed: Some(true),
            }],
        )
        .unwrap();
        assert_eq!(
            prepare_resume(&conn, &conv.id, &completed.id)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // Cancelled task with all steps completed has no remaining section and no warning block.
        conn.execute(
            "UPDATE conversation_tasks SET status = 'cancelled' WHERE id = ?1",
            [&completed.id],
        )
        .unwrap();
        let done_resume = prepare_resume(&conn, &conv.id, &completed.id).unwrap();
        assert!(!done_resume.resume_prompt.contains("待继续步骤"));
        assert!(!done_resume.resume_prompt.contains("警告：以下步骤"));

        // delete_for_assistant_messages: empty is no-op, matching task is removed.
        let msg = message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "reply",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let linked = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            Some(&msg.id),
            "关联消息",
            &steps(&["步骤"]),
            None,
        )
        .unwrap();
        assert_eq!(
            delete_for_assistant_messages(&conn, &conv.id, &[]).unwrap(),
            0
        );
        assert_eq!(
            delete_for_assistant_messages(&conn, &conv.id, &[msg.id.clone()]).unwrap(),
            1
        );
        assert_eq!(
            get(&conn, &linked.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            dismiss_task(&conn, &conv.id, &linked.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn corrupt_task_and_step_rows_surface_errors() {
        use crate::contract::ErrorKind;

        let conn = test_conn();
        let conv = conversation::create(&conn, "Corrupt task").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            None,
            None,
            "损坏",
            &steps(&["one"]),
            None,
        )
        .unwrap();

        conn.pragma_update(None, "ignore_check_constraints", "ON").unwrap();
        conn.execute(
            "UPDATE conversation_tasks SET status = 'bogus' WHERE id = ?1",
            [&task.id],
        )
        .unwrap();
        assert_eq!(get(&conn, &task.id).unwrap_err().kind, ErrorKind::Internal);
        conn.execute(
            "UPDATE conversation_tasks SET status = 'running' WHERE id = ?1",
            [&task.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE conversation_task_steps SET status = 'bogus' WHERE task_id = ?1",
            [&task.id],
        )
        .unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "OFF").unwrap();
        assert_eq!(get(&conn, &task.id).unwrap_err().kind, ErrorKind::Internal);
        assert_eq!(
            list_for_conversation(&conn, &conv.id).unwrap_err().kind,
            ErrorKind::Internal
        );
    }
}

#[cfg(test)]
mod d03 {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn regression_restart_marks_running_task_interrupted() {
        let conn = test_conn();
        let c = conversation::create(&conn, "中断回归").unwrap();
        let t = create_or_replace_plan(&conn, &c.id, Some("req-r"), None, "任务", &["步骤1".into(), "步骤2".into()], Some(1)).unwrap();
        mark_running_interrupted_on_restart(&conn).unwrap();
        let loaded = list_for_conversation(&conn, &c.id).unwrap();
        assert_eq!(loaded[0].id, t.id);
        assert_eq!(loaded[0].status, TaskStepStatus::Interrupted);
    }

    #[test]
    fn d03_skipped_optional_step_does_not_aggregate_to_running_and_prepare_resume_succeeds() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "D03 skipped optional").unwrap();
        let task = create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-skip"),
            None,
            "可跳过步骤任务",
            &["步骤1".into(), "步骤2".into(), "可选步骤3".into()],
            Some(1),
        )
        .unwrap();

        // Finish step 1 and start step 2 so step 3 remains pending; no running step remains
        // once step 2 is paused/finished, but before that skip optional step 3 while idle.
        let idle = update_steps(
            &conn,
            &conv.id,
            Some("req-skip"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: Some("完成".into()),
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_ne!(
            idle.status,
            TaskStepStatus::Running,
            "no step is running, so aggregate must not claim the task is running"
        );
        assert_eq!(idle.status, TaskStepStatus::Pending);

        let step3_id = idle.steps.iter().find(|s| s.seq == 3).unwrap().id.clone();
        let skipped = skip_step(&conn, &conv.id, &task.id, &step3_id).unwrap();
        assert_eq!(
            skipped.steps.iter().find(|s| s.seq == 3).unwrap().status,
            TaskStepStatus::Cancelled
        );
        assert!(skipped
            .steps
            .iter()
            .all(|s| s.status != TaskStepStatus::Running));
        assert_eq!(
            skipped.status,
            TaskStepStatus::Pending,
            "Completed + Cancelled(skipped) + Pending with no running step must stay resumable"
        );

        let resumed = prepare_resume(&conn, &conv.id, &task.id).expect("prepare_resume must accept idle task");
        assert_eq!(resumed.task.status, TaskStepStatus::Pending);
        assert!(resumed.resume_prompt.contains("已跳过步骤"));
        assert!(resumed.resume_prompt.contains("可选步骤3"));

        // Legacy inconsistent row: task says running but contains no running step. Resume must
        // recover it rather than reject it forever.
        conn.execute(
            "UPDATE conversation_tasks SET status = 'running' WHERE id = ?1",
            [&task.id],
        )
        .unwrap();
        let legacy = prepare_resume(&conn, &conv.id, &task.id)
            .expect("task row marked running with no running step must be recoverable");
        assert_eq!(legacy.task.status, TaskStepStatus::Pending);

        // Conversely, a genuinely running step must still block resume.
        update_steps(
            &conn,
            &conv.id,
            Some("req-skip-2"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 2,
                status: TaskStepStatus::Running,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap();
        let err = prepare_resume(&conn, &conv.id, &task.id).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn gap_task_step_checkpoint_revision_attempt_and_output_version_columns() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(conversation_task_steps)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "revision")
                && cols.iter().any(|c| c == "checkpoint")
                && cols.iter().any(|c| c == "attempt")
                && cols.iter().any(|c| c == "output_version_id"),
            "RD03 gap: conversation_task_steps 缺少 revision/checkpoint/attempt/output_version_id 列以支持暂停恢复、跳过重试、补充改步骤与中间产物保存，实际列为 {cols:?}"
        );
    }

    #[test]
    fn d03_real_execution_loop_pause_restart_supplement_edit_skip_retry_and_anti_replay() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-d03-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = crate::repo::conversation::create(&conn, "D03 真实执行环").unwrap();

        let task = super::create_or_replace_plan(
            &conn,
            &conv.id,
            Some("req-d03-1"),
            None,
            "季度报告生成",
            &[
                "步骤1：写入外部归档（不可逆副作用）".into(),
                "步骤2：生成初稿".into(),
                "步骤3：可选校对".into(),
                "步骤4：最终汇总".into(),
            ],
            Some(1),
        )
        .unwrap();

        // Step 1 completes with side_effect_committed=true; Step 2 starts running
        super::update_steps(
            &conn,
            &conv.id,
            Some("req-d03-1"),
            Some(&task.id),
            &[
                super::StepStatusUpdate {
                    seq: 1,
                    status: crate::contract::TaskStepStatus::Completed,
                    detail: Some("已完成写入".into()),
                    side_effect_committed: Some(true),
                },
                super::StepStatusUpdate {
                    seq: 2,
                    status: crate::contract::TaskStepStatus::Running,
                    detail: None,
                    side_effect_committed: None,
                },
            ],
        )
        .unwrap();

        // Pause saves a real openable intermediate Markdown artifact and records checkpoint
        let paused = super::pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv.id,
            &task.id,
            Some("paused-at-step-2"),
            None,
        )
        .unwrap();
        assert_eq!(paused.status, crate::contract::TaskStepStatus::Interrupted);
        let step2 = paused.steps.iter().find(|s| s.seq == 2).unwrap();
        assert_eq!(step2.checkpoint.as_deref(), Some("paused-at-step-2"));
        let mid_ver = step2.output_version_id.as_deref().expect("应自动生成可打开的中间产物版本");
        let artifacts = crate::repo::artifact::list(&conn, &conv.id).unwrap();
        assert!(artifacts.iter().any(|a| a.current_version_id == mid_ver));

        // Supplement & edit upcoming steps bump revision and propagate to runtime directive
        let supplemented = super::supplement_task(&conn, &conv.id, &task.id, "补充：必须附中文表格").unwrap();
        let step4_id = supplemented.steps.iter().find(|s| s.seq == 4).unwrap().id.clone();
        let edited = super::edit_steps_titles(
            &conn,
            &conv.id,
            &task.id,
            &[(step4_id.clone(), "步骤4：输出最终中文汇总".into())],
        )
        .unwrap();
        assert!(edited.steps.iter().find(|s| s.id == step4_id).unwrap().revision >= 2);

        // Skip optional step 3
        let step3_id = edited.steps.iter().find(|s| s.seq == 3).unwrap().id.clone();
        let skipped = super::skip_step(&conn, &conv.id, &task.id, &step3_id).unwrap();
        assert_eq!(
            skipped.steps.iter().find(|s| s.id == step3_id).unwrap().status,
            crate::contract::TaskStepStatus::Cancelled
        );

        // Hard anti-replay: trying to retry or edit or update_steps on committed step 1 MUST fail
        let step1_id = skipped.steps.iter().find(|s| s.seq == 1).unwrap().id.clone();
        assert!(super::retry_step(&conn, &conv.id, &task.id, &step1_id).is_err());
        assert!(super::edit_steps_titles(&conn, &conv.id, &task.id, &[(step1_id, "篡改".into())]).is_err());
        assert!(super::update_steps(
            &conn,
            &conv.id,
            Some("req-d03-2"),
            Some(&task.id),
            &[super::StepStatusUpdate {
                seq: 1,
                status: crate::contract::TaskStepStatus::Running,
                detail: None,
                side_effect_committed: Some(true),
            }],
        )
        .is_err());

        // Retry interrupted step 2 increments attempt; simulate restart recovery marks running->interrupted
        let retried = super::retry_step(&conn, &conv.id, &task.id, &step2.id).unwrap();
        assert!(retried.steps.iter().find(|s| s.id == step2.id).unwrap().attempt >= 1);
        assert_eq!(retried.status, crate::contract::TaskStepStatus::Interrupted);
        assert_eq!(
            retried.steps.iter().find(|s| s.id == step2.id).unwrap().status,
            crate::contract::TaskStepStatus::Interrupted
        );
        // Retry leaves the task resumable (not stuck in running) so prepare_resume succeeds.
        let resumed_after_retry = super::prepare_resume(&conn, &conv.id, &task.id).unwrap();
        assert_eq!(resumed_after_retry.task.status, crate::contract::TaskStepStatus::Pending);
        let recovered_count = super::mark_running_interrupted_on_restart(&conn).unwrap();
        assert_eq!(recovered_count, 0);

        // Active runtime directive carries anti-replay, skipped, edited, supplement, and checkpoint into runtime.rs
        let directive = super::build_active_task_runtime_directive(&conn, &conv.id)
            .unwrap()
            .expect("活动任务应注入运行指令");
        assert!(directive.contains("已提交副作用-严禁重放"));
        assert!(directive.contains("已跳过-禁止执行"));
        assert!(directive.contains("输出最终中文汇总"));
        assert!(directive.contains("必须附中文表格"));
        assert!(directive.contains("paused-at-step-2"));
        assert!(directive.contains(mid_ver));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod q02r5_d03 {
    use crate::repo::test_conn;

    #[test]
    fn d03_pause_intermediate_artifact_validates_task_ownership_before_creating_artifact() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-d03-q02r5-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv_a = crate::repo::conversation::create(&conn, "A").unwrap();
        let conv_b = crate::repo::conversation::create(&conn, "B").unwrap();
        let task = crate::repo::task_progress::create_or_replace_plan(
            &conn,
            &conv_a.id,
            Some("req-d03-q"),
            None,
            "任务",
            &["步骤1".into()],
            None,
        )
        .unwrap();

        // Wrong conversation must fail BEFORE creating any intermediate artifact.
        let err = crate::repo::task_progress::pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv_b.id,
            &task.id,
            Some("checkpoint"),
            None,
        );
        assert!(err.is_err());
        assert!(crate::repo::artifact::list(&conn, &conv_b.id).unwrap().is_empty());
        assert!(crate::repo::artifact::list(&conn, &conv_a.id).unwrap().is_empty());
        // Task remains running (not paused by the rejected call).
        let task_row_status: String = conn
            .query_row("SELECT status FROM conversation_tasks WHERE id = ?1", [&task.id], |r| r.get(0))
            .unwrap();
        assert_eq!(task_row_status, "running");

        // Correct conversation creates artifact and pauses atomically.
        let paused = crate::repo::task_progress::pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv_a.id,
            &task.id,
            Some("checkpoint"),
            None,
        )
        .unwrap();
        assert_eq!(paused.status, crate::contract::TaskStepStatus::Interrupted);
        let artifacts = crate::repo::artifact::list(&conn, &conv_a.id).unwrap();
        assert_eq!(artifacts.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod f03 {
    use crate::repo::test_conn;

    #[test]
    fn gap_parameterized_workflows_and_runs_tables() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_workflows')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RF03 gap: 缺少 project_workflows 与 workflow_runs 表以保存参数化可重复创作流程与断点续跑检查点"
        );
    }
}

#[cfg(test)]
mod coverage_task_progress_tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{conversation, test_conn};
    use std::cell::Cell;

    thread_local! {
        static TP_PROGRESS_COUNT: Cell<u32> = const { Cell::new(0) };
        static TP_PROGRESS_LIMIT: Cell<u32> = const { Cell::new(u32::MAX) };
    }

    unsafe extern "C" fn tp_progress_cb(_: *mut std::ffi::c_void) -> std::os::raw::c_int {
        let count = TP_PROGRESS_COUNT.with(|c| {
            let next = c.get().saturating_add(1);
            c.set(next);
            next
        });
        if count >= TP_PROGRESS_LIMIT.with(|l| l.get()) { 1 } else { 0 }
    }

    fn with_progress_limit<T>(
        conn: &Connection,
        limit: u32,
        f: impl FnOnce() -> T,
    ) -> T {
        TP_PROGRESS_COUNT.with(|c| c.set(0));
        TP_PROGRESS_LIMIT.with(|l| l.set(limit));
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                conn.handle(),
                1,
                Some(tp_progress_cb),
                std::ptr::null_mut(),
            );
        }
        let out = f();
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                conn.handle(),
                0,
                None,
                std::ptr::null_mut(),
            );
        }
        out
    }

    fn steps(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn create_task(
        conn: &Connection,
        conv_id: &str,
        title: &str,
        items: &[&str],
    ) -> ConversationTask {
        create_or_replace_plan(conn, conv_id, Some("req-1"), None, title, &steps(items), Some(1))
            .unwrap()
    }

    #[test]
    fn research_guards_and_query_error_paths_are_covered() {
        let conn = test_conn();
        conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE research_runs;")
            .unwrap();
        assert!(has_active_research_run(&conn, "conv").is_err());
        assert!(has_running_research_run(&conn, "conv").is_err());

        // list_for_conversation collect error on corrupt id column.
        let conn2 = test_conn();
        let conv = conversation::create(&conn2, "list-corrupt").unwrap();
        conn2
            .execute(
                "INSERT INTO conversation_tasks (id, conversation_id, title, status, created_at, updated_at)
                 VALUES (X'ff', ?1, 'bad', 'running', 1, 1)",
                [&conv.id],
            )
            .unwrap();
        assert!(list_for_conversation(&conn2, &conv.id).is_err());

        // get_active query error when table is absent.
        let conn3 = test_conn();
        conn3
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE conversation_tasks;")
            .unwrap();
        assert!(get_active_for_conversation(&conn3, "conv").is_err());
        assert!(mark_request_finished(&conn3, "conv", "req", false, false).is_err());

        // update_steps without task id hits find_updatable query error.
        let conn4 = test_conn();
        conn4
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 DROP TABLE conversation_task_steps;
                 DROP TABLE conversation_tasks;",
            )
            .unwrap();
        assert!(update_steps(
            &conn4,
            "conv",
            Some("req"),
            None,
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Running,
                detail: None,
                side_effect_committed: None,
            }]
        )
        .is_err());
    }

    #[test]
    fn side_effect_guard_and_step_update_error_paths_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "guards").unwrap();
        let task = create_task(&conn, &conv.id, "副作用保护", &["写入文件", "后续步骤"]);
        let step_id = task.steps[0].id.clone();

        let committed = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: Some(true),
            }],
        )
        .unwrap();
        assert!(committed.steps[0].side_effect_committed);

        // Replaying a completed committed step with side_effect_committed=true is rejected.
        let err = update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: Some(true),
            }],
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Step UPDATE SQL failure propagates.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "update-fail").unwrap();
        let task2 = create_task(&conn2, &conv2.id, "更新失败", &["步骤一"]);
        conn2
            .execute_batch(
                "CREATE TRIGGER abort_task_step BEFORE UPDATE ON conversation_task_steps
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(update_steps(
            &conn2,
            &conv2.id,
            Some("req-2"),
            Some(&task2.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: None,
            }]
        )
        .is_err());
        let _ = step_id;
    }

    #[test]
    fn pause_resume_skip_retry_edit_supplement_error_and_branch_paths_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "d03-cover").unwrap();
        let other = conversation::create(&conn, "other").unwrap();
        let task = create_task(&conn, &conv.id, "任务", &["步骤一", "步骤二"]);
        let step1 = task.steps[0].id.clone();
        let step2 = task.steps[1].id.clone();

        // Wrong-conversation ownership checks.
        assert_eq!(
            pause_task(&conn, &other.id, &task.id, None, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            pause_task_in_tx(&conn, &other.id, &task.id, None, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            resume_task(&conn, &other.id, &task.id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            skip_step(&conn, &other.id, &task.id, &step1)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            retry_step(&conn, &other.id, &task.id, &step1)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            edit_steps_titles(&conn, &other.id, &task.id, &[])
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            supplement_task(&conn, &other.id, &task.id, "补充")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Missing step ids.
        assert_eq!(
            skip_step(&conn, &conv.id, &task.id, "missing-step")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            retry_step(&conn, &conv.id, &task.id, "missing-step")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            edit_steps_titles(
                &conn,
                &conv.id,
                &task.id,
                &[("missing-step".to_owned(), "新标题".to_owned())]
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // Empty edits skip the downstream invalidation branch.
        let unchanged = edit_steps_titles(&conn, &conv.id, &task.id, &[]).unwrap();
        assert_eq!(unchanged.steps.len(), 2);

        // Completed step cannot be skipped.
        update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            Some(&task.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap();
        assert_eq!(
            skip_step(&conn, &conv.id, &task.id, &step1)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let _ = step2;
    }

    #[test]
    fn intermediate_artifact_paths_compensation_and_pause_branches_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "artifact-pause").unwrap();
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("mc-task-artifact-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Explicit output_version_id branch.
        let task_a = create_task(&conn, &conv.id, "显式版本", &["步骤A"]);
        let paused_a = pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv.id,
            &task_a.id,
            None,
            Some("version-explicit"),
        )
        .unwrap();
        assert_eq!(
            paused_a.steps[0].output_version_id.as_deref(),
            Some("version-explicit")
        );

        // Neither checkpoint nor output version branch.
        let task_b = create_task(&conn, &conv.id, "空暂停", &["步骤B"]);
        pause_task_with_intermediate_artifact(&conn, &dir, &conv.id, &task_b.id, None, None)
            .unwrap();

        // Pause fails after creating intermediate artifact -> compensation removes artifact rows.
        let task_c = create_task(&conn, &conv.id, "补偿", &["步骤C"]);
        conn.execute_batch(&format!(
            "CREATE TRIGGER abort_task_pause BEFORE UPDATE ON conversation_tasks
             WHEN NEW.id = '{}'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            task_c.id
        ))
        .unwrap();
        let err = pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv.id,
            &task_c.id,
            Some("保存当前进度"),
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(super::super::artifact::list(&conn, &conv.id).unwrap().is_empty());
        conn.execute_batch("DROP TRIGGER abort_task_pause").unwrap();

        // Pausing between steps when no incomplete step remains covers the None branch.
        let task_d = create_task(&conn, &conv.id, "已完成暂停", &["唯一"]);
        update_steps(
            &conn,
            &conv.id,
            Some("req-1"),
            Some(&task_d.id),
            &[StepStatusUpdate {
                seq: 1,
                status: TaskStepStatus::Completed,
                detail: None,
                side_effect_committed: None,
            }],
        )
        .unwrap();
        let paused_d = pause_task(&conn, &conv.id, &task_d.id, Some("cp"), None).unwrap();
        assert_eq!(paused_d.status, TaskStepStatus::Interrupted);

        // next-step query error path interrupted with a progress handler inside rolled-back tx.
        let task_e = create_task(&conn, &conv.id, "中断查询", &["待续"]);
        conn.execute(
            "UPDATE conversation_task_steps SET status = 'pending' WHERE task_id = ?1",
            [&task_e.id],
        )
        .unwrap();
        for limit in 1..=2000u32 {
            let tx = conn.unchecked_transaction().unwrap();
            let _ = with_progress_limit(&conn, limit, || {
                pause_task_in_tx(&tx, &conv.id, &task_e.id, Some("cp"), None)
            });
            drop(tx);
        }

        // Pause failure without an intermediate artifact hits the None compensation branch.
        let task_f = create_task(&conn, &conv.id, "无产物补偿", &["步骤F"]);
        conn.execute_batch(&format!(
            "CREATE TRIGGER abort_task_pause_none BEFORE UPDATE ON conversation_tasks
             WHEN NEW.id = '{}'
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            task_f.id
        ))
        .unwrap();
        assert!(pause_task_with_intermediate_artifact(
            &conn,
            &dir,
            &conv.id,
            &task_f.id,
            None,
            None,
        )
        .is_err());
        conn.execute_batch("DROP TRIGGER abort_task_pause_none").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_without_runnable_step_skips_updates() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "resume-skip").unwrap();
        let task = create_task(&conn, &conv.id, "跳过恢复", &["已提交"]);
        conn.execute(
            "UPDATE conversation_task_steps
             SET status = 'pending', side_effect_committed = 1
             WHERE task_id = ?1",
            [&task.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE conversation_tasks SET status = 'interrupted' WHERE id = ?1",
            [&task.id],
        )
        .unwrap();
        let resumed = resume_task(&conn, &conv.id, &task.id).unwrap();
        assert_eq!(resumed.status, TaskStepStatus::Interrupted);
        assert_eq!(resumed.steps[0].status, TaskStepStatus::Pending);
    }
}
