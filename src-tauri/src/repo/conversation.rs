//! `conversations` table.

use super::{expect_affected, new_id, non_empty, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, Conversation, ConversationBatchInput, ConversationBatchItemResult,
    ConversationBatchResult, SystemPromptMode, ToolApprovalPolicy,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashMap;

const COLS: &str =
    "id, title, project_id, system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, archived, archived_at, deleted_at, original_project_id, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    let budget: Option<i64> = row.get(5)?;
    let web_search_raw: i64 = row.get(8)?;
    let archived_raw: i64 = row.get(9)?;
    Ok(Conversation {
        id: row.get(0)?,
        title: row.get(1)?,
        project_id: row.get(2)?,
        system_prompt_mode: text_enum_col(row, 3)?,
        system_prompt_override: row.get(4)?,
        context_budget_tokens: budget.and_then(|v| u32::try_from(v).ok()),
        preferred_model_id: row.get(6)?,
        tool_approval_policy: text_enum_col(row, 7)?,
        web_search_enabled: web_search_raw != 0,
        archived: archived_raw != 0,
        archived_at: row.get(10)?,
        tags: Vec::new(),
        deleted_at: row.get(11)?,
        original_project_id: row.get(12)?,
        ephemeral: false,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

fn hydrate_tags(conn: &Connection, convs: &mut [Conversation]) -> AppResult<()> {
    if convs.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT conversation_id, tag FROM conversation_tags ORDER BY tag ASC",
    )?;
    let mut by_id: HashMap<String, Vec<String>> = HashMap::new();
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (cid, tag) = row?;
        by_id.entry(cid).or_default().push(tag);
    }
    for conv in convs {
        if let Some(tags) = by_id.remove(&conv.id) {
            conv.tags = tags;
        }
    }
    Ok(())
}

pub fn is_default_title(title: &str) -> bool {
    matches!(title.trim(), "新会话" | "New chat")
}

/// All non-trashed conversations, most recently updated first.
pub fn list(conn: &Connection) -> AppResult<Vec<Conversation>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM conversations WHERE deleted_at IS NULL ORDER BY updated_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    let mut list: Vec<Conversation> = rows.collect::<rusqlite::Result<_>>()?;
    hydrate_tags(conn, &mut list)?;
    Ok(list)
}

/// All trashed conversations awaiting restore or confirmed purge (A11).
pub fn list_trash(conn: &Connection) -> AppResult<Vec<Conversation>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM conversations WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    let mut list: Vec<Conversation> = rows.collect::<rusqlite::Result<_>>()?;
    hydrate_tags(conn, &mut list)?;
    Ok(list)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Conversation> {
    let mut conv = conn.query_row(
        &format!("SELECT {COLS} FROM conversations WHERE id = ?1"),
        [id],
        from_row,
    )?;
    hydrate_tags(conn, std::slice::from_mut(&mut conv))?;
    Ok(conv)
}

pub fn create(conn: &Connection, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let now = now_ms();
    let conv = Conversation {
        id: new_id(),
        title,
        project_id: None,
        system_prompt_mode: SystemPromptMode::Inherit,
        system_prompt_override: None,
        context_budget_tokens: None,
        preferred_model_id: None,
        tool_approval_policy: ToolApprovalPolicy::Ask,
        web_search_enabled: true,
        archived: false,
        archived_at: None,
        tags: Vec::new(),
        deleted_at: None,
        original_project_id: None,
        ephemeral: false,
        created_at: now,
        updated_at: now,
    };
    conn.execute(
        "INSERT INTO conversations (id, title, agent_id, system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, archived, archived_at, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, 0, NULL, ?9, ?10)",
        params![
            conv.id,
            conv.title,
            conv.system_prompt_mode.as_str(),
            conv.system_prompt_override,
            conv.context_budget_tokens.map(i64::from),
            conv.preferred_model_id,
            conv.tool_approval_policy.as_str(),
            if conv.web_search_enabled { 1i64 } else { 0i64 },
            conv.created_at,
            conv.updated_at
        ],
    )?;
    Ok(conv)
}

fn find_reusable_empty_id(conn: &Connection, project_id: Option<&str>) -> AppResult<Option<String>> {
    let base = "SELECT c.id FROM conversations c
         WHERE c.archived = 0
           AND c.deleted_at IS NULL
           AND c.title IN ('新会话', 'New chat')
           AND c.system_prompt_mode = 'inherit'
           AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.conversation_id = c.id)
           AND NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.conversation_id = c.id)
           AND NOT EXISTS (SELECT 1 FROM conversation_tasks t WHERE t.conversation_id = c.id)
           AND NOT EXISTS (SELECT 1 FROM research_runs r WHERE r.conversation_id = c.id)
           AND NOT EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = c.id)";
    let id = match project_id {
        Some(pid) => conn
            .query_row(
                &format!("{base} AND c.project_id = ?1 ORDER BY c.updated_at DESC, c.id DESC LIMIT 1"),
                [pid],
                |r| r.get::<_, String>(0),
            )
            .optional()?,
        None => conn
            .query_row(
                &format!("{base} AND c.project_id IS NULL ORDER BY c.updated_at DESC, c.id DESC LIMIT 1"),
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?,
    };
    Ok(id)
}

