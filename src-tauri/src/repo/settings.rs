//! `settings` key-value table for user preferences (e.g. appearance).

use super::non_empty;
use crate::contract::{AppResult, SettingEntry};
use rusqlite::{params, Connection, OptionalExtension};

pub fn get(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    let key = non_empty(key, "key")?;
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn set(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    let key = non_empty(key, "key")?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, key: &str) -> AppResult<()> {
    let key = non_empty(key, "key")?;
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

pub fn list_all(conn: &Connection) -> AppResult<Vec<SettingEntry>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings ORDER BY key ASC")?;
    let rows = stmt.query_map([], |r| {
        Ok(SettingEntry {
            key: r.get(0)?,
            value: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::test_conn;

    #[test]
    fn settings_crud() {
        let conn = test_conn();
        assert_eq!(get(&conn, "appearance").unwrap(), None);
        assert!(list_all(&conn).unwrap().is_empty());

        set(&conn, "appearance", r#"{"theme":"dark"}"#).unwrap();
        set(&conn, "alpha", "1").unwrap();
        assert_eq!(get(&conn, "appearance").unwrap().as_deref(), Some(r#"{"theme":"dark"}"#));

        // Upsert overwrites existing value.
        set(&conn, "appearance", r#"{"theme":"light"}"#).unwrap();
        assert_eq!(get(&conn, "appearance").unwrap().as_deref(), Some(r#"{"theme":"light"}"#));

        let all = list_all(&conn).unwrap();
        assert_eq!(
            all,
            vec![
                SettingEntry { key: "alpha".into(), value: "1".into() },
                SettingEntry { key: "appearance".into(), value: r#"{"theme":"light"}"#.into() },
            ]
        );

        delete(&conn, "alpha").unwrap();
        assert_eq!(get(&conn, "alpha").unwrap(), None);
        // Deleting missing key is idempotent.
        delete(&conn, "alpha").unwrap();

        assert_eq!(get(&conn, "  ").unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(set(&conn, "", "v").unwrap_err().kind, ErrorKind::Invalid);
    }
}
