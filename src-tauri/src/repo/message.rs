//! `messages` table. `usage` and `error` columns hold JSON of `Usage` / `AppError`.

use super::{expect_affected, json_col, map_constraint, new_id, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, AttachedSearchSource, Message, MessageBlock, MessageCursor, MessagePage,
    MessageRole, MessageStatus, SmartFilter, ToolCallSummary, Usage,
};
use rusqlite::{params, Connection, OptionalExtension, Row};

pub const DEFAULT_MESSAGE_PAGE_LIMIT: usize = 100;
pub const MAX_MESSAGE_PAGE_LIMIT: usize = 500;

const COLS: &str =
    "id, conversation_id, role, content, reasoning_content, status, model_id, usage, error, tool_calls, blocks, sources, project_instruction_revision_id, project_instruction_revision, COALESCE(favorite, 0), parent_message_id, variant_id, created_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    let rev: Option<i64> = row.get(13)?;
    let fav_raw: i64 = row.get(14)?;
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: text_enum_col(row, 2)?,
        content: row.get(3)?,
        reasoning_content: row.get(4)?,
        status: text_enum_col(row, 5)?,
        model_id: row.get(6)?,
        usage: json_col(row, 7)?,
        error: json_col::<AppError>(row, 8)?.map(|mut error| { error.message = crate::privacy::redact_diagnostic(&error.message); error }),
        tool_calls: json_col(row, 9)?.unwrap_or_default(),
        blocks: json_col(row, 10)?.unwrap_or_default(),
        sources: json_col(row, 11)?.unwrap_or_default(),
        attachments: Vec::new(),
        project_instruction_revision_id: row.get(12)?,
        project_instruction_revision: rev.and_then(|v| u32::try_from(v).ok()),
        favorite: fav_raw != 0,
        parent_message_id: row.get(15)?,
        variant_id: row.get(16)?,
        created_at: row.get(17)?,
    })
}

fn hydrate_attachments(conn: &Connection, messages: &mut [Message]) -> AppResult<()> {
    if messages.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let mut by_msg = super::asset::list_for_messages(conn, &ids)?;
    for msg in messages {
        if let Some(atts) = by_msg.remove(&msg.id) {
            msg.attachments = atts;
        }
    }
    Ok(())
}

/// Messages of a conversation in chronological order (`created_at`, then `id`).
pub fn list(conn: &Connection, conversation_id: &str) -> AppResult<Vec<Message>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([conversation_id], from_row)?;
    let mut messages: Vec<Message> = rows.collect::<rusqlite::Result<_>>()?;
    hydrate_attachments(conn, &mut messages)?;
    Ok(messages)
}

fn clamp_page_limit(limit: usize) -> usize {
    if limit == 0 {
        DEFAULT_MESSAGE_PAGE_LIMIT
    } else {
        limit.min(MAX_MESSAGE_PAGE_LIMIT)
    }
}

fn cursor_of(m: &Message) -> MessageCursor {
    MessageCursor {
        created_at: m.created_at,
        id: m.id.clone(),
    }
}

/// Keyset-paginated read of the latest `limit` messages (when `before` is `None`) or up to
/// `limit` older messages strictly before `(before.created_at, before.id)`.
/// Results are returned in chronological ascending order (`created_at ASC, id ASC`), with
/// attachments hydrated ONLY for the messages in this page.
pub fn list_page_before(
    conn: &Connection,
    conversation_id: &str,
    before: Option<&MessageCursor>,
    limit: usize,
) -> AppResult<MessagePage> {
    let effective = clamp_page_limit(limit);
    let fetch_limit = (effective + 1) as i64;
    let mut rows: Vec<Message> = match before {
        None => {
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLS} FROM messages
                 WHERE conversation_id = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2"
            ))?;
            let collected = stmt
                .query_map(params![conversation_id, fetch_limit], from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            collected
        }
        Some(cursor) => {
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLS} FROM messages
                 WHERE conversation_id = ?1
                   AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?4"
            ))?;
            let collected = stmt
                .query_map(
                    params![conversation_id, cursor.created_at, cursor.id, fetch_limit],
                    from_row,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            collected
        }
    };
    let has_older = rows.len() > effective;
    if has_older {
        rows.truncate(effective);
    }
    rows.reverse();
    hydrate_attachments(conn, &mut rows)?;
    let oldest_cursor = rows.first().map(cursor_of);
    let newest_cursor = rows.last().map(cursor_of);
    Ok(MessagePage {
        messages: rows,
        has_older,
        has_newer: before.is_some(),
        oldest_cursor,
        newest_cursor,
    })
}

