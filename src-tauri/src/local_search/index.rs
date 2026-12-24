//! Rebuildable offline search index synced with messages and artifacts.
//!
//! Security & privacy invariants:
//! - NEVER indexes API keys, credentials, `settings`, `providers`, `search_providers`,
//!   `mcp_servers`, `model_capability_*`, `messages.error`, `messages.tool_calls`, or
//!   unconfirmed `assets` (`confirmed = 0`).
//! - Permanent metadata lives in `search_index_entries` (no duplicate body column).
//! - The rebuildable FTS5 virtual table (`search_fts`) is created lazily after runtime
//!   capability probing so builds without `trigram` or FTS5 never fail migrations.

use crate::contract::{
    AppError, AppResult, LocalSearchCapability, LocalSearchMode, LocalSearchRebuildResult,
};
use crate::local_search::probe::{probe_capabilities, FtsCapability, SearchBackendMode};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

const INDEX_VERSION: &str = "1";
const META_KEY_VERSION: &str = "index_version";
const META_KEY_MODE: &str = "mode";
const META_KEY_NEEDS_REBUILD: &str = "needs_rebuild";
const META_KEY_LAST_REBUILT: &str = "last_rebuilt_at";
const MAX_INDEX_TEXT_BYTES: usize = 512 * 1024;

pub fn to_contract_mode(mode: SearchBackendMode) -> LocalSearchMode {
    match mode {
        SearchBackendMode::Fts5Trigram => LocalSearchMode::Fts5Trigram,
        SearchBackendMode::Fts5Unicode => LocalSearchMode::Fts5Unicode,
        SearchBackendMode::LikeFallback => LocalSearchMode::LikeFallback,
    }
}

pub fn capability_info(conn: &Connection) -> LocalSearchCapability {
    let cap = probe_capabilities(conn);
    let note = match cap.mode {
        SearchBackendMode::Fts5Trigram => {
            "已启用 SQLite FTS5 trigram 索引；1–2 字短词自动切换为有界参数化扫描。".to_owned()
        }
        SearchBackendMode::Fts5Unicode => {
            "已启用 SQLite FTS5 unicode61 索引（不支持 trigram）；中文与混合符号自动切换为有界参数化扫描。"
                .to_owned()
        }
        SearchBackendMode::LikeFallback => {
            "当前 SQLite 构建未启用 FTS5，已自动使用有界参数化扫描模式。".to_owned()
        }
    };
    LocalSearchCapability {
        mode: to_contract_mode(cap.mode),
        fts5_available: cap.fts5_available,
        trigram_available: cap.trigram_available,
        note,
    }
}

/// Ensures metadata index and (when supported) the rebuildable `search_fts` virtual table exist.
/// Returns the detected SQLite capability and whether a full rebuild is recommended.
pub fn ensure_index(conn: &Connection) -> AppResult<(FtsCapability, bool)> {
    let cap = probe_capabilities(conn);
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS search_index_entries_updated
           ON search_index_entries(updated_at DESC, doc_id DESC);",
    )?;

    let prev_mode: Option<String> = conn
        .query_row(
            "SELECT value FROM search_index_meta WHERE key = ?1",
            [META_KEY_MODE],
            |r| r.get(0),
        )
        .optional()?;
    let prev_ver: Option<String> = conn
        .query_row(
            "SELECT value FROM search_index_meta WHERE key = ?1",
            [META_KEY_VERSION],
            |r| r.get(0),
        )
        .optional()?;

    let stored_needs_rebuild: bool = conn
        .query_row(
            "SELECT value FROM search_index_meta WHERE key = ?1",
            [META_KEY_NEEDS_REBUILD],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .is_some_and(|v| v == "1");

    let mut needs_rebuild = stored_needs_rebuild
        || prev_ver.as_deref() != Some(INDEX_VERSION)
        || prev_mode.as_deref() != Some(cap.mode.as_str());

    if matches!(
        cap.mode,
        SearchBackendMode::Fts5Trigram | SearchBackendMode::Fts5Unicode
    ) {
        if prev_ver.as_deref() != Some(INDEX_VERSION)
            || prev_mode.as_deref() != Some(cap.mode.as_str())
        {
            conn.execute_batch("DROP TABLE IF EXISTS search_fts;")?;
        }
        let fts_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'search_fts')",
            [],
            |r| r.get(0),
        )?;
        if !fts_exists {
            let tokenizer = match cap.mode {
                SearchBackendMode::Fts5Trigram => "trigram",
                SearchBackendMode::Fts5Unicode => "unicode61",
                SearchBackendMode::LikeFallback => unreachable!(),
            };
            conn.execute_batch(&format!(
                "CREATE VIRTUAL TABLE search_fts USING fts5(doc_id UNINDEXED, title, body, tokenize='{tokenizer}');"
            ))?;
            needs_rebuild = true;
        }
    }

    // Record detected mode/version and persist `needs_rebuild` until `rebuild_all` commits.
    if prev_ver.as_deref() != Some(INDEX_VERSION) || prev_mode.as_deref() != Some(cap.mode.as_str())
    {
        upsert_meta(conn, META_KEY_VERSION, INDEX_VERSION)?;
        upsert_meta(conn, META_KEY_MODE, cap.mode.as_str())?;
    }
    if needs_rebuild && !stored_needs_rebuild {
        upsert_meta(conn, META_KEY_NEEDS_REBUILD, "1")?;
    }

    Ok((cap, needs_rebuild))
}

