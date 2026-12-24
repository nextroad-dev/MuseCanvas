//! Scoped, filterable, paginated, cancellable offline search execution.

use crate::contract::{
    AppError, AppResult, ArtifactType, LocalSearchHit, LocalSearchQuery, LocalSearchResult,
    SearchEntityKind, SearchScope,
};
use crate::local_search::index::{ensure_index, read_version_text_best_effort, to_contract_mode};
use crate::local_search::probe::{build_snippet, plan_query, split_terms, QueryPlan};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use std::path::Path;
use std::str::FromStr;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

const DEFAULT_LIMIT: u32 = 30;
const MAX_LIMIT: u32 = 100;
const FALLBACK_CHUNK_SIZE: i64 = 1_000;
const FALLBACK_MAX_SCAN_ROWS: usize = 50_000;
const SNIPPET_MAX_CHARS: usize = 160;

struct EntryMeta {
    doc_id: String,
    entity_kind: String,
    entity_id: String,
    conversation_id: String,
    conversation_title: String,
    project_id: Option<String>,
    project_name: Option<String>,
    version_id: Option<String>,
    version_number: Option<u32>,
    is_current_version: bool,
    artifact_type: Option<ArtifactType>,
    title: String,
    timestamp: i64,
}

fn cancelled_result(mode: crate::contract::LocalSearchMode, started: Instant) -> LocalSearchResult {
    LocalSearchResult {
        mode,
        hits: Vec::new(),
        total_approx: 0,
        has_more: false,
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled: true,
    }
}

/// Executes a local search query against messages and artifacts.
/// Strictly enforces scope filters (`project` / `conversation`) so results never leak across projects.
pub fn search(
    conn: &Connection,
    data_dir: &Path,
    query: &LocalSearchQuery,
    cancel: &CancellationToken,
) -> AppResult<LocalSearchResult> {
    let started = Instant::now();
    let (cap, needs_rebuild) = ensure_index(conn)?;
    let mode = to_contract_mode(cap.mode);

    if cancel.is_cancelled() {
        return Ok(cancelled_result(mode, started));
    }

    if needs_rebuild {
        if let Err(err) = crate::local_search::index::rebuild_all(conn, data_dir, cancel) {
            if cancel.is_cancelled() {
                return Ok(cancelled_result(mode, started));
            }
            return Err(err);
        }
    }

    // Validate scope parameters strictly so callers cannot accidentally widen scoped queries.
    let scoped_project_id = match query.scope {
        SearchScope::Project => {
            let pid = query
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("projectId is required for project search scope"))?;
            Some(pid)
        }
        SearchScope::All | SearchScope::Conversation => None,
    };
    let scoped_conversation_id = match query.scope {
        SearchScope::Conversation => {
            let cid = query
                .conversation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::invalid("conversationId is required for conversation search scope")
                })?;
            Some(cid)
        }
        SearchScope::All | SearchScope::Project => None,
    };

    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let offset = query.offset.unwrap_or(0) as usize;
    let effective_kind = if query.artifact_type.is_some() {
        SearchEntityKind::Artifact
    } else {
        query.entity_kind
    };
    let terms = split_terms(&query.query);
    let plan = plan_query(cap, &query.query);

    let (entries, total_approx, has_more, cancelled) = match plan {
        QueryPlan::Empty => {
            let (rows, total, more) = run_empty_query(
                conn,
                scoped_project_id,
                scoped_conversation_id,
                effective_kind,
                query.artifact_type,
                query.include_historical_versions,
                query.from_ms,
                query.to_ms,
                limit,
                offset,
            )?;
            (rows, total, more, false)
        }
        QueryPlan::FtsMatch {
            match_expr,
            verify_literals,
        } => {
            let (rows, total, more, did_cancel) = run_fts_query(
                conn,
                data_dir,
                &match_expr,
                &verify_literals,
                scoped_project_id,
                scoped_conversation_id,
                effective_kind,
                query.artifact_type,
                query.include_historical_versions,
                query.from_ms,
                query.to_ms,
                limit,
                offset,
                cancel,
            )?;
            (rows, total, more, did_cancel)
        }
        QueryPlan::LikeFallback {
            patterns,
            terms: lower_terms,
        } => {
            let (rows, total, more, did_cancel) = run_like_fallback(
                conn,
                data_dir,
                &patterns,
                &lower_terms,
                scoped_project_id,
                scoped_conversation_id,
                effective_kind,
                query.artifact_type,
                query.include_historical_versions,
                query.from_ms,
                query.to_ms,
                limit,
                offset,
                cancel,
            )?;
            (rows, total, more, did_cancel)
        }
    };

    if cancelled {
        return Ok(cancelled_result(mode, started));
    }

    let mut hits = Vec::with_capacity(entries.len());
    for entry in entries {
        if cancel.is_cancelled() {
            return Ok(cancelled_result(mode, started));
        }
        let body = load_authoritative_body(conn, data_dir, &entry);
        let snippet = build_snippet(&body, &terms, SNIPPET_MAX_CHARS);
        hits.push(LocalSearchHit {
            doc_id: entry.doc_id,
            entity_kind: entry.entity_kind,
            entity_id: entry.entity_id,
            conversation_id: entry.conversation_id,
            conversation_title: entry.conversation_title,
            project_id: entry.project_id,
            project_name: entry.project_name,
            version_id: entry.version_id,
            version_number: entry.version_number,
            is_current_version: entry.is_current_version,
            artifact_type: entry.artifact_type,
            title: entry.title,
            snippet,
            timestamp: entry.timestamp,
        });
    }

    Ok(LocalSearchResult {
        mode,
        hits,
        total_approx,
        has_more,
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled: false,
    })
}

