//! Repository layer: plain functions over a borrowed `rusqlite::Connection`.
//!
//! Every function returns [`AppResult`](crate::contract::AppResult); missing rows map to
//! `NotFound` (via `From<rusqlite::Error>`). Ids come from [`new_id`], timestamps from [`now_ms`].

pub mod agent;
pub mod artifact;
pub mod component_chat;
pub mod asset;
pub mod conversation;
pub mod fetch;
pub mod mcp;
pub mod memory;
pub mod smart;
pub mod message;
pub mod model;
pub mod provider;
pub mod search;
pub mod settings;
pub mod style;
pub mod task_progress;
pub mod templates;

use crate::contract::{AppError, AppResult};
use rusqlite::types::Type;
use rusqlite::Row;
use serde::de::DeserializeOwned;
use std::str::FromStr;

/// New UUID v7 string id.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Current time as unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Reads a TEXT column holding a `text_enum!` value (`Protocol`, `MessageRole`, ...).
fn text_enum_col<T: FromStr<Err = AppError>>(row: &Row<'_>, idx: usize) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    s.parse::<T>()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, Box::new(e)))
}

/// Reads a nullable TEXT column holding JSON.
fn json_col<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = row.get(idx)?;
    s.map(|s| {
        serde_json::from_str(&s)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, Box::new(e)))
    })
    .transpose()
}

/// Maps "0 rows affected" to `NotFound`.
fn expect_affected(n: usize, what: &str, id: &str) -> AppResult<()> {
    if n == 0 {
        Err(AppError::not_found(format!("{what} {id} not found")))
    } else {
        Ok(())
    }
}

/// Classifies SQLite constraint failures: FK violations become `NotFound(parent)`,
/// UNIQUE violations become `Invalid(dup_msg)`; anything else goes through `From`.
fn map_constraint(e: rusqlite::Error, parent: &str, dup_msg: &str) -> AppError {
    if let rusqlite::Error::SqliteFailure(f, _) = &e {
        match f.extended_code {
            rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY => {
                return AppError::not_found(format!("{parent} not found"))
            }
            rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
            | rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY => return AppError::invalid(dup_msg),
            _ => {}
        }
    }
    e.into()
}

/// Trims and rejects empty strings.
fn non_empty(value: &str, field: &str) -> AppResult<String> {
    let v = value.trim();
    if v.is_empty() {
        Err(AppError::invalid(format!("{field} must not be empty")))
    } else {
        Ok(v.to_owned())
    }
}

#[cfg(test)]
pub(crate) fn test_conn() -> rusqlite::Connection {
    // `db::open` applies the PRAGMAs (incl. foreign_keys) and all migrations.
    crate::db::open(std::path::Path::new(":memory:")).expect("in-memory db")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, MessageRole};

    #[test]
    fn column_helpers_map_corrupt_enum_and_json_values() {
        let conn = test_conn();
        let mut stmt = conn.prepare("SELECT 'bogus'").unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().unwrap();
        let err = text_enum_col::<MessageRole>(row, 0).unwrap_err();
        assert!(err.to_string().contains("conversion failure") || matches!(err, rusqlite::Error::FromSqlConversionFailure(..)));

        let mut stmt = conn.prepare("SELECT '{bad json'").unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().unwrap();
        let err = json_col::<serde_json::Value>(row, 0).unwrap_err();
        assert!(matches!(err, rusqlite::Error::FromSqlConversionFailure(..)));

        // NULL JSON remains None.
        let mut stmt = conn.prepare("SELECT NULL").unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().unwrap();
        assert_eq!(json_col::<serde_json::Value>(row, 0).unwrap(), None);
    }

    #[test]
    fn constraint_mapping_covers_fk_unique_and_fallback() {
        let fk = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            None,
        );
        assert_eq!(map_constraint(fk, "parent", "dup").kind, ErrorKind::NotFound);

        let unique = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
            None,
        );
        assert_eq!(map_constraint(unique, "parent", "dup").kind, ErrorKind::Invalid);

        let pk = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY),
            None,
        );
        assert_eq!(map_constraint(pk, "parent", "dup").kind, ErrorKind::Invalid);

        let check = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_CHECK),
            None,
        );
        let mapped = map_constraint(check, "parent", "dup");
        assert_eq!(mapped.kind, ErrorKind::Internal);
    }

    #[test]
    fn non_empty_and_expect_affected_behave() {
        assert_eq!(non_empty("  abc  ", "name").unwrap(), "abc");
        assert_eq!(non_empty("   ", "name").unwrap_err().kind, ErrorKind::Invalid);
        assert!(expect_affected(1, "x", "id").is_ok());
        assert_eq!(expect_affected(0, "x", "id").unwrap_err().kind, ErrorKind::NotFound);
    }
}