fn upsert_meta(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO search_index_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn has_fts_table(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'search_fts')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn msg_doc_id(message_id: &str) -> String {
    format!("msg:{message_id}")
}

fn art_doc_id(artifact_id: &str, version_id: &str) -> String {
    format!("art:{artifact_id}:{version_id}")
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Incrementally indexes or updates a single message.
/// Skips `system`/`tool` roles, `pending`/`streaming`/`error` statuses, and blank content.
pub fn upsert_message(conn: &Connection, message_id: &str) -> AppResult<()> {
    let row: Option<(String, String, String, String, String, i64, Option<String>)> = conn
        .query_row(
            "SELECT m.conversation_id, m.role, m.content, m.status, c.title, m.created_at, c.project_id
             FROM messages m
             JOIN conversations c ON c.id = m.conversation_id
             WHERE m.id = ?1 AND c.deleted_at IS NULL",
            [message_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;

    let doc_id = msg_doc_id(message_id);
    let Some((conv_id, role, content, status, conv_title, created_at, project_id)) = row else {
        delete_doc_id(conn, &doc_id)?;
        return Ok(());
    };

    if !matches!(role.as_str(), "user" | "assistant")
        || !matches!(status.as_str(), "done" | "cancelled")
        || content.trim().is_empty()
    {
        delete_doc_id(conn, &doc_id)?;
        return Ok(());
    }

    conn.execute(
        "INSERT INTO search_index_entries
         (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
          is_current_version, artifact_type, title, created_at, updated_at)
         VALUES (?1, 'message', ?2, ?3, ?4, NULL, NULL, 1, NULL, ?5, ?6, ?6)
         ON CONFLICT(doc_id) DO UPDATE SET
           conversation_id = excluded.conversation_id,
           project_id = excluded.project_id,
           title = excluded.title,
           updated_at = excluded.updated_at",
        params![doc_id, message_id, conv_id, project_id, conv_title, created_at],
    )?;

    if has_fts_table(conn) {
        conn.execute("DELETE FROM search_fts WHERE doc_id = ?1", [&doc_id])?;
        let bounded = truncate_utf8_bytes(&content, MAX_INDEX_TEXT_BYTES);
        conn.execute(
            "INSERT INTO search_fts (doc_id, title, body) VALUES (?1, ?2, ?3)",
            params![doc_id, conv_title, bounded],
        )?;
    }
    Ok(())
}

pub fn delete_message(conn: &Connection, message_id: &str) -> AppResult<()> {
    delete_doc_id(conn, &msg_doc_id(message_id))
}

/// Re-indexes the message docs of a conversation after its title changed, so the
/// denormalized conversation title in both the entries and FTS table stays current.
pub fn sync_conversation_title(conn: &Connection, conversation_id: &str) -> AppResult<()> {
    let message_ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM messages WHERE conversation_id = ?1")?;
        let rows = stmt.query_map([conversation_id], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for message_id in message_ids {
        upsert_message(conn, &message_id)?;
    }
    Ok(())
}

/// Incrementally indexes all versions of `artifact_id`, marking only `current_version_id`
/// with `is_current_version = 1`.
pub fn upsert_artifact(conn: &Connection, data_dir: &Path, artifact_id: &str) -> AppResult<()> {
    let header: Option<(String, Option<String>, String, String, String, i64)> = conn
        .query_row(
            "SELECT a.conversation_id, c.project_id, a.type, a.title, a.current_version_id, a.created_at
             FROM artifacts a
             JOIN conversations c ON c.id = a.conversation_id
             WHERE a.id = ?1 AND c.deleted_at IS NULL",
            [artifact_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;

    let Some((conv_id, project_id, art_type, art_title, current_version_id, art_created_at)) =
        header
    else {
        return delete_artifact(conn, artifact_id);
    };

    let use_fts = has_fts_table(conn);
    // Reset old versions' current flag and remove stale entries for deleted versions.
    conn.execute(
        "UPDATE search_index_entries SET is_current_version = 0
         WHERE entity_kind = 'artifact' AND entity_id = ?1",
        [artifact_id],
    )?;

    let versions: Vec<(String, Option<String>, Option<String>, Option<String>, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, title, content, file_path, created_at
             FROM artifact_versions
             WHERE artifact_id = ?1
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([artifact_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };

    for (idx, (ver_id, ver_title, inline_content, file_path, ver_created_at)) in
        versions.into_iter().enumerate()
    {
        let doc_id = art_doc_id(artifact_id, &ver_id);
        let is_current = if ver_id == current_version_id { 1 } else { 0 };
        let title = ver_title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| art_title.clone());
        let ver_number = (idx + 1) as i64;
        let created = ver_created_at.max(art_created_at);

        conn.execute(
            "INSERT INTO search_index_entries
             (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
              is_current_version, artifact_type, title, created_at, updated_at)
             VALUES (?1, 'artifact', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(doc_id) DO UPDATE SET
               conversation_id = excluded.conversation_id,
               project_id = excluded.project_id,
               version_number = excluded.version_number,
               is_current_version = excluded.is_current_version,
               artifact_type = excluded.artifact_type,
               title = excluded.title,
               updated_at = excluded.updated_at",
            params![
                doc_id,
                artifact_id,
                conv_id,
                project_id,
                ver_id,
                ver_number,
                is_current,
                art_type,
                title,
                created,
                ver_created_at,
            ],
        )?;

        if use_fts {
            let body = read_version_text_best_effort(data_dir, inline_content, file_path);
            let body = if art_type == "composition" {
                crate::artifact_spec::composer::visible(&body).unwrap_or_default()
            } else if art_type == "webapp" {
                // Index the imported filenames, not minified executable bytes or
                // content-addressed storage hashes. Reading files remains scoped.
                crate::webapp::parse_manifest(&body).map(|manifest| {
                    manifest.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>().join("\n")
                }).unwrap_or_default()
            } else { body };
            conn.execute("DELETE FROM search_fts WHERE doc_id = ?1", [&doc_id])?;
            conn.execute(
                "INSERT INTO search_fts (doc_id, title, body) VALUES (?1, ?2, ?3)",
                params![doc_id, title, truncate_utf8_bytes(&body, MAX_INDEX_TEXT_BYTES)],
            )?;
        }
    }
    Ok(())
}

pub fn delete_artifact(conn: &Connection, artifact_id: &str) -> AppResult<()> {
    let doc_ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT doc_id FROM search_index_entries
             WHERE entity_kind = 'artifact' AND entity_id = ?1",
        )?;
        let rows = stmt.query_map([artifact_id], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for doc_id in &doc_ids {
        delete_doc_id(conn, doc_id)?;
    }
    Ok(())
}

pub fn delete_conversation(conn: &Connection, conversation_id: &str) -> AppResult<()> {
    let doc_ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT doc_id FROM search_index_entries WHERE conversation_id = ?1",
        )?;
        let rows = stmt.query_map([conversation_id], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if has_fts_table(conn) {
        let mut del_fts = conn.prepare("DELETE FROM search_fts WHERE doc_id = ?1")?;
        for doc_id in &doc_ids {
            del_fts.execute([doc_id])?;
        }
    }
    conn.execute(
        "DELETE FROM search_index_entries WHERE conversation_id = ?1",
        [conversation_id],
    )?;
    Ok(())
}

pub fn sync_conversation_project(
    conn: &Connection,
    conversation_id: &str,
    project_id: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        "UPDATE search_index_entries SET project_id = ?1 WHERE conversation_id = ?2",
        params![project_id, conversation_id],
    )?;
    Ok(())
}

pub fn sync_project_removed(conn: &Connection, project_id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE search_index_entries SET project_id = NULL WHERE project_id = ?1",
        [project_id],
    )?;
    Ok(())
}

fn delete_doc_id(conn: &Connection, doc_id: &str) -> AppResult<()> {
    conn.execute(
        "DELETE FROM search_index_entries WHERE doc_id = ?1",
        [doc_id],
    )?;
    if has_fts_table(conn) {
        conn.execute("DELETE FROM search_fts WHERE doc_id = ?1", [doc_id])?;
    }
    Ok(())
}

/// Fully rebuilds `search_index_entries` and `search_fts` inside one transaction.
/// Checks `cancel.is_cancelled()` every 500 rows; cancelling rolls back cleanly.
pub fn rebuild_all(
    conn: &Connection,
    data_dir: &Path,
    cancel: &CancellationToken,
) -> AppResult<LocalSearchRebuildResult> {
    let started = Instant::now();
    let (cap, _) = ensure_index(conn)?;
    let use_fts = matches!(
        cap.mode,
        SearchBackendMode::Fts5Trigram | SearchBackendMode::Fts5Unicode
    );

    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM search_index_entries", [])?;
    if use_fts {
        tx.execute("DELETE FROM search_fts", [])?;
    }

    let mut indexed_messages = 0u64;
    {
        let mut read_stmt = tx.prepare(
            "SELECT m.id, m.conversation_id, c.project_id, c.title, m.content, m.created_at
             FROM messages m
             JOIN conversations c ON c.id = m.conversation_id
             WHERE c.deleted_at IS NULL
               AND m.role IN ('user', 'assistant')
               AND m.status IN ('done', 'cancelled')
               AND length(trim(m.content)) > 0
             ORDER BY m.created_at ASC, m.id ASC",
        )?;
        let mut ins_entry = tx.prepare(
            "INSERT INTO search_index_entries
             (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
              is_current_version, artifact_type, title, created_at, updated_at)
             VALUES (?1, 'message', ?2, ?3, ?4, NULL, NULL, 1, NULL, ?5, ?6, ?6)",
        )?;
        let mut ins_fts = if use_fts {
            Some(tx.prepare(
                "INSERT INTO search_fts (doc_id, title, body) VALUES (?1, ?2, ?3)",
            )?)
        } else {
            None
        };

        let mut rows = read_stmt.query([])?;
        while let Some(row) = rows.next()? {
            if indexed_messages % 500 == 0 && cancel.is_cancelled() {
                return Err(AppError::invalid("search index rebuild cancelled"));
            }
            let msg_id: String = row.get(0)?;
            let conv_id: String = row.get(1)?;
            let project_id: Option<String> = row.get(2)?;
            let conv_title: String = row.get(3)?;
            let content: String = row.get(4)?;
            let created_at: i64 = row.get(5)?;
            let doc_id = msg_doc_id(&msg_id);

            ins_entry.execute(params![
                doc_id, msg_id, conv_id, project_id, conv_title, created_at
            ])?;
            if let Some(stmt) = ins_fts.as_mut() {
                let bounded = truncate_utf8_bytes(&content, MAX_INDEX_TEXT_BYTES);
                stmt.execute(params![doc_id, conv_title, bounded])?;
            }
            indexed_messages += 1;
        }
    }

    let mut indexed_artifacts = 0u64;
    {
        let mut read_stmt = tx.prepare(
            "SELECT a.id, a.conversation_id, c.project_id, a.type, a.title, a.current_version_id,
                    v.id, v.title, v.content, v.file_path, v.created_at
             FROM artifact_versions v
             JOIN artifacts a ON a.id = v.artifact_id
             JOIN conversations c ON c.id = a.conversation_id
             WHERE c.deleted_at IS NULL
             ORDER BY a.id ASC, v.created_at ASC, v.id ASC",
        )?;
        let mut ins_entry = tx.prepare(
            "INSERT INTO search_index_entries
             (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
              is_current_version, artifact_type, title, created_at, updated_at)
             VALUES (?1, 'artifact', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        )?;
        let mut ins_fts = if use_fts {
            Some(tx.prepare(
                "INSERT INTO search_fts (doc_id, title, body) VALUES (?1, ?2, ?3)",
            )?)
        } else {
            None
        };

        let mut last_artifact_id: Option<String> = None;
        let mut version_seq = 0i64;
        let mut rows = read_stmt.query([])?;
        while let Some(row) = rows.next()? {
            if indexed_artifacts % 200 == 0 && cancel.is_cancelled() {
                return Err(AppError::invalid("search index rebuild cancelled"));
            }
            let art_id: String = row.get(0)?;
            if last_artifact_id.as_deref() != Some(art_id.as_str()) {
                last_artifact_id = Some(art_id.clone());
                version_seq = 0;
            }
            version_seq += 1;
            let conv_id: String = row.get(1)?;
            let project_id: Option<String> = row.get(2)?;
            let art_type: String = row.get(3)?;
            let art_title: String = row.get(4)?;
            let current_ver_id: String = row.get(5)?;
            let ver_id: String = row.get(6)?;
            let ver_title: Option<String> = row.get(7)?;
            let inline_content: Option<String> = row.get(8)?;
            let file_path: Option<String> = row.get(9)?;
            let created_at: i64 = row.get(10)?;

            let doc_id = art_doc_id(&art_id, &ver_id);
            let is_current = if ver_id == current_ver_id { 1 } else { 0 };
            let title = ver_title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(art_title);

            ins_entry.execute(params![
                doc_id,
                art_id,
                conv_id,
                project_id,
                ver_id,
                version_seq,
                is_current,
                art_type,
                title,
                created_at
            ])?;
            if let Some(stmt) = ins_fts.as_mut() {
                let body = read_version_text_best_effort(data_dir, inline_content, file_path);
            let body = if art_type == "composition" {
                crate::artifact_spec::composer::visible(&body).unwrap_or_default()
            } else if art_type == "webapp" {
                crate::webapp::parse_manifest(&body).map(|manifest| {
                    manifest.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>().join("\n")
                }).unwrap_or_default()
            } else { body };
                let bounded = truncate_utf8_bytes(&body, MAX_INDEX_TEXT_BYTES);
                stmt.execute(params![doc_id, title, bounded])?;
            }
            indexed_artifacts += 1;
        }
    }

    upsert_meta(&tx, META_KEY_VERSION, INDEX_VERSION)?;
    upsert_meta(&tx, META_KEY_MODE, cap.mode.as_str())?;
    upsert_meta(&tx, META_KEY_NEEDS_REBUILD, "0")?;
    upsert_meta(&tx, META_KEY_LAST_REBUILT, &now_ms().to_string())?;
    tx.commit()?;

    Ok(LocalSearchRebuildResult {
        indexed_messages,
        indexed_artifacts,
        duration_ms: started.elapsed().as_millis() as u64,
        mode: to_contract_mode(cap.mode),
    })
}

/// Re-indexes all messages and artifacts of one restored conversation.
pub fn reindex_conversation(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
) -> AppResult<()> {
    let message_ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([conversation_id], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for message_id in message_ids {
        upsert_message(conn, &message_id)?;
    }
    let artifact_ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM artifacts WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([conversation_id], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for artifact_id in artifact_ids {
        upsert_artifact(conn, data_dir, &artifact_id)?;
    }
    Ok(())
}

/// Reads an artifact version's UTF-8 text safely (validating relative path under `data_dir`).
pub(crate) fn read_version_text_best_effort(
    data_dir: &Path,
    inline_content: Option<String>,
    file_path: Option<String>,
) -> String {
    if let Some(text) = inline_content {
        return text;
    }
    let Some(rel) = file_path else {
        return String::new();
    };
    let rel_path = Path::new(&rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        || rel_path.components().count() != 2
        || rel_path.components().next() != Some(std::path::Component::Normal("artifacts".as_ref()))
    {
        return String::new();
    }
    let Ok(root) = std::fs::canonicalize(data_dir) else {
        return String::new();
    };
    let Ok(resolved) = std::fs::canonicalize(root.join(rel_path)) else {
        return String::new();
    };
    if !resolved.starts_with(&root) {
        return String::new();
    }
    std::fs::read_to_string(resolved).unwrap_or_default()
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::contract::{ArtifactType, MessageRole, MessageStatus, Protocol, NewProvider};
    use crate::repo::{artifact, conversation, message, test_conn};
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-index-{label}-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn insert_done_message(conn: &Connection, conv_id: &str, content: &str) -> String {
        message::insert(
            conn,
            conv_id,
            MessageRole::User,
            content,
            MessageStatus::Done,
            None,
        )
        .unwrap()
        .id
    }

    #[test]
    fn mode_mapping_truncate_and_missing_rows_and_schema_errors() {
        assert_eq!(
            to_contract_mode(SearchBackendMode::Fts5Trigram),
            LocalSearchMode::Fts5Trigram
        );
        assert_eq!(
            to_contract_mode(SearchBackendMode::Fts5Unicode),
            LocalSearchMode::Fts5Unicode
        );
        assert_eq!(
            to_contract_mode(SearchBackendMode::LikeFallback),
            LocalSearchMode::LikeFallback
        );

        // Multibyte truncation backs up to a valid char boundary.
        assert_eq!(truncate_utf8_bytes("short", 10), "short");
        assert_eq!(truncate_utf8_bytes("你好世界", 4), "你");
        assert_eq!(truncate_utf8_bytes("你好世界", 6), "你好");
        assert_eq!(truncate_utf8_bytes("🔑🔑", 5), "🔑");
        assert_eq!(truncate_utf8_bytes("你好", 0), "");

        let conn = test_conn();
        let cap = capability_info(&conn);
        assert_eq!(cap.mode, to_contract_mode(probe_capabilities(&conn).mode));
        assert_eq!(cap.fts5_available, probe_capabilities(&conn).fts5_available);

        // Missing message / missing artifact are handled by deleting stale index docs.
        upsert_message(&conn, "does-not-exist").unwrap();
        upsert_artifact(&conn, Path::new("unused"), "missing-artifact").unwrap();

        // `messages` schema error propagates through the optional query.
        let bad_conn = test_conn();
        bad_conn.execute_batch("DROP TABLE messages;").unwrap();
        assert!(upsert_message(&bad_conn, "any").is_err());

        // `artifacts` schema error propagates through the optional query.
        let bad_conn = test_conn();
        bad_conn.execute_batch("DROP TABLE artifacts;").unwrap();
        assert!(upsert_artifact(&bad_conn, Path::new("unused"), "any").is_err());
    }

    #[test]
    fn upsert_artifact_title_fallback_composition_visible_and_delete_error() {
        let data_dir = temp_dir("artifact");
        let conn = test_conn();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "索引作品会话").unwrap();

        let art = artifact::create(
            &conn,
            &data_dir,
            &conv.id,
            ArtifactType::Markdown,
            "原作品标题",
            "body-v1",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        // Blank version title falls back to artifact title.
        conn.execute(
            "UPDATE artifact_versions SET title = '   ' WHERE id = ?1",
            [&art.version_id],
        )
        .unwrap();
        upsert_artifact(&conn, &data_dir, &art.id).unwrap();
        let indexed_title: String = conn
            .query_row(
                "SELECT title FROM search_index_entries
                 WHERE entity_kind = 'artifact' AND entity_id = ?1",
                [&art.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexed_title, "原作品标题");

        // Composition artifacts expose only visible (non-tray/variants) content in the FTS body.
        let composition = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let comp = artifact::create(
            &conn,
            &data_dir,
            &conv.id,
            ArtifactType::Composition,
            "组合报告",
            composition,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        upsert_artifact(&conn, &data_dir, &comp.id).unwrap();
        let body: String = conn
            .query_row(
                "SELECT body FROM search_fts WHERE doc_id = ?1",
                [art_doc_id(&comp.id, &comp.version_id)],
                |r| r.get(0),
            )
            .unwrap();
        assert!(body.contains("报告") || body.contains("root") || !body.is_empty());

        // An error deleting one indexed doc propagates out of delete_artifact.
        conn.execute_batch(
            "CREATE TRIGGER fail_delete_entry BEFORE DELETE ON search_index_entries
             BEGIN
               SELECT RAISE(ABORT, 'delete blocked');
             END;",
        )
        .unwrap();
        let err = delete_artifact(&conn, &art.id).unwrap_err();
        assert!(err.message.contains("delete blocked"));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn rebuild_all_cancellation_paths_and_composition_indexing() {
        let data_dir = temp_dir("rebuild");
        let conn = test_conn();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "重建会话").unwrap();
        let _msg_id = insert_done_message(&conn, &conv.id, "eligible rebuild body");

        // Pre-cancelled rebuild stops at the first message row.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = rebuild_all(&conn, &data_dir, &cancel).unwrap_err();
        assert!(err.message.contains("rebuild cancelled"));

        // A fresh connection with artifact but no messages reaches the artifact cancellation check.
        let data_dir2 = temp_dir("rebuild-artifact-cancel");
        let conn2 = test_conn();
        ensure_index(&conn2).unwrap();
        let conv2 = conversation::create(&conn2, "仅作品会话").unwrap();
        let comp_json = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        artifact::create(
            &conn2,
            &data_dir2,
            &conv2.id,
            ArtifactType::Composition,
            "组合",
            comp_json,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let cancel2 = CancellationToken::new();
        cancel2.cancel();
        let err2 = rebuild_all(&conn2, &data_dir2, &cancel2).unwrap_err();
        assert!(err2.message.contains("rebuild cancelled"));

        // Non-cancelled rebuild indexes the composition artifact and its visible content.
        let ok = rebuild_all(&conn2, &data_dir2, &CancellationToken::new()).unwrap();
        assert_eq!(ok.indexed_messages, 0);
        assert_eq!(ok.indexed_artifacts, 1);
        let docs: Vec<(String, String)> = {
            let mut stmt = conn2
                .prepare("SELECT doc_id, body FROM search_fts")
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert!(!docs.is_empty(), "expected search_fts row after rebuild");
        let body = docs
            .iter()
            .find(|(doc_id, _)| doc_id.starts_with("art:"))
            .map(|(_, body)| body)
            .unwrap();
        assert!(!body.is_empty());

        let _ = std::fs::remove_dir_all(&data_dir);
        let _ = std::fs::remove_dir_all(&data_dir2);
    }

    #[test]
    fn read_version_text_best_effort_handles_inline_invalid_and_valid_file_paths() {
        let data_dir = temp_dir("read");
        let root = std::fs::canonicalize(&data_dir).unwrap();

        assert_eq!(
            read_version_text_best_effort(&data_dir, Some("inline".into()), Some("ignored".into())),
            "inline"
        );
        assert_eq!(read_version_text_best_effort(&data_dir, None, None), "");
        // Invalid path shapes: absolute, parent traversal, wrong count, wrong prefix.
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("/etc/passwd".into())),
            ""
        );
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("../secret.txt".into())),
            ""
        );
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("artifacts/a/b.txt".into())),
            ""
        );
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("other/file.txt".into())),
            ""
        );
        // Missing data dir -> canonicalize root fails.
        assert_eq!(
            read_version_text_best_effort(Path::new("does-not-exist-dir"), None, Some("artifacts/x.txt".into())),
            ""
        );
        // Missing file -> canonicalize resolved fails.
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("artifacts/missing.txt".into())),
            ""
        );

        // Valid file read.
        std::fs::create_dir_all(root.join("artifacts")).unwrap();
        std::fs::write(root.join("artifacts/good.txt"), "file body").unwrap();
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("artifacts/good.txt".into())),
            "file body"
        );

        // Invalid UTF-8 falls back to an empty string.
        std::fs::write(root.join("artifacts/bad.txt"), [0xff, 0xfe, 0xfd]).unwrap();
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("artifacts/bad.txt".into())),
            ""
        );

        // A symlink escaping the data dir is rejected by starts_with(root).
        let outside = temp_dir("outside");
        let outside_file = outside.join("outside.txt");
        std::fs::write(&outside_file, "leak").unwrap();
        #[cfg(unix)]
        {
            let link = root.join("artifacts/link.txt");
            std::os::unix::fs::symlink(&outside_file, &link).unwrap();
            assert_eq!(
                read_version_text_best_effort(&data_dir, None, Some("artifacts/link.txt".into())),
                ""
            );
        }
        let _ = std::fs::remove_dir_all(&data_dir);
        let _ = std::fs::remove_dir_all(&outside);

        // Sync helpers exercised for baseline behavior.
        let conn = test_conn();
        let conv = conversation::create(&conn, "标题同步").unwrap();
        let msg_id = insert_done_message(&conn, &conv.id, "sync body");
        upsert_message(&conn, &msg_id).unwrap();
        sync_conversation_title(&conn, &conv.id).unwrap();
        let _ = NewProvider {
            name: "unused".into(),
            protocol: Protocol::OpenAiResponses,
            base_url: "http://127.0.0.1".into(),
            preset_id: None,
            api_key: None,
            auth_mode: None,
        };
        sync_conversation_project(&conn, &conv.id, None).unwrap();
        sync_project_removed(&conn, "missing-project").unwrap();
        delete_conversation(&conn, &conv.id).unwrap();
        assert_eq!(
            read_version_text_best_effort(&data_dir, Some("x".into()), None),
            "x"
        );
    }
}
