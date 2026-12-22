//! `search_providers` table and legacy Tavily migration.
//! API keys are NEVER stored in SQLite; only `credential_ref` pointing into `CredentialStore`.

use super::{expect_affected, new_id, non_empty, now_ms, text_enum_col};
use crate::contract::{
    AppError, AppResult, CredentialStore, SearchProviderInfo, SearchProviderKind, SearchTestStatus,
    WebSearchMode,
};
use crate::repo::settings;
use rusqlite::{params, Connection, OptionalExtension, Row};

pub const LEGACY_TAVILY_CREDENTIAL_ID: &str = "musecanvas:search:tavily";
pub const LEGACY_TAVILY_PROVIDER_ID: &str = "legacy-tavily";
const MAX_NAME_CHARS: usize = 64;
const MAX_ERROR_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchProviderRecord {
    pub id: String,
    pub kind: SearchProviderKind,
    pub name: String,
    pub revision: u32,
    pub credential_ref: String,
    pub last_test_at: Option<i64>,
    pub last_test_status: Option<SearchTestStatus>,
    pub last_test_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl SearchProviderRecord {
    pub fn into_info(self, has_key: bool, is_default: bool) -> SearchProviderInfo {
        SearchProviderInfo {
            id: self.id,
            kind: self.kind,
            name: self.name,
            revision: self.revision,
            has_key,
            is_default,
            last_test_at: self.last_test_at,
            last_test_status: self.last_test_status,
            last_test_error: self.last_test_error,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

const COLS: &str =
    "id, kind, name, revision, credential_ref, last_test_at, last_test_status, last_test_error, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<SearchProviderRecord> {
    let status: Option<String> = row.get(6)?;
    let last_test_status = status
        .map(|s| {
            s.parse::<SearchTestStatus>().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    6,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })
        .transpose()?;
    Ok(SearchProviderRecord {
        id: row.get(0)?,
        kind: text_enum_col(row, 1)?,
        name: row.get(2)?,
        revision: row.get(3)?,
        credential_ref: row.get(4)?,
        last_test_at: row.get(5)?,
        last_test_status,
        last_test_error: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub fn credential_ref_for(kind: SearchProviderKind, id: &str) -> String {
    format!("musecanvas:search:{}:{id}", kind.as_str())
}

pub fn list(conn: &Connection) -> AppResult<Vec<SearchProviderRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM search_providers ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<SearchProviderRecord> {
    Ok(conn.query_row(
        &format!("SELECT {COLS} FROM search_providers WHERE id = ?1"),
        [id],
        from_row,
    )?)
}

pub fn find(conn: &Connection, id: &str) -> AppResult<Option<SearchProviderRecord>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM search_providers WHERE id = ?1"),
            [id],
            from_row,
        )
        .optional()?)
}

fn validate_name(name: &str) -> AppResult<String> {
    let trimmed = non_empty(name, "name")?;
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::invalid(
            "search provider name must be at most 64 characters",
        ));
    }
    Ok(trimmed)
}

pub fn create(
    conn: &Connection,
    kind: SearchProviderKind,
    name: &str,
) -> AppResult<SearchProviderRecord> {
    let id = new_id();
    let name = validate_name(name)?;
    let now = now_ms();
    let credential_ref = credential_ref_for(kind, &id);
    let rec = SearchProviderRecord {
        id,
        kind,
        name,
        revision: 1,
        credential_ref,
        last_test_at: None,
        last_test_status: None,
        last_test_error: None,
        created_at: now,
        updated_at: now,
    };
    conn.execute(
        "INSERT INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            rec.id,
            rec.kind.as_str(),
            rec.name,
            rec.revision,
            rec.credential_ref,
            rec.created_at,
            rec.updated_at,
        ],
    )?;
    Ok(rec)
}

pub fn rename(conn: &Connection, id: &str, name: &str) -> AppResult<SearchProviderRecord> {
    let name = validate_name(name)?;
    let now = now_ms();
    let n = conn.execute(
        "UPDATE search_providers SET name = ?1, revision = revision + 1, updated_at = ?2 WHERE id = ?3",
        params![name, now, id],
    )?;
    expect_affected(n, "search provider", id)?;
    get(conn, id)
}

pub fn bump_revision(conn: &Connection, id: &str) -> AppResult<SearchProviderRecord> {
    let now = now_ms();
    let n = conn.execute(
        "UPDATE search_providers SET revision = revision + 1, updated_at = ?1 WHERE id = ?2",
        params![now, id],
    )?;
    expect_affected(n, "search provider", id)?;
    get(conn, id)
}

pub fn record_test_result(
    conn: &Connection,
    id: &str,
    status: SearchTestStatus,
    error: Option<&str>,
) -> AppResult<SearchProviderRecord> {
    let now = now_ms();
    let sanitized = error.map(|msg| {
        msg.chars()
            .filter(|c| !c.is_control())
            .take(MAX_ERROR_CHARS)
            .collect::<String>()
    });
    let n = conn.execute(
        "UPDATE search_providers
         SET last_test_at = ?1, last_test_status = ?2, last_test_error = ?3, updated_at = ?1
         WHERE id = ?4",
        params![now, status.as_str(), sanitized, id],
    )?;
    expect_affected(n, "search provider", id)?;
    get(conn, id)
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM search_providers WHERE id = ?1", [id])?;
    expect_affected(n, "search provider", id)
}