/// Keyset-paginated read of up to `limit` newer messages strictly after `(after.created_at, after.id)`.
/// Results are returned in chronological ascending order, with attachments hydrated ONLY for this page.
pub fn list_page_after(
    conn: &Connection,
    conversation_id: &str,
    after: &MessageCursor,
    limit: usize,
) -> AppResult<MessagePage> {
    let effective = clamp_page_limit(limit);
    let fetch_limit = (effective + 1) as i64;
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages
         WHERE conversation_id = ?1
           AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))
         ORDER BY created_at ASC, id ASC
         LIMIT ?4"
    ))?;
    let mut rows: Vec<Message> = stmt
        .query_map(
            params![conversation_id, after.created_at, after.id, fetch_limit],
            from_row,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let has_newer = rows.len() > effective;
    if has_newer {
        rows.truncate(effective);
    }
    hydrate_attachments(conn, &mut rows)?;
    let oldest_cursor = rows.first().map(cursor_of);
    let newest_cursor = rows.last().map(cursor_of);
    Ok(MessagePage {
        messages: rows,
        has_older: true,
        has_newer,
        oldest_cursor,
        newest_cursor,
    })
}

/// Loads a focused chronological window around `target_message_id` inside `conversation_id`
/// (`before_limit` older messages + target + `after_limit` newer messages), hydrating
/// attachments ONLY for messages in the returned window.
pub fn list_page_around(
    conn: &Connection,
    conversation_id: &str,
    target_message_id: &str,
    before_limit: usize,
    after_limit: usize,
) -> AppResult<MessagePage> {
    let target: Message = conn
        .query_row(
            &format!("SELECT {COLS} FROM messages WHERE id = ?1 AND conversation_id = ?2"),
            params![target_message_id, conversation_id],
            from_row,
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("目标消息不存在或已被删除"))?;

    let eff_before = before_limit.min(MAX_MESSAGE_PAGE_LIMIT);
    let eff_after = after_limit.min(MAX_MESSAGE_PAGE_LIMIT);

    let mut older_stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages
         WHERE conversation_id = ?1
           AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
         ORDER BY created_at DESC, id DESC
         LIMIT ?4"
    ))?;
    let mut older: Vec<Message> = older_stmt
        .query_map(
            params![
                conversation_id,
                target.created_at,
                target.id,
                (eff_before + 1) as i64
            ],
            from_row,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let has_older = older.len() > eff_before;
    if has_older {
        older.truncate(eff_before);
    }
    older.reverse();

    let mut newer_stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages
         WHERE conversation_id = ?1
           AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))
         ORDER BY created_at ASC, id ASC
         LIMIT ?4"
    ))?;
    let mut newer: Vec<Message> = newer_stmt
        .query_map(
            params![
                conversation_id,
                target.created_at,
                target.id,
                (eff_after + 1) as i64
            ],
            from_row,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let has_newer = newer.len() > eff_after;
    if has_newer {
        newer.truncate(eff_after);
    }

    let mut combined = Vec::with_capacity(older.len() + 1 + newer.len());
    combined.extend(older);
    combined.push(target);
    combined.extend(newer);
    hydrate_attachments(conn, &mut combined)?;

    let oldest_cursor = combined.first().map(cursor_of);
    let newest_cursor = combined.last().map(cursor_of);
    Ok(MessagePage {
        messages: combined,
        has_older,
        has_newer,
        oldest_cursor,
        newest_cursor,
    })
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Message> {
    let mut msg: Message = conn.query_row(
        &format!("SELECT {COLS} FROM messages WHERE id = ?1"),
        [id],
        from_row,
    )?;
    msg.attachments = super::asset::list_for_message(conn, &msg.id)?;
    Ok(msg)
}

/// Inserts a new message with a fresh id and `created_at = now`.
pub fn insert(
    conn: &Connection,
    conversation_id: &str,
    role: MessageRole,
    content: &str,
    status: MessageStatus,
    model_id: Option<&str>,
) -> AppResult<Message> {
    insert_with_sources(conn, conversation_id, role, content, status, model_id, &[])
}

pub fn insert_with_sources(
    conn: &Connection,
    conversation_id: &str,
    role: MessageRole,
    content: &str,
    status: MessageStatus,
    model_id: Option<&str>,
    sources: &[AttachedSearchSource],
) -> AppResult<Message> {
    let sources_json = if sources.is_empty() {
        None
    } else {
        Some(serde_json::to_string(sources)?)
    };
    let msg = Message {
        id: new_id(),
        conversation_id: conversation_id.to_owned(),
        role,
        content: content.to_owned(),
        reasoning_content: None,
        status,
        model_id: model_id.map(str::to_owned),
        usage: None,
        error: None,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        sources: sources.to_vec(),
        attachments: Vec::new(),
        project_instruction_revision_id: None,
        project_instruction_revision: None,
        favorite: false,
        parent_message_id: None,
        variant_id: None,
        created_at: now_ms(),
    };
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, status, model_id, sources, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            msg.id,
            msg.conversation_id,
            msg.role.as_str(),
            msg.content,
            msg.status.as_str(),
            msg.model_id,
            sources_json,
            msg.created_at
        ],
    )
    .map_err(|e| {
        map_constraint(
            e,
            &format!("conversation {conversation_id}"),
            "duplicate message id",
        )
    })?;
    Ok(msg)
}

