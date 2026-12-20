//! `models` table.

use super::{expect_affected, map_constraint, new_id, non_empty};
use crate::contract::{AppResult, Model};
use rusqlite::{params, Connection, Row};

const COLS: &str = "id, provider_id, remote_id, name";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Model> {
    Ok(Model {
        id: row.get(0)?,
        provider_id: row.get(1)?,
        remote_id: row.get(2)?,
        name: row.get(3)?,
    })
}

/// Models of a provider, ordered by display name (case-insensitive), then remote id.
pub fn list_for_provider(conn: &Connection, provider_id: &str) -> AppResult<Vec<Model>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM models WHERE provider_id = ?1 ORDER BY name COLLATE NOCASE ASC, remote_id ASC"
    ))?;
    let rows = stmt.query_map([provider_id], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Model> {
    Ok(conn.query_row(
        &format!("SELECT {COLS} FROM models WHERE id = ?1"),
        [id],
        from_row,
    )?)
}

/// Adds a model; `(provider_id, remote_id)` is unique, a duplicate returns `Invalid`.
/// A missing provider returns `NotFound`. A blank `name` falls back to `remote_id`.
pub fn add(conn: &Connection, provider_id: &str, remote_id: &str, name: &str) -> AppResult<Model> {
    let remote_id = non_empty(remote_id, "remoteId")?;
    let name = match name.trim() {
        "" => remote_id.clone(),
        n => n.to_owned(),
    };
    let model = Model {
        id: new_id(),
        provider_id: provider_id.to_owned(),
        remote_id,
        name,
    };
    conn.execute(
        "INSERT INTO models (id, provider_id, remote_id, name) VALUES (?1, ?2, ?3, ?4)",
        params![model.id, model.provider_id, model.remote_id, model.name],
    )
    .map_err(|e| {
        map_constraint(
            e,
            &format!("provider {provider_id}"),
            &format!("model {} already exists for this provider", model.remote_id),
        )
    })?;
    Ok(model)
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM models WHERE id = ?1", [id])?;
    expect_affected(n, "model", id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::{provider, test_conn};

    #[test]
    fn crud_dup_and_ordering() {
        let conn = test_conn();
        let p = provider::create(&conn, &provider::sample("p")).unwrap();
        let q = provider::create(&conn, &provider::sample("q")).unwrap();

        let b = add(&conn, &p.id, "gpt-4o", "b model").unwrap();
        let a = add(&conn, &p.id, "gpt-4o-mini", "  ").unwrap();
        assert_eq!(a.name, "gpt-4o-mini");
        assert_eq!(get(&conn, &b.id).unwrap(), b);
        assert_eq!(
            list_for_provider(&conn, &p.id).unwrap(),
            vec![b.clone(), a.clone()]
        );

        let dup = add(&conn, &p.id, "gpt-4o", "again").unwrap_err();
        assert_eq!(dup.kind, ErrorKind::Invalid);
        // Same remote id under another provider is fine.
        add(&conn, &q.id, "gpt-4o", "").unwrap();
        assert_eq!(
            add(&conn, "missing", "x", "").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            add(&conn, &p.id, " ", "").unwrap_err().kind,
            ErrorKind::Invalid
        );

        delete(&conn, &b.id).unwrap();
        assert_eq!(list_for_provider(&conn, &p.id).unwrap(), vec![a]);
        assert_eq!(delete(&conn, &b.id).unwrap_err().kind, ErrorKind::NotFound);
    }
}