fn push_common_filters(
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlValue>,
    project_id: Option<&str>,
    conversation_id: Option<&str>,
    entity_kind: SearchEntityKind,
    artifact_type: Option<ArtifactType>,
    include_historical: bool,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
) {
    if let Some(pid) = project_id {
        clauses.push("e.project_id = ?".to_owned());
        params.push(SqlValue::Text(pid.to_owned()));
    }
    if let Some(cid) = conversation_id {
        clauses.push("e.conversation_id = ?".to_owned());
        params.push(SqlValue::Text(cid.to_owned()));
    }
    match entity_kind {
        SearchEntityKind::All => {}
        SearchEntityKind::Message => clauses.push("e.entity_kind = 'message'".to_owned()),
        SearchEntityKind::Artifact => clauses.push("e.entity_kind = 'artifact'".to_owned()),
    }
    if let Some(art_type) = artifact_type {
        clauses.push("e.artifact_type = ?".to_owned());
        params.push(SqlValue::Text(art_type.as_str().to_owned()));
    }
    if !include_historical {
        clauses.push("e.is_current_version = 1".to_owned());
    }
    if let Some(from) = from_ms {
        clauses.push("e.updated_at >= ?".to_owned());
        params.push(SqlValue::Integer(from));
    }
    if let Some(to) = to_ms {
        clauses.push("e.updated_at <= ?".to_owned());
        params.push(SqlValue::Integer(to));
    }
}

