//! `messages` table. `usage` and `error` columns hold JSON of `Usage` / `AppError`.

use super::{expect_affected, json_col, map_constraint, new_id, now_ms, text_enum_col};
use crate::contract::{AppError, AppResult, Message, MessageRole, MessageStatus, Usage};
use rusqlite::{params, Connection, Row};

const COLS: &str = "id, conversation_id, role, content, status, model_id, usage, error, created_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: text_enum_col(row, 2)?,
        content: row.get(3)?,
        status: text_enum_col(row, 4)?,
        model_id: row.get(5)?,
        usage: json_col(row, 6)?,
        error: json_col(row, 7)?,
        created_at: row.get(8)?,
    })
}

/// Messages of a conversation in chronological order (`created_at`, then `id`).
pub fn list(conn: &Connection, conversation_id: &str) -> AppResult<Vec<Message>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([conversation_id], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Message> {
    Ok(conn.query_row(&format!("SELECT {COLS} FROM messages WHERE id = ?1"), [id], from_row)?)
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
    let msg = Message {
        id: new_id(),
        conversation_id: conversation_id.to_owned(),
        role,
        content: content.to_owned(),
        status,
        model_id: model_id.map(str::to_owned),
        usage: None,
        error: None,
        created_at: now_ms(),
    };
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, status, model_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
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
    .map_err(|e| map_constraint(e, &format!("conversation {conversation_id}"), "duplicate message id"))?;
    Ok(msg)
}

/// Replaces the content (used for throttled streaming writes).
pub fn update_content(conn: &Connection, id: &str, content: &str, status: MessageStatus) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE messages SET content = ?1, status = ?2 WHERE id = ?3",
        params![content, status.as_str(), id],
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

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
    expect_affected(n, "message", id)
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
        let u = insert(&conn, &c.id, MessageRole::User, "hello", MessageStatus::Done, None).unwrap();
        let a = insert(&conn, &c.id, MessageRole::Assistant, "", MessageStatus::Pending, Some("m1")).unwrap();
        assert_eq!(get(&conn, &u.id).unwrap(), u);
        assert_eq!(get(&conn, &a.id).unwrap(), a);
        assert_eq!(a.model_id.as_deref(), Some("m1"));
        assert_eq!(list(&conn, &c.id).unwrap(), vec![u.clone(), a.clone()]);

        // created_at dominates id ordering.
        conn.execute("UPDATE messages SET created_at = 1 WHERE id = ?1", [&a.id]).unwrap();
        let ids: Vec<_> = list(&conn, &c.id).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![a.id.clone(), u.id.clone()]);
        assert!(list(&conn, "missing").unwrap().is_empty());
    }

    #[test]
    fn insert_into_missing_conversation_is_not_found() {
        let conn = test_conn();
        let e = insert(&conn, "nope", MessageRole::User, "x", MessageStatus::Done, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
    }

    #[test]
    fn update_and_finish_round_trip_json() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let a = insert(&conn, &c.id, MessageRole::Assistant, "", MessageStatus::Pending, None).unwrap();

        update_content(&conn, &a.id, "partial", MessageStatus::Streaming).unwrap();
        let m = get(&conn, &a.id).unwrap();
        assert_eq!((m.content.as_str(), m.status), ("partial", MessageStatus::Streaming));

        let usage = Usage { input_tokens: 12, output_tokens: 34 };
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
        let raw: String = conn.query_row("SELECT error FROM messages WHERE id = ?1", [&a.id], |r| r.get(0)).unwrap();
        assert_eq!(raw, r#"{"kind":"rateLimit","message":"slow down"}"#);

        assert_eq!(update_content(&conn, "x", "", MessageStatus::Done).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(finish(&conn, "x", MessageStatus::Done, None, None).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn delete_message() {
        let conn = test_conn();
        let c = conversation::create(&conn, "c").unwrap();
        let m = insert(&conn, &c.id, MessageRole::User, "x", MessageStatus::Done, None).unwrap();
        delete(&conn, &m.id).unwrap();
        assert_eq!(get(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
    }
}