/// Creates a conversation or reuses an existing blank default-titled conversation to prevent
/// unbounded accumulation of empty chats.
pub fn create_or_reuse_empty(
    conn: &Connection,
    title: &str,
    project_id: Option<&str>,
) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let target_project = project_id.map(str::trim).filter(|s| !s.is_empty());
    let tx = conn.unchecked_transaction()?;

    if let Some(pid) = target_project {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [pid],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::not_found(format!("project {pid} not found")));
        }
    }

    if is_default_title(&title) {
        let reusable_id = match target_project {
            Some(pid) => match find_reusable_empty_id(&tx, Some(pid))? {
                Some(id) => Some((id, false)),
                None => find_reusable_empty_id(&tx, None)?.map(|id| (id, true)),
            },
            None => find_reusable_empty_id(&tx, None)?.map(|id| (id, false)),
        };

        if let Some((existing_id, assign_project)) = reusable_id {
            let now = now_ms();
            if assign_project {
                tx.execute(
                    "UPDATE conversations SET project_id = ?1, title = ?2, updated_at = ?3 WHERE id = ?4",
                    params![target_project, title, now, existing_id],
                )?;
                let _ = crate::local_search::index::sync_conversation_project(
                    &tx,
                    &existing_id,
                    target_project,
                );
            } else {
                tx.execute(
                    "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3",
                    params![title, now, existing_id],
                )?;
            }
            let reused = get(&tx, &existing_id)?;
            tx.commit()?;
            return Ok(reused);
        }
    }

    let now = now_ms();
    let conv = Conversation {
        id: new_id(),
        title,
        project_id: target_project.map(str::to_owned),
        system_prompt_mode: SystemPromptMode::Inherit,
        system_prompt_override: None,
        context_budget_tokens: None,
        preferred_model_id: None,
        tool_approval_policy: ToolApprovalPolicy::Ask,
        web_search_enabled: true,
        archived: false,
        archived_at: None,
        tags: Vec::new(),
        deleted_at: None,
        original_project_id: None,
        ephemeral: false,
        created_at: now,
        updated_at: now,
    };
    tx.execute(
        "INSERT INTO conversations (id, title, agent_id, project_id, system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, archived, archived_at, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, ?10, ?11)",
        params![
            conv.id,
            conv.title,
            conv.project_id,
            conv.system_prompt_mode.as_str(),
            conv.system_prompt_override,
            conv.context_budget_tokens.map(i64::from),
            conv.preferred_model_id,
            conv.tool_approval_policy.as_str(),
            if conv.web_search_enabled { 1i64 } else { 0i64 },
            conv.created_at,
            conv.updated_at
        ],
    )?;
    tx.commit()?;
    Ok(conv)
}