/// Replaces the content (used for throttled streaming writes).
pub fn update_content(
    conn: &Connection,
    id: &str,
    content: &str,
    status: MessageStatus,
) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE messages SET content = ?1, status = ?2 WHERE id = ?3",
        params![content, status.as_str(), id],
    )?;
    expect_affected(n, "message", id)
}

/// Replaces content, optional reasoning text, and optional timeline blocks.
pub fn update_content_and_reasoning(
    conn: &Connection,
    id: &str,
    content: &str,
    reasoning_content: Option<&str>,
    blocks: &[MessageBlock],
    status: MessageStatus,
) -> AppResult<()> {
    let reasoning = reasoning_content.filter(|s| !s.is_empty());
    let blocks_json = if blocks.is_empty() {
        None
    } else {
        Some(serde_json::to_string(blocks)?)
    };
    let n = conn.execute(
        "UPDATE messages SET content = ?1, reasoning_content = ?2, blocks = ?3, status = ?4 WHERE id = ?5",
        params![content, reasoning, blocks_json, status.as_str(), id],
    )?;
    expect_affected(n, "message", id)
}

/// Final write when a stream ends: status plus optional usage / error.
/// `None` clears the corresponding column.
pub fn finish(
    conn: &Connection,
    id: &str,
    status: MessageStatus,
    usage: Option<&Usage>,
    error: Option<&AppError>,
) -> AppResult<()> {
    let usage = usage.map(serde_json::to_string).transpose()?;
    let error = error.map(serde_json::to_string).transpose()?;
    let n = conn.execute(
        "UPDATE messages SET status = ?1, usage = ?2, error = ?3 WHERE id = ?4",
        params![status.as_str(), usage, error, id],
    )?;
    expect_affected(n, "message", id)
}

pub fn update_tool_calls(conn: &Connection, id: &str, calls: &[ToolCallSummary]) -> AppResult<()> {
    let serialized = serde_json::to_string(calls)?;
    let affected = conn.execute(
        "UPDATE messages SET tool_calls = ?1 WHERE id = ?2",
        params![serialized, id],
    )?;
    expect_affected(affected, "message", id)
}

pub fn set_project_instruction_ref(
    conn: &Connection,
    id: &str,
    revision_id: Option<&str>,
    revision: Option<u32>,
) -> AppResult<()> {
    let affected = conn.execute(
        "UPDATE messages SET project_instruction_revision_id = ?1, project_instruction_revision = ?2 WHERE id = ?3",
        params![revision_id, revision.map(i64::from), id],
    )?;
    expect_affected(affected, "message", id)
}

/// Persists the serialized targeted-edit reference on a user message so a later
/// retry of its assistant reply can re-apply the same edit target. Internal to
/// the backend: the value is never part of the `Message` contract.
pub fn set_edit_target_json(conn: &Connection, id: &str, value: Option<&str>) -> AppResult<()> {
    let affected = conn.execute(
        "UPDATE messages SET edit_target_json = ?1 WHERE id = ?2",
        params![value, id],
    )?;
    expect_affected(affected, "message", id)
}

pub fn get_edit_target_json(conn: &Connection, id: &str) -> AppResult<Option<String>> {
    Ok(conn.query_row(
        "SELECT edit_target_json FROM messages WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?)
}

/// Inserts a new message with a fresh id and `created_at = max(now, min_created_at)`.
pub fn insert_at_min_ts(
    conn: &Connection,
    conversation_id: &str,
    role: MessageRole,
    content: &str,
    status: MessageStatus,
    model_id: Option<&str>,
    min_created_at: i64,
) -> AppResult<Message> {
    let msg = Message {
        id: new_id(),
        conversation_id: conversation_id.to_owned(),
        role,
        content: content.to_owned(),
        reasoning_content: None,
        status,
        model_id: model_id.map(str::to_owned),
        usage: None,
        error: None,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        sources: Vec::new(),
        attachments: Vec::new(),
        project_instruction_revision_id: None,
        project_instruction_revision: None,
        favorite: false,
        parent_message_id: None,
        variant_id: None,
        created_at: now_ms().max(min_created_at),
    };
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, status, model_id, sources, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
        params![
            msg.id,
            msg.conversation_id,
            msg.role.as_str(),
            msg.content,
            msg.status.as_str(),
            msg.model_id,
            msg.created_at
        ],
    )
    .map_err(|e| {
        map_constraint(
            e,
            &format!("conversation {conversation_id}"),
            "duplicate message id",
        )
    })?;
    Ok(msg)
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
    expect_affected(n, "message", id)
}

pub fn delete_many(conn: &Connection, ids: &[String]) -> AppResult<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut total_affected = 0usize;
    for chunk in ids.chunks(super::asset::SQL_IN_CHUNK_SIZE) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("DELETE FROM messages WHERE id IN ({placeholders})");
        total_affected +=
            conn.execute(&sql, rusqlite::params_from_iter(chunk.iter().map(String::as_str)))?;
    }
    Ok(total_affected)
}