/// Idempotent upgrade from legacy single-Tavily settings + `musecanvas:search:tavily` key.
/// Never duplicates rows on repeated startup; preserves user's existing API key without re-entry.
pub fn ensure_legacy_migrated(conn: &Connection, creds: &dyn CredentialStore) -> AppResult<()> {
    if settings::get(conn, settings::KEY_WEB_SEARCH_MODE)?.is_some() {
        return Ok(());
    }
    let old_enabled = settings::get(conn, settings::KEY_WEB_SEARCH_ENABLED)?.as_deref() == Some("true");
    let old_allowed = settings::get(conn, settings::KEY_ALLOWED_TOOLS)?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .is_some_and(|list| list.iter().any(|t| t == "web.search"));
    let has_legacy_key = creds
        .get(LEGACY_TAVILY_CREDENTIAL_ID)?
        .is_some_and(|k| !k.trim().is_empty());

    let mode = WebSearchMode::Model;

    if has_legacy_key || old_enabled || old_allowed {
        let now = now_ms();
        conn.execute(
            "INSERT OR IGNORE INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
             VALUES (?1, 'tavily', 'Tavily', 1, ?2, ?3, ?3)",
            params![LEGACY_TAVILY_PROVIDER_ID, LEGACY_TAVILY_CREDENTIAL_ID, now],
        )?;
        settings::set(
            conn,
            settings::KEY_DEFAULT_SEARCH_PROVIDER_ID,
            LEGACY_TAVILY_PROVIDER_ID,
        )?;
    }

    settings::set(conn, settings::KEY_WEB_SEARCH_MODE, mode.as_str())?;
    settings::set(conn, settings::KEY_WEB_SEARCH_ENABLED, "true")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo::test_conn;

    #[test]
    fn legacy_tavily_migration_preserves_key_modes_and_is_idempotent() {
        // Case 1: no legacy config or key -> Model (default enabled), no provider rows created.
        let conn = test_conn();
        settings::delete(&conn, settings::KEY_WEB_SEARCH_MODE).unwrap();
        settings::delete(&conn, settings::KEY_WEB_SEARCH_ENABLED).unwrap();
        let creds = InMemoryCredentialStore::new();
        ensure_legacy_migrated(&conn, &creds).unwrap();
        assert_eq!(
            settings::get(&conn, settings::KEY_WEB_SEARCH_MODE)
                .unwrap()
                .as_deref(),
            Some("model")
        );
        assert!(list(&conn).unwrap().is_empty());

        // Case 2: key + enabled + allowed -> Model, reusing legacy cred ref.
        let conn = test_conn();
        settings::delete(&conn, settings::KEY_WEB_SEARCH_MODE).unwrap();
        let creds = InMemoryCredentialStore::new();
        creds
            .set(LEGACY_TAVILY_CREDENTIAL_ID, "tvly-existing")
            .unwrap();
        settings::set(&conn, settings::KEY_WEB_SEARCH_ENABLED, "true").unwrap();
        settings::set(&conn, settings::KEY_ALLOWED_TOOLS, r#"["web.search"]"#).unwrap();
        ensure_legacy_migrated(&conn, &creds).unwrap();
        ensure_legacy_migrated(&conn, &creds).unwrap();
        assert_eq!(list(&conn).unwrap().len(), 1);
        let row = get(&conn, LEGACY_TAVILY_PROVIDER_ID).unwrap();
        assert_eq!(row.credential_ref, LEGACY_TAVILY_CREDENTIAL_ID);
        assert_eq!(
            settings::get(&conn, settings::KEY_WEB_SEARCH_MODE)
                .unwrap()
                .as_deref(),
            Some("model")
        );
        assert_eq!(
            settings::get(&conn, settings::KEY_DEFAULT_SEARCH_PROVIDER_ID)
                .unwrap()
                .as_deref(),
            Some(LEGACY_TAVILY_PROVIDER_ID)
        );
        assert_eq!(
            creds.get(LEGACY_TAVILY_CREDENTIAL_ID).unwrap().as_deref(),
            Some("tvly-existing")
        );

        // Case 3: key + disabled -> still upgrades to Model (no dead-end off loop) and preserves key row.
        let conn = test_conn();
        settings::delete(&conn, settings::KEY_WEB_SEARCH_MODE).unwrap();
        let creds = InMemoryCredentialStore::new();
        creds
            .set(LEGACY_TAVILY_CREDENTIAL_ID, "tvly-off")
            .unwrap();
        settings::set(&conn, settings::KEY_WEB_SEARCH_ENABLED, "false").unwrap();
        ensure_legacy_migrated(&conn, &creds).unwrap();
        assert_eq!(list(&conn).unwrap().len(), 1);
        assert_eq!(
            settings::get(&conn, settings::KEY_WEB_SEARCH_MODE)
                .unwrap()
                .as_deref(),
            Some("model")
        );
    }

    #[test]
    fn deleting_search_provider_preserves_historical_runs_batches_and_snapshots() {
        let conn = test_conn();
        let conv = crate::repo::conversation::create(&conn, "Hist").unwrap();
        let sp = create(&conn, SearchProviderKind::Exa, "Exa Hist").unwrap();
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, goal, mode, allowed_provider_id, allowed_provider_name, allowed_provider_kind, allowed_provider_revision, stage, budget_limit, budget_used, turn_cap, current_turn, created_at, updated_at)
             VALUES ('run1', ?1, 'Goal', 'research', ?2, 'Exa Hist', 'exa', 1, 'completed', 2, 1, 2, 1, 10, 10)",
            params![conv.id, sp.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_batches (id, run_id, seq, turn_index, query_hash, query_text, provider_id, provider_name, provider_kind, provider_revision, status, counted_toward_budget, duration_ms, result_count, created_at)
             VALUES ('bat1', 'run1', 1, 1, 'qh1', 'query', ?1, 'Exa Hist', 'exa', 1, 'completed', 1, 50, 1, 10)",
            [&sp.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, canonical_url, domain, retrieved_at, provider_id, provider_display_name, provider_kind, batch_id, run_id, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('src1', 'web', 'Snap', 'https://example.org', 'https://example.org/', 'example.org', 10, ?1, 'Exa Hist', 'exa', 'bat1', 'run1', 'excerpt', 'searchSnippet', 1, 10)",
            [&sp.id],
        )
        .unwrap();

        delete(&conn, &sp.id).unwrap();
        assert!(find(&conn, &sp.id).unwrap().is_none());
        let (runs, batches, snaps): (i64, i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM research_runs WHERE id = 'run1'),
                        (SELECT COUNT(*) FROM search_batches WHERE id = 'bat1'),
                        (SELECT COUNT(*) FROM source_snapshots WHERE id = 'src1')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((runs, batches, snaps), (1, 1, 1));
    }

    #[test]
    fn crud_rename_record_test_result_and_invalid_rows() {
        use crate::contract::ErrorKind;

        let conn = test_conn();
        let rec = create(&conn, SearchProviderKind::Exa, "  Exa One  ").unwrap();
        assert_eq!(rec.name, "Exa One");
        assert_eq!(
            rec.credential_ref,
            format!("musecanvas:search:exa:{}", rec.id)
        );
        assert_eq!(get(&conn, &rec.id).unwrap(), rec);
        assert_eq!(find(&conn, &rec.id).unwrap(), Some(rec.clone()));
        assert_eq!(find(&conn, "missing").unwrap(), None);
        assert_eq!(list(&conn).unwrap(), vec![rec.clone()]);
        let info = rec.clone().into_info(true, true);
        assert!(info.has_key && info.is_default);

        assert_eq!(
            rename(&conn, &rec.id, "   ").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            rename(&conn, &rec.id, &"x".repeat(MAX_NAME_CHARS + 1))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let renamed = rename(&conn, &rec.id, " Renamed ").unwrap();
        assert_eq!(renamed.name, "Renamed");
        assert_eq!(renamed.revision, rec.revision + 1);
        assert_eq!(
            rename(&conn, "missing", "x").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let bumped = bump_revision(&conn, &rec.id).unwrap();
        assert_eq!(bumped.revision, rec.revision + 2);
        assert_eq!(
            bump_revision(&conn, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let ok = record_test_result(&conn, &rec.id, SearchTestStatus::Ok, None).unwrap();
        assert_eq!(ok.last_test_status, Some(SearchTestStatus::Ok));
        assert_eq!(ok.last_test_error, None);
        assert!(ok.last_test_at.is_some());

        let raw_error = format!("bad\u{1}{}", "x".repeat(MAX_ERROR_CHARS + 20));
        let errored =
            record_test_result(&conn, &rec.id, SearchTestStatus::Error, Some(&raw_error)).unwrap();
        assert_eq!(errored.last_test_status, Some(SearchTestStatus::Error));
        let sanitized = errored.last_test_error.unwrap();
        assert_eq!(sanitized.chars().count(), MAX_ERROR_CHARS);
        assert!(!sanitized.contains('\u{1}'));
        assert!(sanitized.starts_with("badx"));
        assert_eq!(
            record_test_result(&conn, "missing", SearchTestStatus::Ok, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        delete(&conn, &rec.id).unwrap();
        assert!(list(&conn).unwrap().is_empty());
        assert_eq!(
            delete(&conn, &rec.id).unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Corrupt status text surfaces as a conversion error from row mapping.
        let corrupt = create(&conn, SearchProviderKind::Brave, "Brave").unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "ON").unwrap();
        conn.execute(
            "UPDATE search_providers SET last_test_status = 'bogus' WHERE id = ?1",
            [&corrupt.id],
        )
        .unwrap();
        conn.pragma_update(None, "ignore_check_constraints", "OFF").unwrap();
        assert_eq!(
            get(&conn, &corrupt.id).unwrap_err().kind,
            ErrorKind::Internal
        );
        assert_eq!(list(&conn).unwrap_err().kind, ErrorKind::Internal);
    }
}