/// Marks a conversation as archived or unarchived without reordering `updated_at`.
pub fn set_archived(conn: &Connection, id: &str, archived: bool) -> AppResult<Conversation> {
    let archived_at = archived.then(now_ms);
    let n = conn.execute(
        "UPDATE conversations SET archived = ?1, archived_at = ?2 WHERE id = ?3",
        params![if archived { 1i64 } else { 0i64 }, archived_at, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates session-level instruction mode/text (and optional budget/model override).
/// Does not bump `updated_at` so configuring instructions never reorders the sidebar.
pub fn configure(
    conn: &Connection,
    id: &str,
    system_prompt_mode: SystemPromptMode,
    system_prompt_override: Option<&str>,
) -> AppResult<Conversation> {
    let stored_override = match system_prompt_mode {
        SystemPromptMode::Inherit => None,
        SystemPromptMode::Empty => Some(""),
        SystemPromptMode::Append | SystemPromptMode::Replace => {
            let text = system_prompt_override.unwrap_or("");
            if text.chars().count() > crate::repo::settings::MAX_INSTRUCTIONS_CHARS {
                return Err(AppError::invalid(
                    "conversation instructions exceed the 64,000 character limit",
                ));
            }
            Some(text)
        }
    };
    let n = conn.execute(
        "UPDATE conversations SET system_prompt_mode = ?1, system_prompt_override = ?2 WHERE id = ?3",
        params![system_prompt_mode.as_str(), stored_override, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates the conversation's persisted tool authorization policy without reordering the sidebar.
pub fn set_tool_approval_policy(
    conn: &Connection,
    id: &str,
    policy: ToolApprovalPolicy,
) -> AppResult<Conversation> {
    let n = conn.execute(
        "UPDATE conversations SET tool_approval_policy = ?1 WHERE id = ?2",
        params![policy.as_str(), id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates the conversation's persisted web search toggle without reordering the sidebar.
pub fn set_web_search_enabled(
    conn: &Connection,
    id: &str,
    enabled: bool,
) -> AppResult<Conversation> {
    let n = conn.execute(
        "UPDATE conversations SET web_search_enabled = ?1 WHERE id = ?2",
        params![if enabled { 1i64 } else { 0i64 }, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates the conversation's persisted preferred model without reordering the sidebar.
pub fn set_preferred_model(
    conn: &Connection,
    id: &str,
    model_id: Option<&str>,
) -> AppResult<Conversation> {
    let normalized = model_id.map(str::trim).filter(|s| !s.is_empty());
    let n = conn.execute(
        "UPDATE conversations SET preferred_model_id = ?1 WHERE id = ?2",
        params![normalized, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Changes the title; does not bump `updated_at` (renaming must not reorder the list).
pub fn rename(conn: &Connection, id: &str, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let n = conn.execute(
        "UPDATE conversations SET title = ?1 WHERE id = ?2",
        params![title, id],
    )?;
    expect_affected(n, "conversation", id)?;
    // Keep the denormalized title in the local search index current after rename.
    let _ = crate::local_search::index::sync_conversation_title(conn, id);
    get(conn, id)
}

/// Deletes the conversation and (by cascade) its messages and artifacts.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
    expect_affected(n, "conversation", id)
}

/// Sets `updated_at` to now and automatically restores archived conversations when resumed.
pub fn touch(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE conversations SET updated_at = ?1, archived = 0, archived_at = NULL WHERE id = ?2",
        params![now_ms(), id],
    )?;
    expect_affected(n, "conversation", id)
}

/// Moves a conversation into the recycle bin distinct from archive (A11).
/// Removes it from local search index so search & history tools hide it while trashed.
pub fn trash(conn: &Connection, id: &str) -> AppResult<Conversation> {
    let current = get(conn, id)?;
    let now = now_ms();
    conn.execute(
        "UPDATE conversations
         SET deleted_at = ?1, original_project_id = COALESCE(original_project_id, project_id)
         WHERE id = ?2",
        params![now, id],
    )?;
    let _ = crate::local_search::index::delete_conversation(conn, id);
    let mut updated = get(conn, id)?;
    if updated.original_project_id.is_none() {
        updated.original_project_id = current.project_id;
    }
    Ok(updated)
}

/// Restores a trashed conversation, optionally redirecting to `fallback_project_id` when original project was deleted.
pub fn restore(
    conn: &Connection,
    id: &str,
    fallback_project_id: Option<&str>,
) -> AppResult<Conversation> {
    let conv = get(conn, id)?;
    let target_project = if let Some(explicit) = fallback_project_id.map(str::trim).filter(|s| !s.is_empty()) {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [explicit],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::not_found("目标项目不存在"));
        }
        Some(explicit.to_owned())
    } else if let Some(ref orig) = conv.original_project_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [orig],
            |r| r.get(0),
        )?;
        if exists { Some(orig.clone()) } else { None }
    } else {
        conv.project_id.clone()
    };
    conn.execute(
        "UPDATE conversations
         SET deleted_at = NULL, project_id = ?1, original_project_id = NULL
         WHERE id = ?2",
        params![target_project, id],
    )?;
    let _ = crate::local_search::index::sync_conversation_title(conn, id);
    get(conn, id)
}

/// Idempotent batch action across conversations: archive, unarchive, move, tag, untag, export (A10).
pub fn batch_action(conn: &Connection, input: &ConversationBatchInput) -> AppResult<ConversationBatchResult> {
    let req_id = non_empty(&input.request_id, "requestId")?;
    if let Some(cached_json) = conn
        .query_row(
            "SELECT result_json FROM conversation_batch_requests WHERE request_id = ?1",
            [&req_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        if let Ok(mut cached) = serde_json::from_str::<ConversationBatchResult>(&cached_json) {
            cached.idempotent_replay = true;
            return Ok(cached);
        }
    }

    let action = input.action.trim().to_ascii_lowercase();
    let mut item_results: Vec<ConversationBatchItemResult> = Vec::with_capacity(input.ids.len());
    for cid in &input.ids {
        let res: AppResult<()> = match action.as_str() {
            "archive" | "unarchive" => {
                let archived = if action == "archive" { 1i64 } else { 0i64 };
                let now = now_ms();
                let n = conn.execute(
                    "UPDATE conversations SET archived = ?1, archived_at = ?2
                     WHERE id = ?3 AND deleted_at IS NULL",
                    params![archived, if archived == 1 { Some(now) } else { None }, cid],
                )?;
                expect_affected(n, "conversation", cid)
            }
            "move" => {
                let target_pid = input.target.as_deref().map(str::trim).filter(|s| !s.is_empty());
                if let Some(pid) = target_pid {
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1 AND archived = 0)",
                        [pid],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        Err(AppError::invalid(format!("目标项目 {pid} 不可用或无写入权限")))
                    } else {
                        let n = conn.execute(
                            "UPDATE conversations SET project_id = ?1 WHERE id = ?2 AND deleted_at IS NULL",
                            params![pid, cid],
                        )?;
                        expect_affected(n, "conversation", cid)
                    }
                } else {
                    let n = conn.execute(
                        "UPDATE conversations SET project_id = NULL WHERE id = ?1 AND deleted_at IS NULL",
                        [cid],
                    )?;
                    expect_affected(n, "conversation", cid)
                }
            }
            "tag" => {
                let tag = input
                    .target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::invalid("标签名称不能为空"))?;
                let active: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?1 AND deleted_at IS NULL)",
                    [cid],
                    |r| r.get(0),
                )?;
                if !active {
                    Err(AppError::not_found("回收站会话或不存在，无法打标"))
                } else {
                    conn.execute(
                        "INSERT OR IGNORE INTO conversation_tags (conversation_id, tag, created_at) VALUES (?1, ?2, ?3)",
                        params![cid, tag, now_ms()],
                    )?;
                    Ok(())
                }
            }
            "untag" => {
                let tag = input
                    .target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::invalid("标签名称不能为空"))?;
                let active: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?1 AND deleted_at IS NULL)",
                    [cid],
                    |r| r.get(0),
                )?;
                if !active {
                    Err(AppError::not_found("回收站会话或不存在，无法去除标签"))
                } else {
                    conn.execute(
                        "DELETE FROM conversation_tags WHERE conversation_id = ?1 AND tag = ?2",
                        params![cid, tag],
                    )?;
                    Ok(())
                }
            }
            "export" => (|| -> AppResult<()> {
                let conv = get(conn, cid)?;
                if conv.deleted_at.is_some() {
                    return Err(AppError::invalid("已移入回收站的会话无法导出"));
                }
                let msgs = crate::repo::message::list(conn, cid)?;
                let raw_dir = input
                    .target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "json")
                    .ok_or_else(|| AppError::invalid("批量导出必须提供用户授权的绝对导出目录"))?;
                let export_dir = crate::export::path_guard::validate_export_directory(raw_dir)?;
                let safe_id: String = cid
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if safe_id.is_empty() {
                    return Err(AppError::invalid("会话 ID 无法用于导出文件名"));
                }
                let file_name = format!("conversation-{safe_id}.json");
                crate::export::path_guard::validate_file_name(&file_name)?;
                let target_path = export_dir.join(&file_name);
                if let Ok(meta) = std::fs::symlink_metadata(&target_path) {
                    if meta.file_type().is_symlink() || meta.is_dir() {
                        return Err(AppError::invalid("导出目标不能是符号链接或目录"));
                    }
                }
                let validated = crate::export::path_guard::ValidatedExportPath {
                    canonical_parent: export_dir,
                    file_name,
                    target_path,
                };
                let payload = serde_json::to_vec_pretty(&serde_json::json!({
                    "conversation": conv,
                    "messages": msgs,
                }))?;
                crate::export::path_guard::atomic_write_bytes(&validated, &payload, true)?;
                Ok(())
            })(),
            other => Err(AppError::invalid(format!("不支持的批处理动作：{other}"))),
        };
        match res {
            Ok(()) => item_results.push(ConversationBatchItemResult {
                id: cid.clone(),
                ok: true,
                error: None,
            }),
            Err(e) => item_results.push(ConversationBatchItemResult {
                id: cid.clone(),
                ok: false,
                error: Some(e.message),
            }),
        }
    }

    let result = ConversationBatchResult {
        request_id: req_id.clone(),
        idempotent_replay: false,
        item_results,
    };
    let result_json = serde_json::to_string(&result)?;
    conn.execute(
        "INSERT OR REPLACE INTO conversation_batch_requests (request_id, action, result_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![req_id, action, result_json, now_ms()],
    )?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, MessageRole, MessageStatus};
    use crate::repo::{message, test_conn};

    fn set_updated(conn: &Connection, id: &str, ts: i64) {
        conn.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![ts, id],
        )
        .unwrap();
    }

    #[test]
    fn crud() {
        let conn = test_conn();
        let c = create(&conn, "  Hello  ").unwrap();
        assert_eq!(c.title, "Hello");
        assert_eq!(c.system_prompt_mode, SystemPromptMode::Inherit);
        assert_eq!(c.created_at, c.updated_at);
        assert_eq!(get(&conn, &c.id).unwrap(), c);

        let r = rename(&conn, &c.id, "Renamed").unwrap();
        assert_eq!(r.title, "Renamed");
        assert_eq!(r.updated_at, c.updated_at);
        assert_eq!(
            rename(&conn, &c.id, "   ").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(create(&conn, "").unwrap_err().kind, ErrorKind::Invalid);

        delete(&conn, &c.id).unwrap();
        assert_eq!(get(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            rename(&conn, &c.id, "x").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(touch(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn rename_refreshes_denormalized_search_title() {
        let conn = test_conn();
        let c = create(&conn, "旧标题").unwrap();
        let m = message::insert(
            &conn,
            &c.id,
            MessageRole::User,
            "索引内容",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        crate::local_search::index::ensure_index(&conn).unwrap();
        crate::local_search::index::upsert_message(&conn, &m.id).unwrap();
        rename(&conn, &c.id, "新标题").unwrap();
        let entry_title: String = conn
            .query_row(
                "SELECT title FROM search_index_entries WHERE entity_id = ?1",
                [&m.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(entry_title, "新标题");
    }

    #[test]
    fn configure_preserves_all_four_prompt_modes() {
        let conn = test_conn();
        let conv = create(&conn, "context").unwrap();

        let empty = configure(&conn, &conv.id, SystemPromptMode::Empty, None).unwrap();
        assert_eq!(empty.system_prompt_mode, SystemPromptMode::Empty);
        assert_eq!(empty.system_prompt_override.as_deref(), Some(""));

        let appended = configure(&conn, &conv.id, SystemPromptMode::Append, Some("Extra rules")).unwrap();
        assert_eq!(appended.system_prompt_mode, SystemPromptMode::Append);
        assert_eq!(appended.system_prompt_override.as_deref(), Some("Extra rules"));

        let replaced = configure(&conn, &conv.id, SystemPromptMode::Replace, Some("Only this")).unwrap();
        assert_eq!(replaced.system_prompt_mode, SystemPromptMode::Replace);
        assert_eq!(replaced.system_prompt_override.as_deref(), Some("Only this"));

        let inherited = configure(&conn, &conv.id, SystemPromptMode::Inherit, Some("ignored")).unwrap();
        assert_eq!(inherited.system_prompt_mode, SystemPromptMode::Inherit);
        assert_eq!(inherited.system_prompt_override, None);
    }

    #[test]
    fn list_orders_by_updated_desc_and_touch_bumps() {
        let conn = test_conn();
        let a = create(&conn, "a").unwrap();
        let b = create(&conn, "b").unwrap();
        let c = create(&conn, "c").unwrap();
        set_updated(&conn, &a.id, 300);
        set_updated(&conn, &b.id, 100);
        set_updated(&conn, &c.id, 200);
        let ids: Vec<_> = list(&conn).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![a.id.clone(), c.id.clone(), b.id.clone()]);

        touch(&conn, &b.id).unwrap();
        assert!(get(&conn, &b.id).unwrap().updated_at > 300);
        assert_eq!(list(&conn).unwrap()[0].id, b.id);
    }

    #[test]
    fn delete_cascades_to_messages() {
        let conn = test_conn();
        let c = create(&conn, "c").unwrap();
        let keep = create(&conn, "keep").unwrap();
        let m = message::insert(
            &conn,
            &c.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        message::insert(
            &conn,
            &keep.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        delete(&conn, &c.id).unwrap();
        assert_eq!(
            message::get(&conn, &m.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn composer_policy_and_web_search_persist_without_reordering() {
        let conn = test_conn();
        let c = create(&conn, "policy-test").unwrap();
        assert_eq!(c.tool_approval_policy, ToolApprovalPolicy::Ask);
        assert!(c.web_search_enabled);
        let original_updated = c.updated_at;

        let updated = set_tool_approval_policy(&conn, &c.id, ToolApprovalPolicy::Allow).unwrap();
        assert_eq!(updated.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert_eq!(updated.updated_at, original_updated);

        let updated = set_web_search_enabled(&conn, &c.id, false).unwrap();
        assert!(!updated.web_search_enabled);
        assert_eq!(updated.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert_eq!(updated.updated_at, original_updated);

        let reloaded = get(&conn, &c.id).unwrap();
        assert_eq!(reloaded.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert!(!reloaded.web_search_enabled);
    }

    #[test]
    fn create_or_reuse_empty_prevents_unbounded_blank_chats_and_respects_state() {
        let conn = test_conn();
        let first = create_or_reuse_empty(&conn, "新会话", None).unwrap();
        let second = create_or_reuse_empty(&conn, "New chat", None).unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(list(&conn).unwrap().len(), 1);

        // Once a message is inserted, a new blank chat is created instead of reusing it.
        message::insert(
            &conn,
            &first.id,
            MessageRole::User,
            "hello",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let third = create_or_reuse_empty(&conn, "新会话", None).unwrap();
        assert_ne!(third.id, first.id);
        assert_eq!(list(&conn).unwrap().len(), 2);

        // Archiving the blank chat allows creating a fresh blank chat.
        set_archived(&conn, &third.id, true).unwrap();
        let fourth = create_or_reuse_empty(&conn, "新会话", None).unwrap();
        assert_ne!(fourth.id, third.id);

        // Marking a blank chat private prevents silent reuse.
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&fourth.id])
            .unwrap();
        let fifth = create_or_reuse_empty(&conn, "新会话", None).unwrap();
        assert_ne!(fifth.id, fourth.id);

        // Project creation reuses the global unassigned blank chat and assigns it to the project.
        let project = crate::projects::repo::create(&conn, "P1", None, None).unwrap();
        let in_project = create_or_reuse_empty(&conn, "新会话", Some(&project.id)).unwrap();
        assert_eq!(in_project.id, fifth.id);
        assert_eq!(in_project.project_id.as_deref(), Some(project.id.as_str()));

        // Re-requesting in the same project reuses it again without creating duplicates.
        let in_project_again = create_or_reuse_empty(&conn, "新会话", Some(&project.id)).unwrap();
        assert_eq!(in_project_again.id, in_project.id);
    }

    #[test]
    fn archive_toggle_and_touch_auto_unarchive() {
        let conn = test_conn();
        let c = create(&conn, "To Archive").unwrap();
        assert!(!c.archived);
        assert_eq!(c.archived_at, None);

        let archived = set_archived(&conn, &c.id, true).unwrap();
        assert!(archived.archived);
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.updated_at, c.updated_at);

        // Touching (e.g. sending a new message) restores the conversation to active state.
        touch(&conn, &c.id).unwrap();
        let restored = get(&conn, &c.id).unwrap();
        assert!(!restored.archived);
        assert_eq!(restored.archived_at, None);
        assert!(restored.updated_at >= c.updated_at);

        // Manual unarchive also clears archived_at cleanly.
        let archived2 = set_archived(&conn, &c.id, true).unwrap();
        assert!(archived2.archived);
        let unarchived = set_archived(&conn, &c.id, false).unwrap();
        assert!(!unarchived.archived);
        assert_eq!(unarchived.archived_at, None);
    }
}

#[cfg(test)]
mod a01 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_web_search_toggle_isolated_across_conversations() {
        let conn = test_conn();
        let a = create(&conn, "会话甲").unwrap();
        let b = create(&conn, "会话乙").unwrap();
        set_web_search_enabled(&conn, &a.id, false).unwrap();
        assert!(!get(&conn, &a.id).unwrap().web_search_enabled);
        assert!(get(&conn, &b.id).unwrap().web_search_enabled);
    }

    #[test]
    fn gap_manual_model_id_and_preferred_model_persistence_contract() {
        let conn = test_conn();
        let prefs = crate::repo::settings::get_runtime_preferences(&conn).unwrap();
        let prefs_json = serde_json::to_value(&prefs).unwrap();
        assert!(
            prefs_json.get("manualModelId").is_some(),
            "RA01 gap: RuntimePreferences 缺少持久化手选模型字段 manualModelId，实际字段为 {:?}",
            prefs_json.as_object().map(|m| m.keys().collect::<Vec<_>>())
        );
    }
}

#[cfg(test)]
mod a10 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_single_conversation_create_and_list() {
        let conn = test_conn();
        let c1 = create(&conn, "批处理甲").unwrap();
        let c2 = create(&conn, "批处理乙").unwrap();
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|c| c.id == c1.id));
        assert!(all.iter().any(|c| c.id == c2.id));
    }

    #[test]
    fn gap_conversation_archive_tags_and_batch_idempotency_schema() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(conversations)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "archived"),
            "RA10 gap: conversations 表缺少 archived 列（需兼容主目录 0022 归档迁移），实际列为 {cols:?}"
        );
        let tags_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_tags')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            tags_table,
            "RA10 gap: 缺少 conversation_tags 表以支持批量打标签与幂等批处理"
        );
    }
}

#[cfg(test)]
mod a11 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_hard_delete_removes_conversation_and_messages() {
        let conn = test_conn();
        let c = create(&conn, "待删会话").unwrap();
        delete(&conn, &c.id).unwrap();
        assert!(get(&conn, &c.id).is_err());
    }

    #[test]
    fn gap_soft_delete_trash_columns_distinct_from_archive() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(conversations)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "deleted_at"),
            "RA11 gap: conversations 表缺少独立于归档的 deleted_at 回收站字段，实际列为 {cols:?}"
        );
        assert!(
            cols.iter().any(|c| c == "original_project_id"),
            "RA11 gap: conversations 表缺少 original_project_id 字段以在原项目删除时提示重选目标"
        );
    }
}

#[cfg(test)]
mod q02r2_05_tests {
    use super::*;
    use crate::contract::ConversationBatchInput;
    use crate::repo::test_conn;

    fn temp_export_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("musecanvas-q02r2-05-{name}-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn q02r2_05_a10_batch_export_requires_authorized_dir_and_hides_trashed() {
        let conn = test_conn();
        let conv = create(&conn, "Batch").unwrap();
        let trashed = create(&conn, "Trashed").unwrap();
        trash(&conn, &trashed.id).unwrap();

        // Relative or missing directories are rejected per-item and write nothing.
        for bad_target in [Some("relative-dir"), Some("json"), None] {
            let bad = batch_action(
                &conn,
                &ConversationBatchInput {
                    request_id: format!("req-bad-{}", crate::repo::new_id()),
                    ids: vec![conv.id.clone()],
                    action: "export".into(),
                    target: bad_target.map(str::to_owned),
                },
            )
            .unwrap();
            assert_eq!(bad.item_results.len(), 1);
            assert!(!bad.item_results[0].ok);
            assert!(!std::path::Path::new("relative-dir").exists());
        }

        // Authorized absolute directory succeeds and writes valid JSON.
        let dir = temp_export_dir("export");
        let ok = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-export-1".into(),
                ids: vec![conv.id.clone()],
                action: "export".into(),
                target: Some(dir.to_string_lossy().into_owned()),
            },
        )
        .unwrap();
        assert_eq!(ok.item_results.len(), 1);
        assert!(ok.item_results[0].ok, "{:?}", ok.item_results);
        let file = dir.join(format!("conversation-{}.json", conv.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect::<String>()));
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("Batch"));
        // Idempotent replay returns cached result with flag.
        let replay = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-export-1".into(),
                ids: vec![conv.id.clone()],
                action: "export".into(),
                target: Some(dir.to_string_lossy().into_owned()),
            },
        )
        .unwrap();
        assert!(replay.idempotent_replay);
        assert_eq!(replay.item_results.len(), 1);

        // Trashed conversation is rejected for archive/tag/export.
        let trashed_res = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-trash-1".into(),
                ids: vec![trashed.id.clone()],
                action: "archive".into(),
                target: None,
            },
        )
        .unwrap();
        assert!(!trashed_res.item_results[0].ok);
        let tag_res = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-trash-2".into(),
                ids: vec![trashed.id.clone()],
                action: "tag".into(),
                target: Some("重点".into()),
            },
        )
        .unwrap();
        assert!(!tag_res.item_results[0].ok);
        let export_trashed = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-trash-3".into(),
                ids: vec![trashed.id.clone()],
                action: "export".into(),
                target: Some(dir.to_string_lossy().into_owned()),
            },
        )
        .unwrap();
        assert!(!export_trashed.item_results[0].ok);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod coverage_conversation_tests {
    use super::*;
    use crate::contract::{ConversationBatchInput, ErrorKind};
    use crate::repo::test_conn;

    fn temp_export_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-conv-{name}-{}",
            crate::repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn batch(
        conn: &Connection,
        request_id: &str,
        ids: Vec<String>,
        action: &str,
        target: Option<&str>,
    ) -> ConversationBatchResult {
        batch_action(
            conn,
            &ConversationBatchInput {
                request_id: request_id.to_owned(),
                ids,
                action: action.to_owned(),
                target: target.map(str::to_owned),
            },
        )
        .unwrap()
    }

    #[test]
    fn tags_move_archive_and_invalid_action_paths_are_covered() {
        let conn = test_conn();
        let conv = create(&conn, "标签会话").unwrap();
        let trashed = create(&conn, "回收会话").unwrap();
        trash(&conn, &trashed.id).unwrap();

        // Blank tag targets abort the batch with validation errors.
        let blank_tag = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-tag-blank".into(),
                ids: vec![conv.id.clone()],
                action: "tag".into(),
                target: Some("   ".into()),
            },
        )
        .unwrap_err();
        assert_eq!(blank_tag.kind, ErrorKind::Invalid);
        let blank_untag = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-untag-blank".into(),
                ids: vec![conv.id.clone()],
                action: "untag".into(),
                target: None,
            },
        )
        .unwrap_err();
        assert_eq!(blank_untag.kind, ErrorKind::Invalid);

        // Successful tag hydrates through get/list (sorted).
        let tagged = batch(&conn, "req-tag-1", vec![conv.id.clone()], "tag", Some("重点"));
        assert!(tagged.item_results[0].ok);
        let tagged2 = batch(&conn, "req-tag-2", vec![conv.id.clone()], "tag", Some("归档"));
        assert!(tagged2.item_results[0].ok);
        let loaded = get(&conn, &conv.id).unwrap();
        assert_eq!(loaded.tags, vec!["归档".to_owned(), "重点".to_owned()]);
        let listed = list(&conn).unwrap();
        assert!(listed.iter().find(|c| c.id == conv.id).unwrap().tags.contains(&"重点".to_owned()));

        // Trashed conversations cannot be tagged/untagged.
        assert!(!batch(&conn, "req-tag-trash", vec![trashed.id.clone()], "tag", Some("x")).item_results[0].ok);
        assert!(!batch(&conn, "req-untag-trash", vec![trashed.id.clone()], "untag", Some("x")).item_results[0].ok);

        // Successful untag removes all matching tags.
        assert!(batch(&conn, "req-untag-1", vec![conv.id.clone()], "untag", Some("重点")).item_results[0].ok);
        assert_eq!(get(&conn, &conv.id).unwrap().tags, vec!["归档".to_owned()]);

        // Move validation branches.
        let project = crate::projects::repo::create(&conn, "项目甲", None, None).unwrap();
        let archived_project = crate::projects::repo::create(&conn, "归档项目", None, None).unwrap();
        conn.execute(
            "UPDATE projects SET archived = 1 WHERE id = ?1",
            [&archived_project.id],
        )
        .unwrap();
        assert!(!batch(&conn, "req-move-missing", vec![conv.id.clone()], "move", Some("missing-project")).item_results[0].ok);
        assert!(!batch(&conn, "req-move-archived", vec![conv.id.clone()], "move", Some(&archived_project.id)).item_results[0].ok);
        assert!(batch(&conn, "req-move-ok", vec![conv.id.clone()], "move", Some(&project.id)).item_results[0].ok);
        assert_eq!(get(&conn, &conv.id).unwrap().project_id.as_deref(), Some(project.id.as_str()));
        assert!(batch(&conn, "req-move-none", vec![conv.id.clone()], "move", None).item_results[0].ok);
        assert_eq!(get(&conn, &conv.id).unwrap().project_id, None);

        // Archive/unarchive item actions.
        assert!(batch(&conn, "req-archive", vec![conv.id.clone()], "archive", None).item_results[0].ok);
        assert!(get(&conn, &conv.id).unwrap().archived);
        assert!(batch(&conn, "req-unarchive", vec![conv.id.clone()], "unarchive", None).item_results[0].ok);
        assert!(!get(&conn, &conv.id).unwrap().archived);

        // Unsupported action is reported per item.
        let invalid = batch(&conn, "req-invalid-action", vec![conv.id.clone()], "explode", None);
        assert!(!invalid.item_results[0].ok);
        assert!(invalid.item_results[0].error.as_deref().unwrap().contains("explode"));
    }

    #[test]
    fn batch_export_edges_and_malformed_cached_replay_are_covered() {
        let conn = test_conn();
        let dir = temp_export_dir("export-edges");

        // Malformed cached result is ignored and overwritten by fresh execution.
        let conv = create(&conn, "缓存损坏").unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO conversation_batch_requests (request_id, action, result_json, created_at)
             VALUES ('bad-cache', 'archive', '{not-json', 1)",
            [],
        )
        .unwrap();
        let rerun = batch(&conn, "bad-cache", vec![conv.id.clone()], "archive", None);
        assert!(!rerun.idempotent_replay);
        assert!(rerun.item_results[0].ok);

        // Empty safe conversation id is rejected for export.
        let weird = create(&conn, "奇怪ID").unwrap();
        conn.execute(
            "UPDATE conversations SET id = '@@' WHERE id = ?1",
            [&weird.id],
        )
        .unwrap();
        let weird_res = batch(
            &conn,
            "req-export-weird",
            vec!["@@".to_owned()],
            "export",
            Some(&dir.to_string_lossy()),
        );
        assert!(!weird_res.item_results[0].ok);
        assert!(weird_res.item_results[0]
            .error
            .as_deref()
            .unwrap()
            .contains("无法用于导出文件名"));

        // Existing directory at the destination file path is rejected.
        let safe_id: String = conv
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let target_file = dir.join(format!("conversation-{safe_id}.json"));
        std::fs::create_dir_all(&target_file).unwrap();
        let dir_res = batch(
            &conn,
            "req-export-dir",
            vec![conv.id.clone()],
            "export",
            Some(&dir.to_string_lossy()),
        );
        assert!(!dir_res.item_results[0].ok);
        assert!(dir_res.item_results[0]
            .error
            .as_deref()
            .unwrap()
            .contains("符号链接或目录"));
        std::fs::remove_dir_all(&target_file).unwrap();

        // Existing symlink at the destination file path is rejected.
        #[cfg(unix)]
        {
            let link_target = dir.join("actual.txt");
            std::fs::write(&link_target, b"keep").unwrap();
            std::os::unix::fs::symlink(&link_target, &target_file).unwrap();
            let link_res = batch(
                &conn,
                "req-export-link",
                vec![conv.id.clone()],
                "export",
                Some(&dir.to_string_lossy()),
            );
            assert!(!link_res.item_results[0].ok);
            assert!(link_res.item_results[0]
                .error
                .as_deref()
                .unwrap()
                .contains("符号链接或目录"));
            let _ = std::fs::remove_file(&target_file);
        }

        // Cached lookup query error propagates.
        let conn2 = test_conn();
        conn2
            .execute_batch("DROP TABLE conversation_batch_requests;")
            .unwrap();
        assert!(batch_action(
            &conn2,
            &ConversationBatchInput {
                request_id: "req-drop".into(),
                ids: vec![],
                action: "archive".into(),
                target: None,
            }
        )
        .is_err());

        // Active conversation query errors for tag/untag propagate from batch_action.
        let conn3 = test_conn();
        conn3
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE conversations;")
            .unwrap();
        assert!(batch_action(
            &conn3,
            &ConversationBatchInput {
                request_id: "req-tag-drop".into(),
                ids: vec!["x".into()],
                action: "tag".into(),
                target: Some("t".into()),
            }
        )
        .is_err());
        assert!(batch_action(
            &conn3,
            &ConversationBatchInput {
                request_id: "req-untag-drop".into(),
                ids: vec!["x".into()],
                action: "untag".into(),
                target: Some("t".into()),
            }
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn direct_update_errors_and_hydration_corruption_are_covered() {
        // create insert failure.
        let conn = test_conn();
        conn.execute_batch(
            "CREATE TRIGGER abort_conv_insert BEFORE INSERT ON conversations
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        assert!(create(&conn, "失败").is_err());

        // set_archived update failure.
        let conn2 = test_conn();
        let conv2 = create(&conn2, "归档失败").unwrap();
        conn2
            .execute_batch(
                "CREATE TRIGGER abort_conv_update BEFORE UPDATE ON conversations
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(set_archived(&conn2, &conv2.id, true).is_err());
        assert!(set_web_search_enabled(&conn2, &conv2.id, false).is_err());

        // Overlong conversation instructions are rejected.
        let err = configure(
            &conn2,
            &conv2.id,
            SystemPromptMode::Append,
            Some(&"x".repeat(crate::repo::settings::MAX_INSTRUCTIONS_CHARS + 1)),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Corrupt tag row fails hydration.
        let conn3 = test_conn();
        let conv3 = create(&conn3, "标签损坏").unwrap();
        conn3
            .execute(
                "INSERT INTO conversation_tags (conversation_id, tag, created_at) VALUES (?1, X'ff', 1)",
                [&conv3.id],
            )
            .unwrap();
        assert!(get(&conn3, &conv3.id).is_err());
    }

    #[test]
    fn batch_archive_update_error_and_create_or_reuse_error_paths_are_covered() {
        // Batch archive update error propagates from batch_action.
        let conn = test_conn();
        let conv = create(&conn, "批归档失败").unwrap();
        conn.execute_batch(
            "CREATE TRIGGER abort_batch_archive BEFORE UPDATE ON conversations
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        let err = batch_action(
            &conn,
            &ConversationBatchInput {
                request_id: "req-archive-fail".into(),
                ids: vec![conv.id.clone()],
                action: "archive".into(),
                target: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);

        // create_or_reuse_empty: missing project.
        let conn2 = test_conn();
        assert_eq!(
            create_or_reuse_empty(&conn2, "新会话", Some("missing-project"))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // create_or_reuse_empty: projects query failure.
        let conn3 = test_conn();
        conn3
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE projects;")
            .unwrap();
        assert!(create_or_reuse_empty(&conn3, "新会话", Some("p")).is_err());

        // create_or_reuse_empty: reusable lookup failures for project and global branches.
        let conn4 = test_conn();
        conn4
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE conversations;")
            .unwrap();
        assert!(create_or_reuse_empty(&conn4, "新会话", None).is_err());

        let conn5 = test_conn();
        let project = crate::projects::repo::create(&conn5, "复用项目", None, None).unwrap();
        conn5
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE conversations;")
            .unwrap();
        assert!(create_or_reuse_empty(&conn5, "新会话", Some(&project.id)).is_err());

        // create_or_reuse_empty: insert failure on new non-default conversation.
        let conn6 = test_conn();
        conn6
            .execute_batch(
                "CREATE TRIGGER abort_reuse_insert BEFORE INSERT ON conversations
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(create_or_reuse_empty(&conn6, "全新标题", None).is_err());
    }

    #[test]
    fn restore_explicit_original_fallback_and_missing_paths_are_covered() {
        let conn = test_conn();
        let project = crate::projects::repo::create(&conn, "恢复目标", None, None).unwrap();

        // Explicit existing fallback project.
        let explicit = create(&conn, "显式恢复").unwrap();
        trash(&conn, &explicit.id).unwrap();
        let restored = restore(&conn, &explicit.id, Some(&project.id)).unwrap();
        assert_eq!(restored.project_id.as_deref(), Some(project.id.as_str()));
        assert_eq!(restored.deleted_at, None);
        assert_eq!(restored.original_project_id, None);

        // Explicit missing fallback project.
        assert_eq!(
            restore(&conn, &explicit.id, Some("missing-project"))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Original project still exists -> restored to it.
        let original = create(&conn, "原项目恢复").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![project.id, original.id],
        )
        .unwrap();
        trash(&conn, &original.id).unwrap();
        let restored_orig = restore(&conn, &original.id, None).unwrap();
        assert_eq!(restored_orig.project_id.as_deref(), Some(project.id.as_str()));

        // Original project deleted -> fallback to unassigned (None).
        let orphan = create(&conn, "原项目已删").unwrap();
        trash(&conn, &orphan.id).unwrap();
        conn.execute(
            "UPDATE conversations SET original_project_id = 'gone-project' WHERE id = ?1",
            [&orphan.id],
        )
        .unwrap();
        let restored_orphan = restore(&conn, &orphan.id, None).unwrap();
        assert_eq!(restored_orphan.project_id, None);
        assert_eq!(restored_orphan.deleted_at, None);
    }

    #[test]
    fn restore_query_errors_batch_move_error_and_export_overwrite_are_covered() {
        // Explicit fallback project lookup SQL error.
        let conn = test_conn();
        let conv = create(&conn, "显式查询失败").unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE projects;")
            .unwrap();
        assert!(restore(&conn, &conv.id, Some("p")).is_err());

        // Original project lookup SQL error.
        let conn2 = test_conn();
        let conv2 = create(&conn2, "原项目查询失败").unwrap();
        conn2
            .execute(
                "UPDATE conversations SET original_project_id = 'orig' WHERE id = ?1",
                [&conv2.id],
            )
            .unwrap();
        conn2
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE projects;")
            .unwrap();
        assert!(restore(&conn2, &conv2.id, None).is_err());

        // Batch move project existence query SQL error.
        let conn3 = test_conn();
        let conv3 = create(&conn3, "移动查询失败").unwrap();
        conn3
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE projects;")
            .unwrap();
        assert!(batch_action(
            &conn3,
            &ConversationBatchInput {
                request_id: "req-move-drop".into(),
                ids: vec![conv3.id.clone()],
                action: "move".into(),
                target: Some("p".into()),
            }
        )
        .is_err());

        // Export overwriting an existing regular file succeeds.
        let conn4 = test_conn();
        let conv4 = create(&conn4, "覆盖导出").unwrap();
        let dir = temp_export_dir("overwrite");
        let first = batch(
            &conn4,
            "req-overwrite-1",
            vec![conv4.id.clone()],
            "export",
            Some(&dir.to_string_lossy()),
        );
        assert!(first.item_results[0].ok);
        let second = batch(
            &conn4,
            "req-overwrite-2",
            vec![conv4.id.clone()],
            "export",
            Some(&dir.to_string_lossy()),
        );
        assert!(second.item_results[0].ok);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