/// Marks or unmarks a message as favorite (A09).
pub fn set_parent_message_id(conn: &Connection, message_id: &str, parent_message_id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE messages SET parent_message_id = ?1 WHERE id = ?2",
        params![parent_message_id, message_id],
    )?;
    Ok(())
}

pub fn set_favorite(conn: &Connection, message_id: &str, favorite: bool) -> AppResult<Message> {
    let n = conn.execute(
        "UPDATE messages SET favorite = ?1 WHERE id = ?2",
        params![if favorite { 1i64 } else { 0i64 }, message_id],
    )?;
    expect_affected(n, "message", message_id)?;
    get(conn, message_id)
}

pub fn list_favorites(conn: &Connection, project_id: Option<&str>) -> AppResult<Vec<Message>> {
    let mut messages: Vec<Message> = match project_id {
        Some(pid) => {
            let mut stmt = conn.prepare(&format!(
                "SELECT m.id, m.conversation_id, m.role, m.content, m.reasoning_content, m.status, m.model_id,
                        m.usage, m.error, m.tool_calls, m.blocks, m.sources,
                        m.project_instruction_revision_id, m.project_instruction_revision,
                        COALESCE(m.favorite, 0), m.parent_message_id, m.variant_id, m.created_at
                 FROM messages m
                 JOIN conversations c ON c.id = m.conversation_id
                 WHERE COALESCE(m.favorite, 0) = 1
                   AND c.deleted_at IS NULL
                   AND c.project_id = ?1
                 ORDER BY m.created_at DESC, m.id DESC"
            ))?;
            let rows = stmt.query_map([pid], from_row)?;
            rows.collect::<rusqlite::Result<_>>()?
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.conversation_id, m.role, m.content, m.reasoning_content, m.status, m.model_id,
                        m.usage, m.error, m.tool_calls, m.blocks, m.sources,
                        m.project_instruction_revision_id, m.project_instruction_revision,
                        COALESCE(m.favorite, 0), m.parent_message_id, m.variant_id, m.created_at
                 FROM messages m
                 JOIN conversations c ON c.id = m.conversation_id
                 WHERE COALESCE(m.favorite, 0) = 1
                   AND c.deleted_at IS NULL
                 ORDER BY m.created_at DESC, m.id DESC",
            )?;
            let rows = stmt.query_map([], from_row)?;
            rows.collect::<rusqlite::Result<_>>()?
        }
    };
    hydrate_attachments(conn, &mut messages)?;
    Ok(messages)
}

pub fn smart_filter_list(conn: &Connection, project_id: Option<&str>) -> AppResult<Vec<SmartFilter>> {
    let mut out = Vec::new();
    match project_id {
        Some(pid) => {
            let mut stmt = conn.prepare(
                "SELECT id, name, project_id, filter_ast, created_at, updated_at
                 FROM smart_filters
                 WHERE project_id = ?1
                 ORDER BY updated_at DESC, id DESC",
            )?;
            let rows = stmt.query_map([pid], |r| {
                let raw: String = r.get(3)?;
                let ast: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::json!({}));
                Ok(SmartFilter {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    project_id: r.get(2)?,
                    filter_ast: ast,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })?;
            for item in rows {
                out.push(item?);
            }
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT id, name, project_id, filter_ast, created_at, updated_at
                 FROM smart_filters
                 ORDER BY updated_at DESC, id DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                let raw: String = r.get(3)?;
                let ast: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::json!({}));
                Ok(SmartFilter {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    project_id: r.get(2)?,
                    filter_ast: ast,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })?;
            for item in rows {
                out.push(item?);
            }
        }
    }
    Ok(out)
}

