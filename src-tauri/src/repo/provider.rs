//! `providers` table. Never stores API keys (see `CredentialStore`).

use super::{expect_affected, new_id, non_empty, now_ms, text_enum_col};
use crate::contract::{AppResult, NewProvider, ProviderPatch, ProviderRecord};
use rusqlite::{params, Connection, Row};

const COLS: &str = "id, preset_id, name, protocol, base_url, enabled, created_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<ProviderRecord> {
    Ok(ProviderRecord {
        id: row.get(0)?,
        preset_id: row.get(1)?,
        name: row.get(2)?,
        protocol: text_enum_col(row, 3)?,
        base_url: row.get(4)?,
        enabled: row.get(5)?,
        created_at: row.get(6)?,
    })
}

/// Trims whitespace and trailing slashes; rejects empty URLs.
fn normalize_base_url(url: &str) -> AppResult<String> {
    let url = non_empty(url, "baseUrl")?;
    let trimmed = url.trim_end_matches('/');
    if trimmed.is_empty() {
        return non_empty(trimmed, "baseUrl");
    }
    Ok(trimmed.to_owned())
}

/// All providers, oldest first.
pub fn list(conn: &Connection) -> AppResult<Vec<ProviderRecord>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM providers ORDER BY created_at ASC, id ASC"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<ProviderRecord> {
    Ok(conn.query_row(&format!("SELECT {COLS} FROM providers WHERE id = ?1"), [id], from_row)?)
}

/// Inserts the provider row; `input.api_key` is ignored here (commands store it).
/// `name` is trimmed, `base_url` is trimmed and loses trailing slashes; new providers are enabled.
pub fn create(conn: &Connection, input: &NewProvider) -> AppResult<ProviderRecord> {
    let rec = ProviderRecord {
        id: new_id(),
        preset_id: input.preset_id.clone(),
        name: non_empty(&input.name, "name")?,
        protocol: input.protocol,
        base_url: normalize_base_url(&input.base_url)?,
        enabled: true,
        created_at: now_ms(),
    };
    conn.execute(
        "INSERT INTO providers (id, preset_id, name, protocol, base_url, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![rec.id, rec.preset_id, rec.name, rec.protocol.as_str(), rec.base_url, rec.enabled, rec.created_at],
    )?;
    Ok(rec)
}

pub fn update(conn: &Connection, id: &str, patch: &ProviderPatch) -> AppResult<ProviderRecord> {
    let mut rec = get(conn, id)?;
    if let Some(name) = &patch.name {
        rec.name = non_empty(name, "name")?;
    }
    if let Some(protocol) = patch.protocol {
        rec.protocol = protocol;
    }
    if let Some(url) = &patch.base_url {
        rec.base_url = normalize_base_url(url)?;
    }
    if let Some(enabled) = patch.enabled {
        rec.enabled = enabled;
    }
    let n = conn.execute(
        "UPDATE providers SET name = ?1, protocol = ?2, base_url = ?3, enabled = ?4 WHERE id = ?5",
        params![rec.name, rec.protocol.as_str(), rec.base_url, rec.enabled, id],
    )?;
    expect_affected(n, "provider", id)?;
    Ok(rec)
}

/// Deletes the provider and (by cascade) its models.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM providers WHERE id = ?1", [id])?;
    expect_affected(n, "provider", id)
}

#[cfg(test)]
pub(crate) fn sample(name: &str) -> NewProvider {
    NewProvider {
        name: name.to_owned(),
        protocol: crate::contract::Protocol::OpenAiChat,
        base_url: "https://api.example.com/v1/".to_owned(),
        preset_id: None,
        api_key: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, Protocol};
    use crate::repo::{model, test_conn};

    #[test]
    fn crud_and_normalization() {
        let conn = test_conn();
        let mut input = sample(" OpenAI ");
        input.preset_id = Some("openai".into());
        input.api_key = Some("sk-ignored".into());
        let p = create(&conn, &input).unwrap();
        assert_eq!(p.name, "OpenAI");
        assert_eq!(p.base_url, "https://api.example.com/v1");
        assert_eq!(p.preset_id.as_deref(), Some("openai"));
        assert!(p.enabled);
        assert_eq!(get(&conn, &p.id).unwrap(), p);

        let u = update(
            &conn,
            &p.id,
            &ProviderPatch { enabled: Some(false), protocol: Some(Protocol::Anthropic), ..Default::default() },
        )
        .unwrap();
        assert!(!u.enabled);
        assert_eq!(u.protocol, Protocol::Anthropic);
        assert_eq!(u.name, "OpenAI");
        assert_eq!(get(&conn, &p.id).unwrap(), u);

        let bad = ProviderPatch { base_url: Some(" / ".into()), ..Default::default() };
        assert_eq!(update(&conn, &p.id, &bad).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(create(&conn, &sample("  ")).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(update(&conn, "x", &ProviderPatch::default()).unwrap_err().kind, ErrorKind::NotFound);

        delete(&conn, &p.id).unwrap();
        assert_eq!(get(&conn, &p.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &p.id).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn list_oldest_first() {
        let conn = test_conn();
        let a = create(&conn, &sample("a")).unwrap();
        let b = create(&conn, &sample("b")).unwrap();
        conn.execute("UPDATE providers SET created_at = 1 WHERE id = ?1", [&b.id]).unwrap();
        let ids: Vec<_> = list(&conn).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![b.id, a.id]);
    }

    #[test]
    fn delete_cascades_to_models() {
        let conn = test_conn();
        let p = create(&conn, &sample("p")).unwrap();
        let m = model::add(&conn, &p.id, "gpt-4o", "GPT-4o").unwrap();
        delete(&conn, &p.id).unwrap();
        assert_eq!(model::get(&conn, &m.id).unwrap_err().kind, ErrorKind::NotFound);
    }
}