fn map_entry_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EntryMeta> {
    let ver_num: Option<i64> = row.get(8)?;
    let is_cur: i64 = row.get(9)?;
    let art_type_str: Option<String> = row.get(10)?;
    let artifact_type = art_type_str
        .as_deref()
        .map(ArtifactType::from_str)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(e))
        })?;
    Ok(EntryMeta {
        doc_id: row.get(0)?,
        entity_kind: row.get(1)?,
        entity_id: row.get(2)?,
        conversation_id: row.get(3)?,
        conversation_title: row.get(4)?,
        project_id: row.get(5)?,
        project_name: row.get(6)?,
        version_id: row.get(7)?,
        version_number: ver_num.and_then(|v| u32::try_from(v).ok()),
        is_current_version: is_cur != 0,
        artifact_type,
        title: row.get(11)?,
        timestamp: row.get(12)?,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_empty_query(
    conn: &Connection,
    project_id: Option<&str>,
    conversation_id: Option<&str>,
    entity_kind: SearchEntityKind,
    artifact_type: Option<ArtifactType>,
    include_historical: bool,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: usize,
    offset: usize,
) -> AppResult<(Vec<EntryMeta>, u64, bool)> {
    let mut clauses = vec!["c.deleted_at IS NULL".to_owned()];
    let mut params = Vec::new();
    push_common_filters(
        &mut clauses,
        &mut params,
        project_id,
        conversation_id,
        entity_kind,
        artifact_type,
        include_historical,
        from_ms,
        to_ms,
    );
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let count_sql = format!(
        "SELECT COUNT(*) FROM search_index_entries e
         JOIN conversations c ON c.id = e.conversation_id
         {where_sql}"
    );
    let total: i64 = conn.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;

    let mut page_params = params;
    page_params.push(SqlValue::Integer((limit + 1) as i64));
    page_params.push(SqlValue::Integer(offset as i64));
    let sql = format!(
        "SELECT e.doc_id, e.entity_kind, e.entity_id, e.conversation_id, c.title,
                e.project_id, p.name, e.version_id, e.version_number, e.is_current_version,
                e.artifact_type, e.title, e.updated_at
         FROM search_index_entries e
         JOIN conversations c ON c.id = e.conversation_id
         LEFT JOIN projects p ON p.id = e.project_id
         {where_sql}
         ORDER BY e.updated_at DESC, e.doc_id DESC
         LIMIT ? OFFSET ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows: Vec<EntryMeta> = stmt
        .query_map(params_from_iter(page_params.iter()), map_entry_row)?
        .collect::<rusqlite::Result<_>>()?;
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    Ok((rows, u64::try_from(total.max(0)).unwrap_or(0), has_more))
}

#[allow(clippy::too_many_arguments)]
fn run_fts_query(
    conn: &Connection,
    data_dir: &Path,
    match_expr: &str,
    verify_literals: &[String],
    project_id: Option<&str>,
    conversation_id: Option<&str>,
    entity_kind: SearchEntityKind,
    artifact_type: Option<ArtifactType>,
    include_historical: bool,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: usize,
    offset: usize,
    cancel: &CancellationToken,
) -> AppResult<(Vec<EntryMeta>, u64, bool, bool)> {
    let mut clauses = vec!["search_fts MATCH ?".to_owned(), "c.deleted_at IS NULL".to_owned()];
    let mut params = vec![SqlValue::Text(match_expr.to_owned())];
    push_common_filters(
        &mut clauses,
        &mut params,
        project_id,
        conversation_id,
        entity_kind,
        artifact_type,
        include_historical,
        from_ms,
        to_ms,
    );
    let where_sql = format!("WHERE {}", clauses.join(" AND "));

    if verify_literals.is_empty() {
        let count_sql = format!(
            "SELECT COUNT(*)
             FROM search_fts
             JOIN search_index_entries e ON e.doc_id = search_fts.doc_id
             JOIN conversations c ON c.id = e.conversation_id
             {where_sql}"
        );
        let total: i64 =
            conn.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;
        if cancel.is_cancelled() {
            return Ok((Vec::new(), 0, false, true));
        }

        let mut page_params = params;
        page_params.push(SqlValue::Integer((limit + 1) as i64));
        page_params.push(SqlValue::Integer(offset as i64));
        let sql = format!(
            "SELECT e.doc_id, e.entity_kind, e.entity_id, e.conversation_id, c.title,
                    e.project_id, p.name, e.version_id, e.version_number, e.is_current_version,
                    e.artifact_type, e.title, e.updated_at
             FROM search_fts
             JOIN search_index_entries e ON e.doc_id = search_fts.doc_id
             JOIN conversations c ON c.id = e.conversation_id
             LEFT JOIN projects p ON p.id = e.project_id
             {where_sql}
             ORDER BY bm25(search_fts), e.updated_at DESC
             LIMIT ? OFFSET ?"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows: Vec<EntryMeta> = stmt
            .query_map(params_from_iter(page_params.iter()), map_entry_row)?
            .collect::<rusqlite::Result<_>>()?;
        let has_more = rows.len() > limit;
        if has_more {
            rows.truncate(limit);
        }
        return Ok((
            rows,
            u64::try_from(total.max(0)).unwrap_or(0),
            has_more,
            false,
        ));
    }

    // Verified post-filter path (e.g. unicode61) for exact literal containment.
    const VERIFY_CANDIDATE_CAP: usize = 500;
    let sql = format!(
        "SELECT e.doc_id, e.entity_kind, e.entity_id, e.conversation_id, c.title,
                e.project_id, p.name, e.version_id, e.version_number, e.is_current_version,
                e.artifact_type, e.title, e.updated_at
         FROM search_fts
         JOIN search_index_entries e ON e.doc_id = search_fts.doc_id
         JOIN conversations c ON c.id = e.conversation_id
         LEFT JOIN projects p ON p.id = e.project_id
         {where_sql}
         ORDER BY bm25(search_fts), e.updated_at DESC
         LIMIT {}",
        VERIFY_CANDIDATE_CAP + 1
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut candidates: Vec<EntryMeta> = stmt
        .query_map(params_from_iter(params.iter()), map_entry_row)?
        .collect::<rusqlite::Result<_>>()?;
    let candidate_cap_hit = candidates.len() > VERIFY_CANDIDATE_CAP;
    if candidate_cap_hit {
        candidates.truncate(VERIFY_CANDIDATE_CAP);
    }
    let mut matched = Vec::new();
    for entry in candidates {
        if cancel.is_cancelled() {
            return Ok((Vec::new(), 0, false, true));
        }
        let body = load_authoritative_body(conn, data_dir, &entry);
        let hay_title = entry.title.to_lowercase();
        let hay_body = body.to_lowercase();
        if verify_literals
            .iter()
            .all(|term| hay_title.contains(term.as_str()) || hay_body.contains(term.as_str()))
        {
            matched.push(entry);
        }
    }
    let total = matched.len() as u64;
    let slice: Vec<EntryMeta> = matched.into_iter().skip(offset).take(limit + 1).collect();
    let has_more = slice.len() > limit || candidate_cap_hit;
    let page = slice.into_iter().take(limit).collect();
    Ok((page, total, has_more, false))
}

/// Bounded, chunked, cancellable parameterized `LIKE ... ESCAPE '\'` scan.
/// Joins directly against `messages` and `artifact_versions` (plus safe disk reads for
/// off-DB artifact versions) so no permanent duplicate body column is needed.
#[allow(clippy::too_many_arguments)]
fn run_like_fallback(
    conn: &Connection,
    data_dir: &Path,
    patterns: &[String],
    lower_terms: &[String],
    project_id: Option<&str>,
    conversation_id: Option<&str>,
    entity_kind: SearchEntityKind,
    artifact_type: Option<ArtifactType>,
    include_historical: bool,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: usize,
    offset: usize,
    cancel: &CancellationToken,
) -> AppResult<(Vec<EntryMeta>, u64, bool, bool)> {
    let mut base_clauses = vec!["c.deleted_at IS NULL".to_owned()];
    let mut base_params = Vec::new();
    push_common_filters(
        &mut base_clauses,
        &mut base_params,
        project_id,
        conversation_id,
        entity_kind,
        artifact_type,
        include_historical,
        from_ms,
        to_ms,
    );

    let mut page: Vec<EntryMeta> = Vec::with_capacity(limit);
    let mut total_matches: u64 = 0;
    let mut scanned: usize = 0;
    let mut has_more = false;
    let mut cursor: Option<(i64, String)> = None;

    // Fast SQL filter for inline content; off-DB artifacts (v.file_path IS NOT NULL) are
    // also checked safely in Rust.
    let mut like_clauses = Vec::with_capacity(patterns.len());
    for _ in patterns {
        like_clauses.push(
            "(e.title LIKE ? ESCAPE '\\' OR COALESCE(m.content, v.content, '') LIKE ? ESCAPE '\\' OR v.file_path IS NOT NULL)",
        );
    }
    let like_sql = like_clauses.join(" AND ");

    loop {
        if cancel.is_cancelled() {
            return Ok((Vec::new(), 0, false, true));
        }
        if scanned >= FALLBACK_MAX_SCAN_ROWS {
            has_more = true;
            break;
        }

        let mut clauses = base_clauses.clone();
        let mut params = base_params.clone();
        if let Some((ts, ref doc_id)) = cursor {
            clauses.push("(e.updated_at < ? OR (e.updated_at = ? AND e.doc_id < ?))".to_owned());
            params.push(SqlValue::Integer(ts));
            params.push(SqlValue::Integer(ts));
            params.push(SqlValue::Text(doc_id.clone()));
        }
        clauses.push(format!("({like_sql})"));
        for pat in patterns {
            params.push(SqlValue::Text(pat.clone()));
            params.push(SqlValue::Text(pat.clone()));
        }
        params.push(SqlValue::Integer(FALLBACK_CHUNK_SIZE));

        let sql = format!(
            "SELECT e.doc_id, e.entity_kind, e.entity_id, e.conversation_id, c.title,
                    e.project_id, p.name, e.version_id, e.version_number, e.is_current_version,
                    e.artifact_type, e.title, e.updated_at,
                    CASE WHEN e.entity_kind = 'artifact' THEN v.file_path ELSE NULL END,
                    CASE WHEN e.entity_kind = 'message' THEN m.content ELSE COALESCE(v.content, '') END
             FROM search_index_entries e
             JOIN conversations c ON c.id = e.conversation_id
             LEFT JOIN projects p ON p.id = e.project_id
             LEFT JOIN messages m ON e.entity_kind = 'message' AND m.id = e.entity_id
             LEFT JOIN artifact_versions v ON e.entity_kind = 'artifact' AND v.id = e.version_id
             WHERE {}
             ORDER BY e.updated_at DESC, e.doc_id DESC
             LIMIT ?",
            clauses.join(" AND ")
        );

        let mut stmt = conn.prepare(&sql)?;
        let chunk = stmt
            .query_map(params_from_iter(params.iter()), |row| {
                let entry = map_entry_row(row)?;
                let file_path: Option<String> = row.get(13)?;
                let inline_body: String = row.get(14)?;
                Ok((entry, file_path, inline_body))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        if chunk.is_empty() {
            break;
        }
        let chunk_len = chunk.len();
        scanned += chunk_len;
        if let Some((last, _, _)) = chunk.last() {
            cursor = Some((last.timestamp, last.doc_id.clone()));
        }

        for (entry, file_path, inline_body) in chunk {
            if cancel.is_cancelled() {
                return Ok((Vec::new(), 0, false, true));
            }
            // Verify off-DB artifact files (and exact Unicode lowercase match).
            let matches_all = if let Some(rel) = file_path {
                let disk_body = read_version_text_best_effort(data_dir, None, Some(rel));
                let hay_t = entry.title.to_lowercase();
                let hay_b = searchable(entry.artifact_type,disk_body).to_lowercase();
                lower_terms
                    .iter()
                    .all(|t| hay_t.contains(t.as_str()) || hay_b.contains(t.as_str()))
            } else {
                let hay_t = entry.title.to_lowercase();
                let hay_b = searchable(entry.artifact_type,inline_body).to_lowercase();
                lower_terms
                    .iter()
                    .all(|t| hay_t.contains(t.as_str()) || hay_b.contains(t.as_str()))
            };

            if !matches_all {
                continue;
            }
            if (total_matches as usize) >= offset && page.len() < limit {
                page.push(entry);
            } else if (total_matches as usize) >= offset + limit {
                has_more = true;
            }
            total_matches += 1;
        }

        if (chunk_len as i64) < FALLBACK_CHUNK_SIZE {
            break;
        }
        // Stop scanning once we have filled the requested page and confirmed whether more exist.
        if has_more && page.len() >= limit {
            break;
        }
    }

    Ok((page, total_matches, has_more, false))
}

fn load_authoritative_body(conn: &Connection, data_dir: &Path, entry: &EntryMeta) -> String {
    if entry.entity_kind == "message" {
        return conn
            .query_row(
                "SELECT content FROM messages WHERE id = ?1",
                [&entry.entity_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default();
    }
    let Some(version_id) = entry.version_id.as_deref() else {
        return String::new();
    };
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT content, file_path FROM artifact_versions WHERE id = ?1",
            [version_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((inline, file_path)) = row else {
        return String::new();
    };
    searchable(entry.artifact_type,read_version_text_best_effort(data_dir, inline, file_path))
}

fn searchable(kind:Option<ArtifactType>,body:String)->String{
    if kind==Some(ArtifactType::Composition){
        crate::artifact_spec::composer::visible(&body).unwrap_or_default()
    }else{body}
}

#[cfg(test)]
mod inline_tests {
    use super::*;
    use crate::contract::{MessageRole, MessageStatus};
    use crate::local_search::index::{ensure_index, upsert_message};
    use crate::repo::{conversation, message, test_conn};
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-query-{label}-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn verified_fts_post_filter_cancel_and_bad_row_paths() {
        let data_dir = temp_dir("verify");
        let conn = test_conn();
        let cancel = CancellationToken::new();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "验证会话").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "verified NEEDLE body",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        upsert_message(&conn, &msg.id).unwrap();

        // Non-empty verify_literals enters the verified post-filter branch.
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancel,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(total, 1);
        assert!(!has_more);
        assert!(!cancelled);

        // Offset past matches returns empty page but keeps total.
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            5,
            &cancel,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 1);
        assert!(!has_more);
        assert!(!cancelled);

        // Row fails literal verification -> excluded from matched rows.
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &["needle".to_owned(), "absent".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancel,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 0);
        assert!(!has_more);
        assert!(!cancelled);

        // limit=0 makes slice length > limit so has_more is true while page is empty.
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            0,
            0,
            &cancel,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 1);
        assert!(has_more);
        assert!(!cancelled);

        // Pre-cancelled token aborts inside the verify candidate loop.
        let cancelled_token = CancellationToken::new();
        cancelled_token.cancel();
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancelled_token,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 0);
        assert!(!has_more);
        assert!(cancelled);

        // Pre-cancelled token aborts the non-verified branch right after counting.
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &[],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancelled_token,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 0);
        assert!(!has_more);
        assert!(cancelled);

        // Corrupt artifact_type in matching entry propagates a query mapping error.
        conn.execute(
            "UPDATE search_index_entries SET artifact_type = 'bogusType' WHERE doc_id = ?1",
            [format!("msg:{}", msg.id)],
        )
        .unwrap();
        let err = match run_fts_query(
            &conn,
            &data_dir,
            "\"NEEDLE\"",
            &[],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancel,
        ) {
            Err(err) => err,
            Ok(_) => panic!("expected corrupted artifact_type to fail"),
        };
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn like_fallback_cancellation_chunk_boundary_and_scan_cap() {
        let data_dir = temp_dir("fallback");
        let conn = test_conn();
        let cancel = CancellationToken::new();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "回退会话").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "fallback BODY_TOKEN",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        upsert_message(&conn, &msg.id).unwrap();

        let cancelled_token = CancellationToken::new();
        cancelled_token.cancel();
        let (_rows, _total, _more, cancelled) = run_like_fallback(
            &conn,
            &data_dir,
            &["%body%".to_owned()],
            &["body".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancelled_token,
        )
        .unwrap();
        assert!(cancelled);

        // Insert 50k matching entries (missing message rows, matching title/literal)
        // with a huge offset so scanning hits FALLBACK_MAX_SCAN_ROWS without filling a page.
        {
            let tx = conn.unchecked_transaction().unwrap();
            let mut stmt = tx
                .prepare(
                    "INSERT INTO search_index_entries
                     (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
                      is_current_version, artifact_type, title, created_at, updated_at)
                     VALUES (?1, 'artifact', ?2, ?3, NULL, NULL, NULL, 1, NULL, 'x-match', ?4, ?4)",
                )
                .unwrap();
            for i in 0..50_000i64 {
                stmt.execute(rusqlite::params![
                    format!("doc-scan-{i:05}"),
                    format!("missing-art-{i}"),
                    conv.id,
                    i
                ])
                .unwrap();
            }
            drop(stmt);
            tx.commit().unwrap();
        }
        let (rows, total, has_more, cancelled) = run_like_fallback(
            &conn,
            &data_dir,
            &["%x%".to_owned()],
            &["x".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            true,
            None,
            None,
            10,
            1_000_000,
            &cancel,
        )
        .unwrap();
        assert!(rows.is_empty());
        assert_eq!(total, 50_000);
        assert!(has_more);
        assert!(!cancelled);

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::contract::{
        ArtifactType, LocalSearchQuery, MessageRole, MessageStatus, SearchEntityKind,
        SearchScope,
    };
    use crate::local_search::index::{ensure_index, upsert_artifact, upsert_message};
    use crate::repo::{artifact, conversation, message, test_conn};
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-query-cov-{label}-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn query_base(query: &str, scope: SearchScope) -> LocalSearchQuery {
        LocalSearchQuery {
            query: query.to_owned(),
            scope,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::All,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        }
    }

    #[test]
    fn search_scope_validation_conversation_time_filters_and_empty_pagination() {
        let data_dir = temp_dir("scope-empty");
        let conn = test_conn();
        let conv = conversation::create(&conn, "对话范围").unwrap();
        for body in ["first empty query body", "second empty query body"] {
            let m = message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                body,
                MessageStatus::Done,
                None,
            )
            .unwrap();
            upsert_message(&conn, &m.id).unwrap();
        }
        let cancel = CancellationToken::new();

        // Invalid project scope fails before query execution.
        for pid in [None, Some(String::new()), Some("   ".to_owned())] {
            let mut q = query_base("", SearchScope::Project);
            q.project_id = pid;
            let err = search(&conn, &data_dir, &q, &cancel).unwrap_err();
            assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
            assert!(err.message.contains("projectId is required"));
        }
        // Invalid conversation scope fails before query execution.
        for cid in [None, Some(String::new()), Some("\t".to_owned())] {
            let mut q = query_base("", SearchScope::Conversation);
            q.conversation_id = cid;
            let err = search(&conn, &data_dir, &q, &cancel).unwrap_err();
            assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
            assert!(err.message.contains("conversationId is required"));
        }

        // Valid conversation scope with time bounds and limit=1 exercises filter builders and has_more.
        let mut q = query_base("", SearchScope::Conversation);
        q.conversation_id = Some(conv.id.clone());
        q.from_ms = Some(0);
        q.to_ms = Some(i64::MAX);
        q.limit = Some(1);
        let res = search(&conn, &data_dir, &q, &cancel).unwrap();
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.total_approx, 2);
        assert!(res.has_more);
        assert!(!res.cancelled);

        // Corrupt artifact_type makes the empty-query row mapper fail.
        conn.execute(
            "UPDATE search_index_entries SET artifact_type = 'bogusType'
             WHERE entity_kind = 'message'",
            [],
        )
        .unwrap();
        let err = search(&conn, &data_dir, &q, &cancel).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn search_surfaces_non_cancelled_rebuild_errors() {
        let data_dir = temp_dir("rebuild-err");
        let conn = test_conn();
        let conv = conversation::create(&conn, "错误会话").unwrap();
        let m = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "trigger rebuild error",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_index_insert BEFORE INSERT ON search_index_entries
             BEGIN
               SELECT RAISE(ABORT, 'index insert blocked');
             END;",
        )
        .unwrap();
        let err = search(
            &conn,
            &data_dir,
            &query_base("trigger", SearchScope::All),
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(err.message.contains("index insert blocked"));
        // Keep the message referenced so it isn't optimized away by future edits.
        assert!(!m.id.is_empty());
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn fts_verify_candidate_cap_and_corrupt_type_error() {
        let data_dir = temp_dir("verify-cap");
        let conn = test_conn();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "候选上限").unwrap();
        {
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..501 {
                let doc_id = format!("msg:cap-{i:04}");
                tx.execute(
                    "INSERT INTO search_index_entries
                     (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
                      is_current_version, artifact_type, title, created_at, updated_at)
                     VALUES (?1, 'message', ?2, ?3, NULL, NULL, NULL, 1, NULL, 'needle title', 1000, 1000)",
                    rusqlite::params![doc_id, format!("cap-{i:04}"), conv.id],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO search_fts (doc_id, title, body) VALUES (?1, 'needle title', 'needle body')",
                    [&doc_id],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        let cancel = CancellationToken::new();
        let (rows, total, has_more, cancelled) = run_fts_query(
            &conn,
            &data_dir,
            "\"needle\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancel,
        )
        .unwrap();
        assert_eq!(rows.len(), 10);
        assert_eq!(total, 500);
        assert!(has_more);
        assert!(!cancelled);

        // Corrupt artifact_type causes map_entry_row to error during verify collection.
        conn.execute(
            "UPDATE search_index_entries SET artifact_type = 'bogusType'
             WHERE doc_id = 'msg:cap-0000'",
            [],
        )
        .unwrap();
        let err = match run_fts_query(
            &conn,
            &data_dir,
            "\"needle\"",
            &["needle".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            10,
            0,
            &cancel,
        ) {
            Err(e) => e,
            Ok(_) => panic!("expected corrupt artifact_type error"),
        };
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn like_fallback_offdb_artifacts_empty_chunk_and_page_full_break() {
        let data_dir = temp_dir("fallback-kinds");
        let conn = test_conn();
        ensure_index(&conn).unwrap();
        let conv = conversation::create(&conn, "回退会话").unwrap();
        let cancel = CancellationToken::new();

        // Empty chunk: no row matches a short (fallback) query.
        let m = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "nothing relevant",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        upsert_message(&conn, &m.id).unwrap();
        let mut q = query_base("zz", SearchScope::All);
        q.limit = Some(10);
        let empty = search(&conn, &data_dir, &q, &cancel).unwrap();
        assert!(empty.hits.is_empty());

        // Off-DB artifacts with large files are verified in Rust (match, non-match continue).
        let large_match = format!("zz {} tail", "a".repeat(300 * 1024));
        let large_skip = "b".repeat(300 * 1024);
        let art_match = artifact::create(
            &conn,
            &data_dir,
            &conv.id,
            ArtifactType::Markdown,
            "large match",
            &large_match,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let art_skip = artifact::create(
            &conn,
            &data_dir,
            &conv.id,
            ArtifactType::Markdown,
            "large skip",
            &large_skip,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        upsert_artifact(&conn, &data_dir, &art_match.id).unwrap();
        upsert_artifact(&conn, &data_dir, &art_skip.id).unwrap();
        let hit = search(&conn, &data_dir, &q, &cancel).unwrap();
        assert_eq!(hit.hits.len(), 1);
        assert_eq!(hit.hits[0].entity_id, art_match.id);

        // A full 1000-row chunk with a filled page stops scanning with has_more=true.
        {
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..1000 {
                tx.execute(
                    "INSERT INTO search_index_entries
                     (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
                      is_current_version, artifact_type, title, created_at, updated_at)
                     VALUES (?1, 'artifact', ?2, ?3, NULL, NULL, NULL, 1, NULL, 'zz bulk title', 2000, ?4)",
                    rusqlite::params![
                        format!("art:bulk-{i:04}"),
                        format!("bulk-{i:04}"),
                        conv.id,
                        3000 + i as i64
                    ],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        let (page, total, has_more, cancelled) = run_like_fallback(
            &conn,
            &data_dir,
            &["%zz%".to_owned()],
            &["zz".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            1,
            0,
            &cancel,
        )
        .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(total, 999);
        assert!(has_more);
        assert!(!cancelled);

        // Corrupt artifact_type propagates out of the fallback row mapper.
        conn.execute(
            "UPDATE search_index_entries SET artifact_type = 'badType'
             WHERE doc_id LIKE 'art:bulk-%'",
            [],
        )
        .unwrap();
        let err = match run_like_fallback(
            &conn,
            &data_dir,
            &["%zz%".to_owned()],
            &["zz".to_owned()],
            None,
            None,
            SearchEntityKind::All,
            None,
            false,
            None,
            None,
            1,
            0,
            &cancel,
        ) {
            Err(err) => err,
            Ok(_) => panic!("expected corrupt artifact_type error"),
        };
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn load_authoritative_body_handles_missing_versions_and_composition_visibility() {
        let data_dir = temp_dir("authoritative");
        let conn = test_conn();
        let conv = conversation::create(&conn, "正文加载").unwrap();
        let entry = |entity_kind: &str,
                     version_id: Option<&str>,
                     artifact_type: Option<ArtifactType>| EntryMeta {
            doc_id: "doc".into(),
            entity_kind: entity_kind.into(),
            entity_id: "entity".into(),
            conversation_id: conv.id.clone(),
            conversation_title: "conv".into(),
            project_id: None,
            project_name: None,
            version_id: version_id.map(str::to_owned),
            version_number: None,
            is_current_version: true,
            artifact_type,
            title: "title".into(),
            timestamp: 1,
        };

        // Missing message row falls back to empty.
        assert_eq!(
            load_authoritative_body(&conn, &data_dir, &entry("message", None, None)),
            ""
        );
        // Artifact without version id returns empty.
        assert_eq!(
            load_authoritative_body(&conn, &data_dir, &entry("artifact", None, None)),
            ""
        );
        // Artifact version missing from DB returns empty.
        assert_eq!(
            load_authoritative_body(
                &conn,
                &data_dir,
                &entry("artifact", Some("missing-version"), None)
            ),
            ""
        );

        // Composition artifacts expose visible content only.
        let comp_json = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let comp = artifact::create(
            &conn,
            &data_dir,
            &conv.id,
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
        let body = load_authoritative_body(
            &conn,
            &data_dir,
            &entry(
                "artifact",
                Some(&comp.version_id),
                Some(ArtifactType::Composition),
            ),
        );
        assert!(!body.is_empty());

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