pub fn smart_filter_save(
    conn: &Connection,
    id: Option<&str>,
    name: &str,
    project_id: Option<&str>,
    filter_ast: &serde_json::Value,
) -> AppResult<SmartFilter> {
    let clean_name = name.trim();
    if clean_name.is_empty() || clean_name.chars().count() > 80 {
        return Err(AppError::invalid("智能筛选名称须为 1–80 个字符"));
    }
    let now = now_ms();
    let filter_id = id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(new_id);
    let ast_json = serde_json::to_string(filter_ast)?;
    conn.execute(
        "INSERT INTO smart_filters (id, name, project_id, filter_ast, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, project_id = excluded.project_id,
                                       filter_ast = excluded.filter_ast, updated_at = excluded.updated_at",
        params![filter_id, clean_name, project_id, ast_json, now],
    )?;
    Ok(SmartFilter {
        id: filter_id,
        name: clean_name.to_owned(),
        project_id: project_id.map(ToOwned::to_owned),
        filter_ast: filter_ast.clone(),
        created_at: now,
        updated_at: now,
    })
}

pub fn smart_filter_delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM smart_filters WHERE id = ?1", [id])?;
    expect_affected(n, "smart_filter", id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn insert_get_list_chronological() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let u = insert(
            &conn,
            &c.id,
            MessageRole::User,
            "hello",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let a = insert(
            &conn,
            &c.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Pending,
            Some("m1"),
        )
        .unwrap();
        assert_eq!(get(&conn, &u.id).unwrap(), u);
        assert_eq!(get(&conn, &a.id).unwrap(), a);
        assert_eq!(a.model_id.as_deref(), Some("m1"));
        assert_eq!(list(&conn, &c.id).unwrap(), vec![u.clone(), a.clone()]);

        // created_at dominates id ordering.
        conn.execute("UPDATE messages SET created_at = 1 WHERE id = ?1", [&a.id])
            .unwrap();
        let ids: Vec<_> = list(&conn, &c.id)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec![a.id.clone(), u.id.clone()]);
        assert!(list(&conn, "missing").unwrap().is_empty());
    }

    #[test]
    fn insert_into_missing_conversation_is_not_found() {
        let conn = test_conn();
        let e = insert(
            &conn,
            "nope",
            MessageRole::User,
            "x",
            MessageStatus::Done,
            None,
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
    }

    #[test]
    fn update_and_finish_round_trip_json() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let a = insert(
            &conn,
            &c.id,
            MessageRole::Assistant,
            "",
            MessageStatus::Pending,
            None,
        )
        .unwrap();

        update_content(&conn, &a.id, "partial", MessageStatus::Streaming).unwrap();
        let m = get(&conn, &a.id).unwrap();
        assert_eq!(
            (m.content.as_str(), m.status),
            ("partial", MessageStatus::Streaming)
        );

        let usage = Usage {
            input_tokens: 12,
            output_tokens: 34,
            reasoning_tokens: Some(10),
            duration_ms: Some(1500),
            tps: Some(22.7),
        };
        let blocks = vec![
            MessageBlock::Thinking {
                text: "step 1".into(),
            },
            MessageBlock::Text {
                text: "partial".into(),
            },
        ];
        update_content_and_reasoning(
            &conn,
            &a.id,
            "partial",
            Some("step 1"),
            &blocks,
            MessageStatus::Streaming,
        )
        .unwrap();
        let m = get(&conn, &a.id).unwrap();
        assert_eq!(m.reasoning_content.as_deref(), Some("step 1"));
        assert_eq!(m.blocks, blocks);
        finish(&conn, &a.id, MessageStatus::Done, Some(&usage), None).unwrap();
        let m = get(&conn, &a.id).unwrap();
        assert_eq!(m.status, MessageStatus::Done);
        assert_eq!(m.usage, Some(usage));
        assert_eq!(m.error, None);

        let err = AppError::new(ErrorKind::RateLimit, "slow down");
        finish(&conn, &a.id, MessageStatus::Error, None, Some(&err)).unwrap();
        let m = get(&conn, &a.id).unwrap();
        assert_eq!(m.status, MessageStatus::Error);
        assert_eq!(m.usage, None);
        assert_eq!(m.error, Some(err));
        let summary = ToolCallSummary {
            call_id: "call-1".into(),
            tool_name: "artifact.create".into(),
            tool_display_name: None,
            status: crate::contract::ToolCallStatus::Completed,
            summary: "已创建 Markdown 作品「Plan」".into(),
            side_effect_committed: true,
            outcome_uncertain: false,
            artifact_id: Some("artifact-1".into()),
            artifact_version_id: Some("version-1".into()),
            artifact_title: Some("Plan".into()),
            artifact_type: Some(crate::contract::ArtifactType::Markdown),
            artifact_operation: Some("create".into()),
            compute_result: None,
        };
        update_tool_calls(&conn, &a.id, std::slice::from_ref(&summary)).unwrap();
        assert_eq!(get(&conn, &a.id).unwrap().tool_calls, vec![summary]);

        let raw: String = conn
            .query_row("SELECT error FROM messages WHERE id = ?1", [&a.id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(raw, r#"{"kind":"rateLimit","message":"slow down"}"#);

        assert_eq!(
            update_content(&conn, "x", "", MessageStatus::Done)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            finish(&conn, "x", MessageStatus::Done, None, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn delete_message() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let m = insert(
            &conn,
            &c.id,
            MessageRole::User,
            "x",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        delete(&conn, &m.id).unwrap();
        assert_eq!(get(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn edit_target_json_round_trips_and_clears() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let u = insert(
            &conn,
            &c.id,
            MessageRole::User,
            "改一下第二段",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        // Absent by default and absent from the public Message contract.
        assert_eq!(get_edit_target_json(&conn, &u.id).unwrap(), None);
        assert_eq!(get(&conn, &u.id).unwrap(), u);

        let raw = r#"{"artifactId":"a1","versionId":"v1"}"#;
        set_edit_target_json(&conn, &u.id, Some(raw)).unwrap();
        assert_eq!(
            get_edit_target_json(&conn, &u.id).unwrap().as_deref(),
            Some(raw)
        );
        // Still omitted from the returned Message value.
        assert_eq!(get(&conn, &u.id).unwrap(), u);

        set_edit_target_json(&conn, &u.id, None).unwrap();
        assert_eq!(get_edit_target_json(&conn, &u.id).unwrap(), None);

        assert_eq!(
            set_edit_target_json(&conn, "missing", Some(raw))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn list_propagates_attachment_query_error_and_delete_many_chunks() {
        use crate::contract::{AssetKind, AssetParseStatus};
        use crate::repo::asset::{upsert_by_sha256, UpsertAssetInput};
        use rusqlite::ffi;

        let conn = test_conn();
        let c = conversation::create(&conn, "att-err").unwrap();
        let m1 = insert(&conn, &c.id, MessageRole::User, "m1", MessageStatus::Done, None).unwrap();
        let sha = format!("{:064x}", 777);
        let asset = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: "a.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 10,
                relative_path: "assets/a.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        // Insert corrupt BLOB into local_label so attachment hydration fails with InvalidColumnType.
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES ('bad-ma', ?1, ?2, X'ff', NULL, 1, 100)",
            params![m1.id, asset.id],
        )
        .unwrap();
        assert!(list(&conn, &c.id).is_err());
        assert!(get(&conn, &m1.id).is_err());

        // Verify delete_many chunks cleanly over classic 999 SQLite variable limit
        let c2 = conversation::create(&conn, "del-many").unwrap();
        let mut ids = Vec::with_capacity(1050);
        {
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..1050usize {
                let id = format!("dm-{i:04}");
                tx.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                     VALUES (?1, ?2, 'user', 'x', 'done', ?3)",
                    params![id, c2.id, i as i64],
                )
                .unwrap();
                ids.push(id);
            }
            tx.commit().unwrap();
        }
        let prev_limit = unsafe { ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, 999) };
        let deleted = delete_many(&conn, &ids).unwrap();
        unsafe {
            ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, prev_limit);
        }
        assert_eq!(deleted, 1050);
        assert!(list(&conn, &c2.id).unwrap().is_empty());
    }

    #[test]
    fn cursor_pagination_handles_same_timestamps_concurrent_inserts_and_around_jump() {
        let conn = test_conn();
        let c = conversation::create(&conn, "paged").unwrap();
        let other = conversation::create(&conn, "other").unwrap();

        // Insert 25 messages with heavy timestamp ties (5 groups of 5 identical created_at).
        let mut expected_ids = Vec::new();
        for i in 0..25usize {
            let id = format!("m-{i:03}");
            let ts = 1_000 + ((i / 5) as i64) * 100;
            conn.execute(
                "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                 VALUES (?1, ?2, 'user', ?3, 'done', ?4)",
                params![id, c.id, format!("msg {i}"), ts],
            )
            .unwrap();
            expected_ids.push(id);
        }
        let other_msg = insert(&conn, &other.id, MessageRole::User, "other", MessageStatus::Done, None).unwrap();

        // Walk backward page by page (limit=7 crosses identical timestamp boundaries!)
        let mut walked_rev_pages: Vec<Vec<String>> = Vec::new();
        let mut cursor: Option<MessageCursor> = None;
        loop {
            let page = list_page_before(&conn, &c.id, cursor.as_ref(), 7).unwrap();
            if walked_rev_pages.is_empty() {
                assert!(!page.has_newer);
            }
            // Insert a brand-new message concurrently AFTER fetching page 1; must NOT cause duplicates or skips while walking older pages!
            if walked_rev_pages.len() == 1 {
                conn.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                     VALUES ('m-999', ?1, 'user', 'concurrent new', 'done', 9999)",
                    params![c.id],
                )
                .unwrap();
            }
            walked_rev_pages.push(page.messages.iter().map(|m| m.id.clone()).collect());
            if !page.has_older {
                break;
            }
            cursor = page.oldest_cursor;
            assert!(cursor.is_some());
        }

        // Reassemble oldest-to-newest and assert exact 1:1 match with original 25 IDs (no duplicates, no missing)
        walked_rev_pages.reverse();
        let reassembled: Vec<String> = walked_rev_pages.into_iter().flatten().collect();
        assert_eq!(reassembled, expected_ids);

        // Jump around message m-012 (middle) with before=3, after=3 -> 7 messages [m-009..=m-015]
        let around = list_page_around(&conn, &c.id, "m-012", 3, 3).unwrap();
        assert_eq!(
            around.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m-009", "m-010", "m-011", "m-012", "m-013", "m-014", "m-015"]
        );
        assert!(around.has_older);
        assert!(around.has_newer);

        // Page forward from around.newest_cursor until reaching the live tail (including concurrent m-999!)
        let mut forward_ids: Vec<String> = around.messages.iter().map(|m| m.id.clone()).collect();
        let mut next_cursor = around.newest_cursor.clone();
        loop {
            let next_page = list_page_after(&conn, &c.id, next_cursor.as_ref().unwrap(), 5).unwrap();
            forward_ids.extend(next_page.messages.iter().map(|m| m.id.clone()));
            if !next_page.has_newer {
                break;
            }
            next_cursor = next_page.newest_cursor;
        }
        let mut expected_from_9: Vec<String> = expected_ids[9..].to_vec();
        expected_from_9.push("m-999".to_owned());
        assert_eq!(forward_ids, expected_from_9);

        // Deleted or cross-conversation target returns NotFound cleanly
        assert_eq!(
            list_page_around(&conn, &c.id, "deleted-msg-id", 5, 5).unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            list_page_around(&conn, &c.id, &other_msg.id, 5, 5).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn pagination_default_limit_lifecycle_helpers_and_corrupt_row_errors() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "edge").unwrap();
        let m1 = insert(&conn, &conv.id, MessageRole::User, "one", MessageStatus::Done, None).unwrap();
        let m2 = insert(&conn, &conv.id, MessageRole::Assistant, "two", MessageStatus::Done, None).unwrap();
        conn.execute("UPDATE messages SET created_at = 10 WHERE id = ?1", [&m1.id]).unwrap();
        conn.execute("UPDATE messages SET created_at = 20 WHERE id = ?1", [&m2.id]).unwrap();

        // limit == 0 uses DEFAULT_MESSAGE_PAGE_LIMIT.
        let default_limit = list_page_before(&conn, &conv.id, None, 0).unwrap();
        assert_eq!(default_limit.messages.len(), 2);
        assert!(!default_limit.has_older);
        let clamped = list_page_before(&conn, &conv.id, None, MAX_MESSAGE_PAGE_LIMIT + 10).unwrap();
        assert_eq!(clamped.messages.len(), 2);

        let future = now_ms() + 10_000;
        let inserted = insert_at_min_ts(
            &conn,
            &conv.id,
            MessageRole::User,
            "future",
            MessageStatus::Done,
            Some("m"),
            future,
        )
        .unwrap();
        assert_eq!(inserted.created_at, future);
        let inserted_past = insert_at_min_ts(
            &conn,
            &conv.id,
            MessageRole::User,
            "past",
            MessageStatus::Done,
            None,
            1,
        )
        .unwrap();
        assert!(inserted_past.created_at >= 1);
        assert_eq!(
            insert_at_min_ts(
                &conn,
                "missing-conversation",
                MessageRole::User,
                "x",
                MessageStatus::Done,
                None,
                1,
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            get_edit_target_json(&conn, "missing-message")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(delete_many(&conn, &[]).unwrap(), 0);
        assert_eq!(delete_many(&conn, &["missing-id".to_owned()]).unwrap(), 0);

        let insert_corrupt = |conv_id: &str, id: &str, ts: i64| {
            conn.execute(
                "INSERT INTO messages (id, conversation_id, role, content, status, created_at, usage)
                 VALUES (?1, ?2, 'user', 'x', 'done', ?3, '{bad-json')",
                params![id, conv_id, ts],
            )
            .unwrap();
        };

        // Corrupt latest row fails list_page_before (no cursor).
        let c1 = conversation::create(&conn, "c1").unwrap();
        insert_corrupt(&c1.id, "bad-1", 10);
        assert!(list_page_before(&conn, &c1.id, None, 5).is_err());
        // Cursor path query fails collecting the same corrupt row.
        let earlier = MessageCursor {
            created_at: 20,
            id: "zzz".into(),
        };
        assert!(list_page_before(&conn, &c1.id, Some(&earlier), 5).is_err());
        let before_all = MessageCursor {
            created_at: 5,
            id: "aaa".into(),
        };
        assert!(list_page_after(&conn, &c1.id, &before_all, 5).is_err());

        // Corrupt older row fails list_page_around's older query.
        let c2 = conversation::create(&conn, "c2").unwrap();
        insert_corrupt(&c2.id, "bad-old", 10);
        let target_old = insert(
            &conn,
            &c2.id,
            MessageRole::User,
            "target",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET created_at = 20 WHERE id = ?1",
            [&target_old.id],
        )
        .unwrap();
        assert!(list_page_around(&conn, &c2.id, &target_old.id, 5, 5).is_err());

        // Corrupt newer row fails list_page_around's newer query.
        let c3 = conversation::create(&conn, "c3").unwrap();
        let target_new = insert(
            &conn,
            &c3.id,
            MessageRole::User,
            "target",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET created_at = 10 WHERE id = ?1",
            [&target_new.id],
        )
        .unwrap();
        insert_corrupt(&c3.id, "bad-new", 20);
        assert!(list_page_around(&conn, &c3.id, &target_new.id, 5, 5).is_err());
    }
}

#[cfg(test)]
mod a09 {
    use super::*;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn regression_message_insert_and_get_preserves_content() {
        let conn = test_conn();
        let c = conversation::create(&conn, "收藏回归").unwrap();
        let m = insert(&conn, &c.id, MessageRole::Assistant, "重点结论", MessageStatus::Done, None).unwrap();
        assert_eq!(get(&conn, &m.id).unwrap().content, "重点结论");
    }

    #[test]
    fn gap_message_favorite_column_and_smart_filters_table() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(messages)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "favorite"),
            "RA09 gap: messages 表缺少 favorite 收藏列，实际列为 {cols:?}"
        );
        let filters_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='smart_filters')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            filters_table,
            "RA09 gap: 缺少 smart_filters 表保存项目+标签+收藏交集 filterAst"
        );
    }
}

#[cfg(test)]
mod b02 {
    use crate::repo::test_conn;

    #[test]
    fn gap_message_branching_parent_and_variant_columns() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(messages)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "parent_message_id") && cols.iter().any(|c| c == "variant_id"),
            "RB02 gap: messages 表缺少 parent_message_id / variant_id 字段以支持分支兄弟回复与路径隔离续聊，实际列为 {cols:?}"
        );
    }
}

