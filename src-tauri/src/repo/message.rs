//! `messages` table. `usage` and `error` columns hold JSON of `Usage` / `AppError`.

use super::{expect_affected, json_col, map_constraint, new_id, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, AttachedSearchSource, Message, MessageBlock, MessageRole, MessageStatus,
    ToolCallSummary, Usage,
};
use rusqlite::{params, Connection, Row};

const COLS: &str =
    "id, conversation_id, role, content, reasoning_content, status, model_id, usage, error, tool_calls, blocks, sources, project_instruction_revision_id, project_instruction_revision, created_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    let rev: Option<i64> = row.get(13)?;
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: text_enum_col(row, 2)?,
        content: row.get(3)?,
        reasoning_content: row.get(4)?,
        status: text_enum_col(row, 5)?,
        model_id: row.get(6)?,
        usage: json_col(row, 7)?,
        error: json_col(row, 8)?,
        tool_calls: json_col(row, 9)?.unwrap_or_default(),
        blocks: json_col(row, 10)?.unwrap_or_default(),
        sources: json_col(row, 11)?.unwrap_or_default(),
        attachments: Vec::new(),
        project_instruction_revision_id: row.get(12)?,
        project_instruction_revision: rev.and_then(|v| u32::try_from(v).ok()),
        created_at: row.get(14)?,
    })
}

/// Messages of a conversation in chronological order (`created_at`, then `id`).
pub fn list(conn: &Connection, conversation_id: &str) -> AppResult<Vec<Message>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([conversation_id], from_row)?;
    let mut messages: Vec<Message> = rows.collect::<rusqlite::Result<_>>()?;
    if !messages.is_empty() {
        let ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
        if let Ok(mut by_msg) = super::asset::list_for_messages(conn, &ids) {
            for msg in &mut messages {
                if let Some(atts) = by_msg.remove(&msg.id) {
                    msg.attachments = atts;
                }
            }
        }
    }
    Ok(messages)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Message> {
    let mut msg: Message = conn.query_row(
        &format!("SELECT {COLS} FROM messages WHERE id = ?1"),
        [id],
        from_row,
    )?;
    if let Ok(atts) = super::asset::list_for_message(conn, &msg.id) {
        msg.attachments = atts;
    }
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
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("DELETE FROM messages WHERE id IN ({placeholders})");
    let affected = conn.execute(&sql, rusqlite::params_from_iter(ids.iter().map(String::as_str)))?;
    Ok(affected)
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
}
