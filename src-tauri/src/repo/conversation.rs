//! `conversations` table.

use super::{expect_affected, new_id, non_empty, now_ms};
use crate::contract::{AppResult, Conversation};
use rusqlite::{params, Connection, Row};

const COLS: &str = "id, title, agent_id, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    Ok(Conversation {
        id: row.get(0)?,
        title: row.get(1)?,
        agent_id: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

/// All conversations, most recently updated first.
pub fn list(conn: &Connection) -> AppResult<Vec<Conversation>> {
    let mut stmt =
        conn.prepare(&format!("SELECT {COLS} FROM conversations ORDER BY updated_at DESC, id DESC"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Conversation> {
    Ok(conn.query_row(&format!("SELECT {COLS} FROM conversations WHERE id = ?1"), [id], from_row)?)
}

pub fn create(conn: &Connection, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let now = now_ms();
    let conv = Conversation { id: new_id(), title, agent_id: None, created_at: now, updated_at: now };
    conn.execute(
        "INSERT INTO conversations (id, title, agent_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![conv.id, conv.title, conv.agent_id, conv.created_at, conv.updated_at],
    )?;
    Ok(conv)
}

/// Changes the title; does not bump `updated_at` (renaming must not reorder the list).
pub fn rename(conn: &Connection, id: &str, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let n = conn.execute("UPDATE conversations SET title = ?1 WHERE id = ?2", params![title, id])?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Deletes the conversation and (by cascade) its messages.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
    expect_affected(n, "conversation", id)
}

/// Sets `updated_at` to now.
pub fn touch(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("UPDATE conversations SET updated_at = ?1 WHERE id = ?2", params![now_ms(), id])?;
    expect_affected(n, "conversation", id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, MessageRole, MessageStatus};
    use crate::repo::{message, test_conn};

    fn set_updated(conn: &Connection, id: &str, ts: i64) {
        conn.execute("UPDATE conversations SET updated_at = ?1 WHERE id = ?2", params![ts, id]).unwrap();
    }

    #[test]
    fn crud() {
        let conn = test_conn();
        let c = create(&conn, "  Hello  ").unwrap();
        assert_eq!(c.title, "Hello");
        assert_eq!(c.created_at, c.updated_at);
        assert_eq!(get(&conn, &c.id).unwrap(), c);

        let r = rename(&conn, &c.id, "Renamed").unwrap();
        assert_eq!(r.title, "Renamed");
        assert_eq!(r.updated_at, c.updated_at);
        assert_eq!(rename(&conn, &c.id, "   ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(create(&conn, "").unwrap_err().kind, ErrorKind::Invalid);

        delete(&conn, &c.id).unwrap();
        assert_eq!(get(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(rename(&conn, &c.id, "x").unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(touch(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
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
        let m = message::insert(&conn, &c.id, MessageRole::User, "hi", MessageStatus::Done, None).unwrap();
        message::insert(&conn, &keep.id, MessageRole::User, "hi", MessageStatus::Done, None).unwrap();
        delete(&conn, &c.id).unwrap();
        assert_eq!(message::get(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
    }
}