#[cfg(test)]
mod coverage_message_tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn favorite_update_error_and_smart_filter_none_branch_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "favorites").unwrap();
        let msg = insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER abort_favorite BEFORE UPDATE ON messages
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        assert!(set_favorite(&conn, &msg.id, true).is_err());
        conn.execute_batch("DROP TRIGGER abort_favorite").unwrap();
        assert!(set_favorite(&conn, &msg.id, true).unwrap().favorite);

        let conn2 = test_conn();
        // Empty global smart filter list.
        assert!(smart_filter_list(&conn2, None).unwrap().is_empty());

        // Valid row in the None branch.
        let saved = smart_filter_save(
            &conn2,
            None,
            "全局筛选",
            None,
            &serde_json::json!({"any": ["alpha"]}),
        )
        .unwrap();
        let listed = smart_filter_list(&conn2, None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);
        assert_eq!(listed[0].filter_ast, serde_json::json!({"any": ["alpha"]}));

        // Malformed JSON falls back to an empty object.
        conn2
            .execute(
                "UPDATE smart_filters SET filter_ast = '{bad' WHERE id = ?1",
                [&saved.id],
            )
            .unwrap();
        let fallback = smart_filter_list(&conn2, None).unwrap();
        assert_eq!(fallback[0].filter_ast, serde_json::json!({}));

        // Corrupt non-text column propagates a query/collect error.
        conn2
            .execute(
                "UPDATE smart_filters SET filter_ast = X'ff' WHERE id = ?1",
                [&saved.id],
            )
            .unwrap();
        assert!(smart_filter_list(&conn2, None).is_err());

        // Name validation bounds.
        assert_eq!(
            smart_filter_save(&conn2, None, "   ", None, &serde_json::json!({}))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            smart_filter_save(
                &conn2,
                None,
                &"a".repeat(81),
                None,
                &serde_json::json!({})
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
    }
}
