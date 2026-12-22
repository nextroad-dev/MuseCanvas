//! Artifact library listing and explicit cross-session/cross-project copying.

use crate::contract::{
    AppError, AppResult, ArtifactCopyResult, ArtifactType, LibraryArtifactItem, LibraryListQuery,
    LibraryListResult, SearchScope,
};
use crate::local_search::index::upsert_artifact;
use crate::local_search::probe::escape_like_literal;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection};
use std::path::Path;
use std::str::FromStr;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 100;

/// Lists current artifacts across All / Project / Conversation scopes with filtering & pagination.
pub fn list_artifacts(
    conn: &Connection,
    query: &LibraryListQuery,
) -> AppResult<LibraryListResult> {
    let mut clauses = vec!["c.deleted_at IS NULL".to_owned()];
    let mut params = Vec::new();

    match query.scope {
        SearchScope::Project => {
            let pid = query
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("projectId is required for project scope"))?;
            clauses.push("c.project_id = ?".to_owned());
            params.push(SqlValue::Text(pid.to_owned()));
        }
        SearchScope::Conversation => {
            let cid = query
                .conversation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::invalid("conversationId is required for conversation scope")
                })?;
            clauses.push("a.conversation_id = ?".to_owned());
            params.push(SqlValue::Text(cid.to_owned()));
        }
        SearchScope::All => {}
    }

    if let Some(art_type) = query.artifact_type {
        clauses.push("a.type = ?".to_owned());
        params.push(SqlValue::Text(art_type.as_str().to_owned()));
    }
    if let Some(from) = query.from_ms {
        clauses.push("a.updated_at >= ?".to_owned());
        params.push(SqlValue::Integer(from));
    }
    if let Some(to) = query.to_ms {
        clauses.push("a.updated_at <= ?".to_owned());
        params.push(SqlValue::Integer(to));
    }
    if let Some(raw_q) = query.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pat = format!("%{}%", escape_like_literal(raw_q));
        clauses.push(
            "(a.title LIKE ? ESCAPE '\\' OR c.title LIKE ? ESCAPE '\\' OR COALESCE(p.name, '') LIKE ? ESCAPE '\\')"
                .to_owned(),
        );
        params.push(SqlValue::Text(pat.clone()));
        params.push(SqlValue::Text(pat.clone()));
        params.push(SqlValue::Text(pat));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let count_sql = format!(
        "SELECT COUNT(*)
         FROM artifacts a
         JOIN conversations c ON c.id = a.conversation_id
         LEFT JOIN projects p ON p.id = c.project_id
         {where_sql}"
    );
    let total: i64 = conn.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;

    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let offset = query.offset.unwrap_or(0) as usize;
    let mut page_params = params;
    page_params.push(SqlValue::Integer((limit + 1) as i64));
    page_params.push(SqlValue::Integer(offset as i64));

    let sql = format!(
        "SELECT a.id, a.conversation_id, c.title, c.project_id, p.name, a.type, a.title,
                a.current_version_id,
                (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = a.id),
                a.updated_at,
                cv.copied_from_artifact_id,
                cv.copied_from_version_id
         FROM artifacts a
         JOIN conversations c ON c.id = a.conversation_id
         LEFT JOIN projects p ON p.id = c.project_id
         LEFT JOIN artifact_versions cv ON cv.id = a.current_version_id
         {where_sql}
         ORDER BY a.updated_at DESC, a.id ASC
         LIMIT ? OFFSET ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut items: Vec<LibraryArtifactItem> = stmt
        .query_map(params_from_iter(page_params.iter()), |row| {
            let art_type_str: String = row.get(5)?;
            let art_type = ArtifactType::from_str(&art_type_str).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            let ver_count: i64 = row.get(8)?;
            Ok(LibraryArtifactItem {
                artifact_id: row.get(0)?,
                conversation_id: row.get(1)?,
                conversation_title: row.get(2)?,
                project_id: row.get(3)?,
                project_name: row.get(4)?,
                r#type: art_type,
                title: row.get(6)?,
                current_version_id: row.get(7)?,
                version_count: u32::try_from(ver_count.max(1)).unwrap_or(u32::MAX),
                updated_at: row.get(9)?,
                copied_from_artifact_id: row.get(10)?,
                copied_from_version_id: row.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let has_more = items.len() > limit;
    if has_more {
        items.truncate(limit);
    }

    Ok(LibraryListResult {
        items,
        total: u64::try_from(total.max(0)).unwrap_or(0),
        has_more,
    })
}

/// Explicitly copies an artifact (or specific historical version) into `target_conversation_id`.
///
/// Guarantees:
/// - Creates an independent NEW artifact ID + v1 in `target_conversation_id`.
/// - Persists `copied_from_artifact_id`, `copied_from_version_id`, and `copied_from_conversation_id`
///   without cascading FKs so later edits or deletion of the original never affect the copy.
/// - Leaves the original artifact and version completely untouched.
/// - Indexes the new artifact immediately in `local_search`.
pub fn copy_artifact_to_conversation(
    conn: &Connection,
    data_dir: &Path,
    source_artifact_id: &str,
    source_version_id: Option<&str>,
    target_conversation_id: &str,
) -> AppResult<ArtifactCopyResult> {
    // Verify target conversation exists up front.
    crate::repo::conversation::get(conn, target_conversation_id)?;
    // Read & verify integrity hash of the exact source version.
    let source_doc =
        crate::repo::artifact::read(conn, data_dir, source_artifact_id, source_version_id)?;
    let summary = format!("复制自 v{}", source_doc.version_number);

    let created = crate::repo::artifact::create_with_summary(
        conn,
        data_dir,
        target_conversation_id,
        source_doc.r#type,
        &source_doc.title,
        &source_doc.content,
        source_doc.language.as_deref(),
        "user",
        Some(&summary),
        None,
        None,
        None,
        None,
    )?;

    let finalize = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE artifact_versions
             SET copied_from_artifact_id = ?1,
                 copied_from_version_id = ?2,
                 copied_from_conversation_id = ?3
             WHERE id = ?4",
            params![
                source_doc.id,
                source_doc.version_id,
                source_doc.conversation_id,
                created.version_id,
            ],
        )?;

        // Copy retained source citation bindings from the exact source version so provenance stays traceable.
        let copied_sources: Vec<(String, String, String, Option<i64>, Option<String>, String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT source_id, local_label, label_group, position, anchor_json, verification_status, created_at
                 FROM artifact_version_sources
                 WHERE version_id = ?1",
            )?;
            let rows = stmt.query_map([&source_doc.version_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (src_id, label, group, pos, anchor, status, created_at) in copied_sources {
            let binding_id = crate::repo::new_id();
            tx.execute(
                "INSERT INTO artifact_version_sources
                 (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    binding_id,
                    created.id,
                    created.version_id,
                    src_id,
                    label,
                    group,
                    pos,
                    anchor,
                    status,
                    created_at
                ],
            )?;
        }

        upsert_artifact(&tx, data_dir, &created.id)?;
        tx.commit()?;
        Ok(())
    })();

    if let Err(err) = finalize {
        // Compensate so no orphan v1 without `copied_from_*` provenance or source bindings survives.
        let file_rel: Option<String> = conn
            .query_row(
                "SELECT file_path FROM artifact_versions WHERE id = ?1",
                [&created.version_id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let _ = conn.execute("DELETE FROM artifacts WHERE id = ?1", [&created.id]);
        let _ = crate::local_search::index::delete_artifact(conn, &created.id);
        if let Some(rel) = file_rel {
            let rel_path = Path::new(&rel);
            if !rel_path.is_absolute()
                && rel_path.components().count() == 2
                && rel_path.components().next()
                    == Some(std::path::Component::Normal("artifacts".as_ref()))
            {
                if let (Ok(root), Ok(resolved)) = (
                    std::fs::canonicalize(data_dir),
                    std::fs::canonicalize(data_dir.join(rel_path)),
                ) {
                    if resolved.starts_with(&root) {
                        let _ = std::fs::remove_file(resolved);
                    }
                }
            }
        }
        return Err(err);
    }

    Ok(ArtifactCopyResult {
        artifact: created,
        copied_from_artifact_id: source_doc.id,
        copied_from_version_id: source_doc.version_id,
        copied_from_conversation_id: source_doc.conversation_id,
    })
}
