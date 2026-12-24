//! Local Artifact records and immutable full-content versions.

use super::{new_id, non_empty, now_ms};
use crate::contract::{
    AppError, AppResult, ArtifactDiff, ArtifactDiffLine, ArtifactDocument, ArtifactEditProposal,
    ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactMultiCompareResult,
    ArtifactNodeDiff, ArtifactNodeDiffKind, ArtifactProposalStatus, ArtifactSummary,
    ArtifactTargetKind, ArtifactTargetResolved, ArtifactType, ArtifactVersion, DiffLineKind,
};
use crate::export::format::SourceAttributionEntry;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

const INLINE_LIMIT: usize = 256 * 1024;
const MAX_ARTIFACT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TITLE_CHARS: usize = 256;
const MAX_LANGUAGE_CHARS: usize = 64;

struct StoredContent {
    content: Option<String>,
    file_path: Option<String>,
    sha256: String,
    absolute_file: Option<PathBuf>,
}

fn summary_from_row(row: &Row<'_>) -> rusqlite::Result<ArtifactSummary> {
    let artifact_type: String = row.get(2)?;
    let parsed_type = artifact_type.parse::<ArtifactType>().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(ArtifactSummary {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        r#type: parsed_type,
        title: row.get(3)?,
        current_version_id: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

pub fn list(conn: &Connection, conversation_id: &str) -> AppResult<Vec<ArtifactSummary>> {
    crate::repo::conversation::get(conn, conversation_id)?;
    let mut statement = conn.prepare(
        "SELECT id, conversation_id, type, title, current_version_id, updated_at
         FROM artifacts
         WHERE conversation_id = ?1
         ORDER BY updated_at DESC, id ASC",
    )?;
    let rows = statement.query_map([conversation_id], summary_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn read_scoped(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    version_id: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let doc = read(conn, data_dir, artifact_id, version_id)?;
    ensure_conversation_owner(&doc.conversation_id, conversation_id)?;
    Ok(doc)
}

pub fn history_scoped(
    conn: &Connection,
    conversation_id: &str,
    artifact_id: &str,
) -> AppResult<Vec<ArtifactVersion>> {
    let owner: String = conn.query_row(
        "SELECT conversation_id FROM artifacts WHERE id = ?1",
        [artifact_id],
        |row| row.get(0),
    )?;
    ensure_conversation_owner(&owner, conversation_id)?;
    history(conn, artifact_id)
}

pub fn ensure_conversation_owner(
    artifact_conversation_id: &str,
    expected_conversation_id: &str,
) -> AppResult<()> {
    if artifact_conversation_id == expected_conversation_id {
        Ok(())
    } else {
        Err(AppError::invalid("artifact belongs to a different conversation"))
    }
}

pub fn read(
    conn: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    version_id: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let (selected_version, artifact_type, conversation_id, artifact_title): (
        String,
        String,
        String,
        String,
    ) = conn.query_row(
        "SELECT COALESCE(?2, current_version_id), type, conversation_id, title
             FROM artifacts WHERE id = ?1",
        params![artifact_id, version_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let (
        parent_version_id,
        source,
        message_id,
        language,
        content,
        path,
        stored_hash,
        created_at,
        version_title,
        change_summary,
        reverted_from_version_id,
        version_number,
    ): (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    ) = conn.query_row(
        "SELECT v.parent_id, v.source, v.message_id, v.language, v.content, v.file_path, v.sha256,
                v.created_at, v.title, v.change_summary, v.reverted_from_version_id,
                (SELECT COUNT(*) FROM artifact_versions v2
                 WHERE v2.artifact_id = v.artifact_id
                   AND (v2.created_at < v.created_at OR (v2.created_at = v.created_at AND v2.id <= v.id)))
         FROM artifact_versions v
         WHERE v.id = ?1 AND v.artifact_id = ?2",
        params![selected_version, artifact_id],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            ))
        },
    )?;
    let bytes = match (content, path) {
        (Some(inline), None) => inline.into_bytes(),
        (None, Some(relative)) => {
            let file_path = resolve_content_path(data_dir, &relative)?;
            fs::read(file_path)
                .map_err(|_| AppError::internal("artifact content file could not be read"))?
        }
        _ => {
            return Err(AppError::internal(
                "artifact version storage metadata is invalid",
            ))
        }
    };
    let calculated_hash = hash_bytes(&bytes);
    if stored_hash
        .as_deref()
        .is_some_and(|stored| stored != calculated_hash)
    {
        return Err(AppError::internal(
            "artifact content hash verification failed",
        ));
    }
    let content = String::from_utf8(bytes)
        .map_err(|_| AppError::internal("artifact content is not valid UTF-8"))?;
    let artifact_type = artifact_type.parse::<ArtifactType>()?;
    let title = version_title
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(artifact_title);
    Ok(ArtifactDocument {
        id: artifact_id.to_owned(),
        conversation_id,
        r#type: artifact_type,
        title,
        version_id: selected_version,
        version_number: u32::try_from(version_number.max(1)).unwrap_or(u32::MAX),
        parent_version_id,
        source,
        message_id,
        language,
        content,
        sha256: calculated_hash,
        change_summary,
        reverted_from_version_id,
        created_at,
    })
}

pub fn history(conn: &Connection, artifact_id: &str) -> AppResult<Vec<ArtifactVersion>> {
    conn.query_row(
        "SELECT 1 FROM artifacts WHERE id = ?1",
        [artifact_id],
        |_| Ok(()),
    )?;
    let mut statement = conn.prepare(
        "SELECT id, parent_id, source, message_id, language, title, change_summary,
                reverted_from_version_id, sha256, label, milestone, branch_id, created_at
         FROM artifact_versions WHERE artifact_id = ?1
         ORDER BY created_at DESC, id DESC",
    )?;
    let rows = statement
        .query_map([artifact_id], |row| {
            let milestone_int: i64 = row.get::<_, Option<i64>>(10)?.unwrap_or(0);
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                row.get::<_, Option<String>>(9)?,
                milestone_int != 0,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total = rows.len();
    Ok(rows
        .into_iter()
        .enumerate()
        .map(
            |(
                idx,
                (
                    id,
                    parent_id,
                    source,
                    message_id,
                    language,
                    title,
                    change_summary,
                    reverted_from_version_id,
                    sha256,
                    label,
                    milestone,
                    branch_id,
                    created_at,
                ),
            )| ArtifactVersion {
                id,
                version_number: (total - idx) as u32,
                parent_id,
                source,
                message_id,
                language,
                title,
                change_summary,
                reverted_from_version_id,
                sha256,
                label,
                milestone,
                branch_id,
                created_at,
            },
        )
        .collect())
}

/// Updates version display label and/or milestone flag without modifying content or sha256.
pub fn set_version_meta(
    conn: &Connection,
    conversation_id: &str,
    artifact_id: &str,
    version_id: &str,
    label: Option<Option<&str>>,
    milestone: Option<bool>,
) -> AppResult<ArtifactVersion> {
    let owner: String = conn.query_row(
        "SELECT conversation_id FROM artifacts WHERE id = ?1",
        [artifact_id],
        |row| row.get(0),
    )?;
    ensure_conversation_owner(&owner, conversation_id)?;
    let (cur_label, cur_milestone): (Option<String>, i64) = conn.query_row(
        "SELECT label, COALESCE(milestone, 0) FROM artifact_versions WHERE id = ?1 AND artifact_id = ?2",
        params![version_id, artifact_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let next_label = match label {
        Some(Some(raw)) => {
            let trimmed = raw.trim();
            if trimmed.chars().count() > 120 {
                return Err(AppError::invalid("版本名称不能超过 120 个字符"));
            }
            if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) }
        }
        Some(None) => None,
        None => cur_label,
    };
    let next_milestone: i64 = match milestone {
        Some(flag) => if flag { 1 } else { 0 },
        None => cur_milestone,
    };
    conn.execute(
        "UPDATE artifact_versions SET label = ?1, milestone = ?2 WHERE id = ?3 AND artifact_id = ?4",
        params![next_label, next_milestone, version_id, artifact_id],
    )?;
    history(conn, artifact_id)?
        .into_iter()
        .find(|v| v.id == version_id)
        .ok_or_else(|| AppError::not_found("artifact version not found"))
}

/// Creates a new branched version derived from any historical version (e.g. v2 while current is v3).
/// Preserves all existing versions and branches untouched.
#[allow(clippy::too_many_arguments)]
pub fn create_branch(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    from_version_id: &str,
    branch_label: Option<&str>,
    content: &str,
    title: Option<&str>,
    source: &str,
) -> AppResult<ArtifactDocument> {
    let base_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(from_version_id))?;
    if base_doc.r#type == ArtifactType::WebApp && content != base_doc.content {
        return Err(AppError::invalid("网页产物分支只能引用已有快照，修改文件请重新导入"));
    }
    validate_content(content)?;
    validate_source(source)?;
    validate_typed_content(base_doc.r#type, content)?;
    verify_webapp_blobs(data_dir, base_doc.r#type, content)?;
    let new_ver_id = new_id();
    let stored = store_content(data_dir, &new_ver_id, content)?;
    let branch_id = new_id();
    let now = now_ms();
    let effective_title = validate_title(
        title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&base_doc.title),
    )?;
    let clean_label = branch_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());
    let summary = clean_label
        .as_deref()
        .map(|lbl| format!("从 v{} 分支：{lbl}", base_doc.version_number))
        .unwrap_or_else(|| format!("从 v{} 派生新方案", base_doc.version_number));

    let write_result = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
              title, change_summary, reverted_from_version_id, label, milestone, branch_id, created_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, 0, ?12, ?13)",
            params![
                new_ver_id,
                artifact_id,
                from_version_id,
                source,
                base_doc.language,
                stored.content,
                stored.file_path,
                stored.sha256,
                effective_title,
                summary,
                clean_label,
                branch_id,
                now,
            ],
        )?;
        tx.execute(
            "UPDATE artifacts SET updated_at = ?1 WHERE id = ?2",
            params![now, artifact_id],
        )?;
        tx.commit()?;
        Ok(())
    })();
    if write_result.is_err() {
        cleanup_stored_file(&stored);
    }
    write_result?;
    read(conn, data_dir, artifact_id, Some(&new_ver_id))
}

pub fn compare_multi(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    compare_ids: &[String],
) -> AppResult<ArtifactMultiCompareResult> {
    if compare_ids.is_empty() {
        return Err(AppError::invalid("请至少选择一个待比较版本"));
    }
    if compare_ids.len() > 8 {
        return Err(AppError::invalid("单次最多同时比较 8 个版本方案"));
    }
    let mut diffs = Vec::with_capacity(compare_ids.len());
    for target_id in compare_ids {
        diffs.push(diff_versions_contract(
            conn,
            data_dir,
            conversation_id,
            artifact_id,
            base_version_id,
            target_id,
        )?);
    }
    Ok(ArtifactMultiCompareResult {
        artifact_id: artifact_id.to_owned(),
        base_version_id: base_version_id.to_owned(),
        compare_ids: compare_ids.to_vec(),
        diffs,
    })
}

pub fn create(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_type: ArtifactType,
    title: &str,
    content: &str,
    language: Option<&str>,
    source: &str,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<ArtifactDocument> {
    create_with_summary(
        conn,
        data_dir,
        conversation_id,
        artifact_type,
        title,
        content,
        language,
        source,
        None,
        message_id,
        request_id,
        tool_call_id,
        call_hash,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn create_with_summary(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_type: ArtifactType,
    title: &str,
    content: &str,
    language: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<ArtifactDocument> {
    if artifact_type == ArtifactType::WebApp {
        return Err(AppError::invalid("网页产物只能通过已确认的目录导入创建，不能提交任意文件清单"));
    }
    create_with_summary_inner(conn, data_dir, conversation_id, artifact_type, title, content,
        language, source, change_summary, message_id, request_id, tool_call_id, call_hash)
}

/// Only the native import command may introduce a new webapp manifest. Generic
/// model/template writes cannot turn a guessed blob hash into a file capability.
pub(crate) fn create_imported_webapp(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    title: &str,
    manifest: &str,
) -> AppResult<ArtifactDocument> {
    create_with_summary_inner(conn, data_dir, conversation_id, ArtifactType::WebApp,
        title, manifest, None, "user", Some("导入网页产物"), None, None, None, None)
}

/// An explicit library copy reads the real source version rather than accepting
/// arbitrary manifest JSON from a client. The immutable blobs remain shared.
pub(crate) fn copy_imported_webapp(
    conn: &Connection,
    data_dir: &Path,
    source_artifact_id: &str,
    source_version_id: &str,
    target_conversation_id: &str,
) -> AppResult<ArtifactDocument> {
    let source = read(conn, data_dir, source_artifact_id, Some(source_version_id))?;
    if source.r#type != ArtifactType::WebApp {
        return Err(AppError::invalid("仅网页产物可使用快照复制"));
    }
    create_with_summary_inner(conn, data_dir, target_conversation_id, ArtifactType::WebApp,
        &source.title, &source.content, None, "user", Some("复制网页产物快照"),
        None, None, None, None)
}

#[allow(clippy::too_many_arguments)]
fn create_with_summary_inner(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_type: ArtifactType,
    title: &str,
    content: &str,
    language: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let title = validate_title(title)?;
    let language = validate_language(language)?;
    validate_content(content)?;
    validate_typed_content(artifact_type, content)?;
    verify_webapp_blobs(data_dir, artifact_type, content)?;
    validate_source(source)?;
    let change_summary = validate_change_summary(change_summary)?;
    validate_idempotency(request_id, tool_call_id, call_hash)?;
    crate::repo::conversation::get(conn, conversation_id)?;

    if let Some(existing) = existing_idempotent_version(conn, request_id, tool_call_id, call_hash)?
    {
        return read(conn, data_dir, &existing.0, Some(&existing.1));
    }

    let artifact_id = new_id();
    let version_id = new_id();
    let stored = store_content(data_dir, &version_id, content)?;
    let created_at = now_ms();
    let write_result = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5)",
            params![artifact_id, conversation_id, artifact_type.as_str(), title, created_at],
        )?;
        insert_version(
            &tx,
            &version_id,
            &artifact_id,
            None,
            source,
            message_id,
            language.as_deref(),
            Some(&title),
            change_summary.as_deref(),
            None,
            &stored,
            request_id,
            tool_call_id,
            call_hash,
            created_at,
        )?;
        tx.execute(
            "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
            params![version_id, artifact_id],
        )?;
        tx.commit()?;
        Ok(())
    })();
    if write_result.is_err() {
        cleanup_stored_file(&stored);
    }
    write_result?;
    read(conn, data_dir, &artifact_id, Some(&version_id))
}

pub fn update(
    conn: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    source: &str,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<ArtifactDocument> {
    update_with_options(
        conn,
        data_dir,
        artifact_id,
        base_version_id,
        content,
        None,
        source,
        None,
        None,
        message_id,
        request_id,
        tool_call_id,
        call_hash,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn update_with_options(
    conn: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    new_title: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    reverted_from_version_id: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files = Vec::new();
    let result = update_with_options_in_tx(
        &tx,
        data_dir,
        artifact_id,
        base_version_id,
        content,
        new_title,
        source,
        change_summary,
        reverted_from_version_id,
        message_id,
        request_id,
        tool_call_id,
        call_hash,
        &mut created_files,
    );
    match result {
        Ok(doc) => {
            tx.commit()?;
            Ok(doc)
        }
        Err(err) => {
            for path in &created_files {
                let _ = fs::remove_file(path);
            }
            Err(err)
        }
    }
}

/// Transaction-aware variant of `update_with_options`: the caller owns the SQLite
/// transaction (no nested `BEGIN`), so batch operations can atomically apply several
/// versioned updates and roll them back together. Any stored content file created by
/// this call is appended to `created_files` so the caller can clean it up on rollback.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_with_options_in_tx(
    tx: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    new_title: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    reverted_from_version_id: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
    created_files: &mut Vec<PathBuf>,
) -> AppResult<ArtifactDocument> {
    update_in_tx_inner(tx, data_dir, artifact_id, base_version_id, content, new_title,
        source, change_summary, reverted_from_version_id, message_id, request_id,
        tool_call_id, call_hash, created_files, false)
}

pub(crate) fn reimport_webapp(
    conn: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    title: &str,
    manifest: &str,
) -> AppResult<ArtifactDocument> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files = Vec::new();
    let result = update_in_tx_inner(&tx, data_dir, artifact_id, base_version_id, manifest,
        Some(title), "user", Some("重新导入网页产物"), None, None, None, None, None,
        &mut created_files, true);
    match result {
        Ok(doc) => match tx.commit() {
            Ok(()) => Ok(doc),
            Err(error) => {
                for path in created_files { let _ = fs::remove_file(path); }
                Err(error.into())
            }
        },
        Err(error) => {
            drop(tx);
            for path in created_files { let _ = fs::remove_file(path); }
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn update_in_tx_inner(
    tx: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    new_title: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    reverted_from_version_id: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
    created_files: &mut Vec<PathBuf>,
    confirmed_webapp_import: bool,
) -> AppResult<ArtifactDocument> {
    validate_content(content)?;
    validate_source(source)?;
    let change_summary = validate_change_summary(change_summary)?;
    validate_idempotency(request_id, tool_call_id, call_hash)?;
    if let Some(existing) = existing_idempotent_version(tx, request_id, tool_call_id, call_hash)?
    {
        if existing.0 != artifact_id {
            return Err(AppError::invalid(
                "tool-call id was already committed to a different artifact",
            ));
        }
        return read(tx, data_dir, &existing.0, Some(&existing.1));
    }

    let current_doc = read(tx, data_dir, artifact_id, None)?;
    if current_doc.r#type == ArtifactType::WebApp && content != current_doc.content
        && !confirmed_webapp_import
    {
        // A historical restore is allowed only for the actual, scoped immutable
        // version content; passing a version id is not an import capability.
        let restoring_known_version = match reverted_from_version_id {
            Some(version_id) => read(tx, data_dir, artifact_id, Some(version_id))?
                .content == content,
            None => false,
        };
        if !restoring_known_version {
            return Err(AppError::invalid("网页产物文件只读，请通过重新导入创建新版本"));
        }
    }
    if current_doc.version_id != base_version_id {
        return Err(AppError::invalid(
            "artifact changed since it was read; reload before updating",
        ));
    }
    validate_typed_content(current_doc.r#type, content)?;
    verify_webapp_blobs(data_dir, current_doc.r#type, content)?;
    let next_title = match new_title {
        Some(raw) => validate_title(raw)?,
        None => current_doc.title.clone(),
    };
    let next_summary = change_summary.or_else(|| {
        if reverted_from_version_id.is_some() {
            None
        } else if next_title != current_doc.title && content == current_doc.content {
            Some("修改标题".to_owned())
        } else if next_title != current_doc.title && content != current_doc.content {
            Some("修改标题与内容".to_owned())
        } else {
            Some(if source == "agent" { "Agent 更新内容" } else { "编辑内容" }.to_owned())
        }
    });

    // Skip creating redundant history entries when nothing changed (non-revert updates).
    if reverted_from_version_id.is_none()
        && content == current_doc.content
        && next_title == current_doc.title
    {
        return Ok(current_doc);
    }

    let version_id = new_id();
    let stored = store_content(data_dir, &version_id, content)?;
    if let Some(path) = stored.absolute_file.clone() {
        created_files.push(path);
    }
    let created_at = now_ms();
    let write_result = (|| -> AppResult<()> {
        let current: String = tx.query_row(
            "SELECT current_version_id FROM artifacts WHERE id = ?1",
            [artifact_id],
            |row| row.get(0),
        )?;
        if current != base_version_id {
            return Err(AppError::invalid(
                "artifact changed since it was read; reload before updating",
            ));
        }
        insert_version(
            tx,
            &version_id,
            artifact_id,
            Some(base_version_id),
            source,
            message_id,
            current_doc.language.as_deref(),
            Some(&next_title),
            next_summary.as_deref(),
            reverted_from_version_id,
            &stored,
            request_id,
            tool_call_id,
            call_hash,
            created_at,
        )?;
        let changed = tx.execute(
            "UPDATE artifacts SET current_version_id = ?1, title = ?2, updated_at = ?3
             WHERE id = ?4 AND current_version_id = ?5",
            params![version_id, next_title, created_at, artifact_id, base_version_id],
        )?;
        if changed != 1 {
            return Err(AppError::invalid(
                "artifact changed since it was read; reload before updating",
            ));
        }
        if current_doc.r#type == ArtifactType::Composition && serde_json::from_str::<Value>(content)?["schemaVersion"]==2 {
            copy_version_source_bindings(tx,artifact_id,base_version_id,&version_id)?;
        }
        Ok(())
    })();
    if write_result.is_err() {
        cleanup_stored_file(&stored);
        if let Some(path) = stored.absolute_file.as_ref() {
            created_files.retain(|p| p != path);
        }
    }
    write_result?;
    read(tx, data_dir, artifact_id, Some(&version_id))
}

pub fn revert(
    conn: &Connection,
    data_dir: &Path,
    artifact_id: &str,
    base_version_id: &str,
    target_version_id: &str,
) -> AppResult<ArtifactDocument> {
    if target_version_id == base_version_id {
        return Err(AppError::invalid("cannot revert to the current version"));
    }
    let target = read(conn, data_dir, artifact_id, Some(target_version_id))?;
    let summary = format!("恢复自 v{}", target.version_number);
    update_with_options(
        conn,
        data_dir,
        artifact_id,
        base_version_id,
        &target.content,
        Some(&target.title),
        "user",
        Some(&summary),
        Some(target_version_id),
        None,
        None,
        None,
        None,
    )
}

pub fn file_paths_for_conversation(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
) -> AppResult<Vec<PathBuf>> {
    let mut statement = conn.prepare(
        "SELECT v.file_path FROM artifact_versions v
         JOIN artifacts a ON a.id = v.artifact_id
         WHERE a.conversation_id = ?1 AND v.file_path IS NOT NULL",
    )?;
    let rows = statement.query_map([conversation_id], |row| row.get::<_, String>(0))?;
    rows.map(|row| resolve_cleanup_path(data_dir, &row?))
        .collect()
}

pub fn remove_files(paths: &[PathBuf]) -> AppResult<()> {
    for path in paths {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(AppError::internal(
                    "artifact content file could not be removed",
                ))
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_version(
    conn: &Connection,
    version_id: &str,
    artifact_id: &str,
    parent_id: Option<&str>,
    source: &str,
    message_id: Option<&str>,
    language: Option<&str>,
    title: Option<&str>,
    change_summary: Option<&str>,
    reverted_from_version_id: Option<&str>,
    stored: &StoredContent,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
    created_at: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO artifact_versions
         (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256, created_at, request_id, tool_call_id, call_hash, title, change_summary, reverted_from_version_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            version_id,
            artifact_id,
            parent_id,
            source,
            message_id,
            language,
            stored.content,
            stored.file_path,
            stored.sha256,
            created_at,
            request_id,
            tool_call_id,
            call_hash,
            title,
            change_summary,
            reverted_from_version_id,
        ],
    )?;
    Ok(())
}

fn existing_idempotent_version(
    conn: &Connection,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<Option<(String, String)>> {
    let (Some(request_id), Some(tool_call_id)) = (request_id, tool_call_id) else {
        return Ok(None);
    };
    let existing = conn
        .query_row(
            "SELECT artifact_id, id, call_hash FROM artifact_versions
             WHERE request_id = ?1 AND tool_call_id = ?2",
            params![request_id, tool_call_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((artifact_id, version_id, existing_hash)) = existing else {
        return Ok(None);
    };
    if existing_hash.as_deref() != call_hash {
        return Err(AppError::invalid(
            "tool-call id was already committed with different input",
        ));
    }
    Ok(Some((artifact_id, version_id)))
}

fn validate_idempotency(
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
) -> AppResult<()> {
    if request_id.is_some() != tool_call_id.is_some() || request_id.is_some() != call_hash.is_some()
    {
        return Err(AppError::invalid(
            "artifact tool idempotency metadata is incomplete",
        ));
    }
    Ok(())
}

fn validate_title(title: &str) -> AppResult<String> {
    let title = non_empty(title, "artifact title")?;
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(AppError::invalid("artifact title exceeds 256 characters"));
    }
    Ok(title)
}

fn validate_language(language: Option<&str>) -> AppResult<Option<String>> {
    let language = language.map(str::trim).filter(|value| !value.is_empty());
    if language.is_some_and(|value| value.chars().count() > MAX_LANGUAGE_CHARS) {
        return Err(AppError::invalid("artifact language exceeds 64 characters"));
    }
    Ok(language.map(str::to_owned))
}

fn validate_content(content: &str) -> AppResult<()> {
    if content.len() > MAX_ARTIFACT_BYTES {
        return Err(AppError::invalid("artifact content exceeds 2 MiB"));
    }
    Ok(())
}

fn verify_webapp_blobs(data_dir: &Path, artifact_type: ArtifactType, content: &str) -> AppResult<()> {
    if artifact_type == ArtifactType::WebApp {
        let manifest = crate::webapp::parse_manifest(content)?;
        // Verify one bounded file at a time; do not allocate a second whole site
        // while the confirmed import's frozen bytes are still in memory.
        for file in &manifest.files { crate::webapp::read_blob(data_dir, file)?; }
    }
    Ok(())
}

fn validate_typed_content(artifact_type: ArtifactType, content: &str) -> AppResult<()> {
    match artifact_type {
        ArtifactType::WebApp => crate::webapp::parse_manifest(content).map(|_| ()),
        ArtifactType::Chart => crate::artifact_spec::validate_chart_json(content),
        ArtifactType::Composition => crate::artifact_spec::validate_composition_json(content),
        ArtifactType::Custom(_) => {
            if content.len() > crate::artifact_spec::MAX_ARTIFACT_SPEC_BYTES {
                return Err(AppError::invalid("custom artifact content exceeds 2 MiB"));
            }
            let value: Value = serde_json::from_str(content)
                .map_err(|e| AppError::invalid(format!("custom artifact content must be valid JSON: {e}")))?;
            if !value.is_object() {
                return Err(AppError::invalid("custom artifact content must be a JSON object"));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_change_summary(summary: Option<&str>) -> AppResult<Option<String>> {
    let cleaned = summary.map(str::trim).filter(|value| !value.is_empty());
    if cleaned.is_some_and(|value| value.chars().count() > 200) {
        return Err(AppError::invalid("change summary exceeds 200 characters"));
    }
    Ok(cleaned.map(str::to_owned))
}

fn validate_source(source: &str) -> AppResult<()> {
    if matches!(source, "agent" | "user") {
        Ok(())
    } else {
        Err(AppError::invalid("artifact source must be agent or user"))
    }
}

fn store_content(data_dir: &Path, version_id: &str, content: &str) -> AppResult<StoredContent> {
    store_content_with_hook(data_dir, version_id, content, || Ok(()))
}

fn store_content_with_hook<F>(
    data_dir: &Path,
    version_id: &str,
    content: &str,
    before_commit: F,
) -> AppResult<StoredContent>
where
    F: FnOnce() -> AppResult<()>,
{
    let bytes = content.as_bytes();
    let sha256 = hash_bytes(bytes);
    if bytes.len() <= INLINE_LIMIT {
        return Ok(StoredContent {
            content: Some(content.to_owned()),
            file_path: None,
            sha256,
            absolute_file: None,
        });
    }

    let artifact_dir = data_dir.join("artifacts");
    fs::create_dir_all(&artifact_dir)
        .map_err(|_| AppError::internal("artifact storage directory could not be created"))?;
    let file_name = format!("{version_id}.txt");
    let temporary = artifact_dir.join(format!(".{version_id}.tmp"));
    let final_path = artifact_dir.join(&file_name);
    let write_result = (|| -> AppResult<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| AppError::internal("artifact temporary file could not be created"))?;
        file.write_all(bytes)
            .map_err(|_| AppError::internal("artifact content could not be written"))?;
        before_commit()?;
        file.sync_all()
            .map_err(|_| AppError::internal("artifact content could not be synced"))?;
        drop(file);
        fs::rename(&temporary, &final_path).map_err(|_| {
            AppError::internal("artifact content could not be atomically committed")
        })?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(StoredContent {
        content: None,
        file_path: Some(format!("artifacts/{file_name}")),
        sha256,
        absolute_file: Some(final_path),
    })
}

fn cleanup_stored_file(stored: &StoredContent) {
    if let Some(path) = stored.absolute_file.as_ref() {
        let _ = fs::remove_file(path);
    }
}

fn resolve_cleanup_path(data_dir: &Path, relative: &str) -> AppResult<PathBuf> {
    let normalized = relative.replace('\\', "/");
    crate::backup::archive::validate_archive_rel_path(&normalized)
        .map_err(|_| AppError::internal("artifact content path is invalid"))?;
    let relative_path = Path::new(&normalized);
    let mut components = relative_path.components();
    let valid_prefix = components.next() == Some(Component::Normal("artifacts".as_ref()));
    let file_name = match components.next() {
        Some(Component::Normal(name)) => name,
        _ => return Err(AppError::internal("artifact content path is invalid")),
    };
    if !valid_prefix || components.next().is_some() {
        return Err(AppError::internal("artifact content path is invalid"));
    }

    let root = fs::canonicalize(data_dir)
        .map_err(|_| AppError::internal("artifact storage directory is unavailable"))?;
    let artifact_dir = root.join("artifacts");
    let artifact_dir = match fs::symlink_metadata(&artifact_dir) {
        Ok(_) => {
            let canonical_dir = fs::canonicalize(&artifact_dir)
                .map_err(|_| AppError::internal("artifact storage directory is unavailable"))?;
            if !canonical_dir.starts_with(&root) {
                return Err(AppError::internal(
                    "artifact storage directory escapes private storage",
                ));
            }
            canonical_dir
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => artifact_dir,
        Err(_) => {
            return Err(AppError::internal(
                "artifact storage directory is unavailable",
            ))
        }
    };
    Ok(artifact_dir.join(file_name))
}

fn resolve_content_path(data_dir: &Path, relative: &str) -> AppResult<PathBuf> {
    let normalized = relative.replace('\\', "/");
    crate::backup::archive::validate_archive_rel_path(&normalized)
        .map_err(|_| AppError::internal("artifact content path is invalid"))?;
    let relative_path = Path::new(&normalized);
    if relative_path.is_absolute()
        || relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        || relative_path.components().count() != 2
        || relative_path.components().next() != Some(Component::Normal("artifacts".as_ref()))
    {
        return Err(AppError::internal("artifact content path is invalid"));
    }
    let root = fs::canonicalize(data_dir)
        .map_err(|_| AppError::internal("artifact storage directory is unavailable"))?;
    let path = fs::canonicalize(root.join(relative_path))
        .map_err(|_| AppError::internal("artifact content file could not be resolved"))?;
    if !path.starts_with(&root) {
        return Err(AppError::internal(
            "artifact content path escapes private storage",
        ));
    }
    Ok(path)
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// ---------------------------------------------------------------- targeted edit locator & patch engine

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PatchTargetSpec {
    MarkdownParagraph {
        start_line: u32,
        end_line: u32,
        #[serde(default)]
        occurrence_index: Option<u32>,
        #[serde(default)]
        heading_path: Option<String>,
    },
    CodeLines {
        start_line: u32,
        end_line: u32,
    },
    CompositionNode {
        node_id: String,
    },
    WholeArtifact,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedFragment {
    pub original_fragment: String,
    pub original_hash: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub line_ending: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchComputeResult {
    pub new_full_content: String,
    pub located: LocatedFragment,
    pub is_noop: bool,
}

#[derive(Debug, Clone, Copy)]
struct LineSpan {
    start: usize,
    content_end: usize,
}

fn line_spans(content: &str) -> Vec<LineSpan> {
    let bytes = content.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let content_end = if idx > start && bytes[idx - 1] == b'\r' {
                idx - 1
            } else {
                idx
            };
            spans.push(LineSpan { start, content_end });
            start = idx + 1;
        }
    }
    if start < bytes.len() {
        let content_end = if bytes.ends_with(b"\r") && bytes.len() > start {
            bytes.len() - 1
        } else {
            bytes.len()
        };
        spans.push(LineSpan { start, content_end });
    }
    if spans.is_empty() {
        spans.push(LineSpan { start: 0, content_end: 0 });
    }
    spans
}

fn normalize_eol(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn dominant_eol(content: &str) -> &'static str {
    let crlf = content.matches("\r\n").count();
    let lf = content.matches('\n').count().saturating_sub(crlf);
    if crlf > lf { "\r\n" } else { "\n" }
}

fn adapt_eol(replacement: &str, eol: &str) -> String {
    let normalized = normalize_eol(replacement);
    if eol == "\r\n" {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    }
}

fn count_identical_preceding_blocks(content: &str, target_start_line: usize, target_norm: &str) -> u32 {
    let spans = line_spans(content);
    let mut count = 0u32;
    let mut i = 0usize;
    let limit = target_start_line.saturating_sub(1).min(spans.len());
    while i < limit {
        let line_text = &content[spans[i].start..spans[i].content_end];
        if line_text.trim().is_empty() {
            i += 1;
            continue;
        }
        let block_start = i;
        let trimmed = line_text.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence_char = trimmed.chars().next().unwrap();
            let fence_len = trimmed.chars().take_while(|&c| c == fence_char).count();
            let fence: String = std::iter::repeat_n(fence_char, fence_len).collect();
            i += 1;
            while i < spans.len() {
                let t = content[spans[i].start..spans[i].content_end].trim_start();
                if t.starts_with(&fence) && t[fence.len()..].trim().is_empty() {
                    i += 1;
                    break;
                }
                i += 1;
            }
        } else if trimmed.starts_with('#') && trimmed.chars().skip_while(|&c| c == '#').next() == Some(' ') {
            i += 1;
        } else {
            i += 1;
            while i < limit {
                let t = content[spans[i].start..spans[i].content_end].trim();
                if t.is_empty() || t.starts_with("```") || t.starts_with("~~~") {
                    break;
                }
                if t.starts_with('#') && t.chars().skip_while(|&c| c == '#').next() == Some(' ') {
                    break;
                }
                i += 1;
            }
        }
        let block_end = i - 1;
        let block_raw = &content[spans[block_start].start..spans[block_end].content_end];
        if normalize_eol(block_raw) == target_norm {
            count += 1;
        }
    }
    count
}

fn find_json_node<'a>(value: &'a Value, target_id: &str) -> Vec<&'a Value> {
    let mut hits = Vec::new();
    fn walk<'a>(node: &'a Value, target_id: &str, hits: &mut Vec<&'a Value>) {
        if let Some(obj) = node.as_object() {
            if obj.get("id").and_then(Value::as_str) == Some(target_id) {
                hits.push(node);
            }
            if let Some(children) = obj.get("children").and_then(Value::as_array) {
                for child in children {
                    walk(child, target_id, hits);
                }
            }
        }
    }
    if let Some(root) = value.get("root") {
        walk(root, target_id, &mut hits);
    }
    hits
}

fn replace_json_node(node: &mut Value, target_id: &str, replacement: Value) -> bool {
    if let Some(obj) = node.as_object_mut() {
        if obj.get("id").and_then(Value::as_str) == Some(target_id) {
            *node = replacement;
            return true;
        }
        if let Some(children) = obj.get_mut("children").and_then(Value::as_array_mut) {
            let mut rep = Some(replacement);
            for child in children {
                let candidate = rep.take().unwrap();
                if replace_json_node(child, target_id, candidate.clone()) {
                    return true;
                }
                rep = Some(candidate);
            }
        }
    }
    false
}

/// Locates a targeted fragment inside an Artifact document and verifies UTF-8 char boundaries,
/// duplicate occurrence disambiguation, and optional expected SHA-256 hash.
pub fn locate_target(
    artifact_type: ArtifactType,
    content: &str,
    target: &PatchTargetSpec,
    expected_hash: Option<&str>,
) -> AppResult<LocatedFragment> {
    match target {
        PatchTargetSpec::WholeArtifact => {
            let hash = hash_bytes(content.as_bytes());
            if let Some(expected) = expected_hash {
                let norm_hash = hash_bytes(normalize_eol(content).as_bytes());
                if hash != expected && norm_hash != expected {
                    return Err(AppError::invalid("original artifact hash mismatch; reload before applying"));
                }
            }
            Ok(LocatedFragment {
                original_fragment: content.to_owned(),
                original_hash: hash,
                start_byte: 0,
                end_byte: content.len(),
                start_line: Some(1),
                end_line: Some(line_spans(content).len() as u32),
                line_ending: dominant_eol(content).to_owned(),
            })
        }
        PatchTargetSpec::MarkdownParagraph {
            start_line,
            end_line,
            ..
        }
        | PatchTargetSpec::CodeLines {
            start_line,
            end_line,
        } if !matches!(artifact_type, ArtifactType::Composition) => {
            let occurrence_index = match target {
                PatchTargetSpec::MarkdownParagraph { occurrence_index, .. } => *occurrence_index,
                _ => None,
            };
            let spans = line_spans(content);
            let s = *start_line as usize;
            let e = *end_line as usize;
            if s == 0 || e < s || e > spans.len() {
                return Err(AppError::invalid(format!(
                    "target line range {s}..={e} is out of bounds (1..={})",
                    spans.len()
                )));
            }
            let start_byte = spans[s - 1].start;
            let end_byte = spans[e - 1].content_end;
            if !content.is_char_boundary(start_byte) || !content.is_char_boundary(end_byte) {
                return Err(AppError::internal("target offsets do not align with UTF-8 boundaries"));
            }
            let slice = &content[start_byte..end_byte];
            let exact_hash = hash_bytes(slice.as_bytes());
            let norm_slice = normalize_eol(slice);
            let norm_hash = hash_bytes(norm_slice.as_bytes());

            if let Some(expected) = expected_hash {
                if exact_hash != expected && norm_hash != expected {
                    return Err(AppError::invalid(
                        "target fragment hash mismatch; source changed since selection",
                    ));
                }
            }
            if let Some(expected_occ) = occurrence_index {
                let actual_occ = count_identical_preceding_blocks(content, s, &norm_slice);
                if actual_occ != expected_occ {
                    return Err(AppError::invalid(format!(
                        "duplicate paragraph disambiguation mismatch: expected occurrence {expected_occ}, found {actual_occ}"
                    )));
                }
            }
            let eol = if slice.contains("\r\n") {
                "\r\n"
            } else {
                dominant_eol(content)
            };
            Ok(LocatedFragment {
                original_fragment: slice.to_owned(),
                original_hash: exact_hash,
                start_byte,
                end_byte,
                start_line: Some(*start_line),
                end_line: Some(*end_line),
                line_ending: eol.to_owned(),
            })
        }
        PatchTargetSpec::CompositionNode { node_id } => {
            if artifact_type != ArtifactType::Composition {
                return Err(AppError::invalid(
                    "compositionNode target is only valid for composition artifacts",
                ));
            }
            let parsed: Value = serde_json::from_str(content)
                .map_err(|err| AppError::invalid(format!("invalid composition JSON: {err}")))?;
            let parsed = if parsed["schemaVersion"]==2 {
                serde_json::json!({"root":crate::artifact_spec::composer::rendered(&parsed)?})
            }else{parsed};
            let hits = find_json_node(&parsed, node_id);
            match hits.as_slice() {
                [] => Err(AppError::not_found(format!("composition node \"{node_id}\" not found"))),
                [node] => {
                    let canonical = serde_json::to_string(node)?;
                    let hash = hash_bytes(canonical.as_bytes());
                    if let Some(expected) = expected_hash {
                        if hash != expected {
                            return Err(AppError::invalid(format!(
                                "composition node \"{node_id}\" hash mismatch; node changed since selection"
                            )));
                        }
                    }
                    Ok(LocatedFragment {
                        original_fragment: canonical,
                        original_hash: hash,
                        start_byte: 0,
                        end_byte: content.len(),
                        start_line: None,
                        end_line: None,
                        line_ending: dominant_eol(content).to_owned(),
                    })
                }
                _ => Err(AppError::invalid(format!(
                    "composition node id \"{node_id}\" is not unique"
                ))),
            }
        }
        _ => Err(AppError::invalid(
            "target kind is incompatible with this artifact type",
        )),
    }
}

fn ensure_targeted_edit_allowed(artifact_type: ArtifactType) -> AppResult<()> {
    if artifact_type == ArtifactType::WebApp {
        return Err(AppError::invalid(
            "网页产物文件只读，不支持定向修改或修改提案；请通过重新导入创建新版本",
        ));
    }
    Ok(())
}

/// Computes the exact replacement document for a targeted edit proposal without writing to DB.
pub fn compute_targeted_patch(
    artifact_type: ArtifactType,
    content: &str,
    target: &PatchTargetSpec,
    expected_hash: &str,
    proposed_fragment: &str,
) -> AppResult<PatchComputeResult> {
    // Generic patches cannot introduce or rewrite imported-dist manifests, even
    // as no-ops. Only confirmed imports or existing immutable history may do so.
    ensure_targeted_edit_allowed(artifact_type)?;
    let located = locate_target(artifact_type, content, target, Some(expected_hash))?;
    let new_full_content = match target {
        PatchTargetSpec::CompositionNode { node_id } => {
            let mut root_val: Value = serde_json::from_str(content)
                .map_err(|err| AppError::invalid(format!("invalid composition JSON: {err}")))?;
            let new_node: Value = serde_json::from_str(proposed_fragment)
                .map_err(|err| AppError::invalid(format!("proposed node JSON is invalid: {err}")))?;
            let new_id = new_node
                .as_object()
                .and_then(|o| o.get("id"))
                .and_then(Value::as_str);
            if new_id != Some(node_id.as_str()) {
                return Err(AppError::invalid(format!(
                    "proposed node must preserve stable id \"{node_id}\""
                )));
            }
            let old_node: Value = serde_json::from_str(&located.original_fragment)?;
            if new_node == old_node {
                return Ok(PatchComputeResult {
                    new_full_content: content.to_owned(),
                    located,
                    is_noop: true,
                });
            }
            let replaced = if root_val["schemaVersion"]==2 {
                let component=root_val["components"].get_mut(node_id).ok_or_else(||AppError::invalid("请使用编排工具调整布局"))?;
                let mut props=new_node;
                component["type"]=props["type"].clone();
                let obj=props.as_object_mut().ok_or_else(||AppError::invalid("expected component"))?;
                obj.remove("id");obj.remove("type");
                component["props"]=props;
                true
            }else{root_val.get_mut("root").is_some_and(|r| replace_json_node(r, node_id, new_node))};
            if !replaced {
                return Err(AppError::not_found(format!(
                    "composition node \"{node_id}\" could not be replaced"
                )));
            }
            let serialized = serde_json::to_string_pretty(&root_val)?;
            crate::artifact_spec::validate_composition_json(&serialized)?;
            serialized
        }
        PatchTargetSpec::WholeArtifact => {
            let adapted = adapt_eol(proposed_fragment, &located.line_ending);
            if adapted == content {
                return Ok(PatchComputeResult {
                    new_full_content: content.to_owned(),
                    located,
                    is_noop: true,
                });
            }
            validate_content(&adapted)?;
            validate_typed_content(artifact_type, &adapted)?;
            adapted
        }
        PatchTargetSpec::MarkdownParagraph { .. } | PatchTargetSpec::CodeLines { .. } => {
            let adapted = adapt_eol(proposed_fragment, &located.line_ending);
            if adapted == located.original_fragment {
                return Ok(PatchComputeResult {
                    new_full_content: content.to_owned(),
                    located,
                    is_noop: true,
                });
            }
            let mut next = String::with_capacity(
                content.len().saturating_sub(located.end_byte - located.start_byte) + adapted.len(),
            );
            next.push_str(&content[..located.start_byte]);
            next.push_str(&adapted);
            next.push_str(&content[located.end_byte..]);
            validate_content(&next)?;
            validate_typed_content(artifact_type, &next)?;
            next
        }
    };
    let is_noop = new_full_content == content;
    Ok(PatchComputeResult {
        new_full_content,
        located,
        is_noop,
    })
}

/// Applies a verified targeted patch atomically inside a SQLite transaction, rejecting stale
/// `base_version_id`, mismatched `expected_hash`, cross-session access, or invalid output,
/// and skipping version creation on identical no-op patches.
#[allow(clippy::too_many_arguments)]
pub fn apply_targeted_patch_with_hook<F>(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    target: &PatchTargetSpec,
    expected_hash: &str,
    proposed_fragment: &str,
    proposed_title: Option<&str>,
    source: &str,
    change_summary: Option<&str>,
    message_id: Option<&str>,
    request_id: Option<&str>,
    tool_call_id: Option<&str>,
    call_hash: Option<&str>,
    on_version_written: F,
) -> AppResult<(ArtifactDocument, bool)>
where
    F: FnOnce(&Connection, &str, &str, &str, &str) -> AppResult<()>,
{
    validate_source(source)?;
    let change_summary = validate_change_summary(change_summary)?;
    validate_idempotency(request_id, tool_call_id, call_hash)?;

    let current_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, None)?;
    ensure_targeted_edit_allowed(current_doc.r#type)?;
    if current_doc.version_id != base_version_id {
        return Err(AppError::invalid(
            "artifact changed since proposal was created; stale base version rejected",
        ));
    }

    let computed = compute_targeted_patch(
        current_doc.r#type,
        &current_doc.content,
        target,
        expected_hash,
        proposed_fragment,
    )?;
    let next_title = match proposed_title {
        Some(raw) => validate_title(raw)?,
        None => current_doc.title.clone(),
    };
    if computed.is_noop && next_title == current_doc.title {
        return Ok((current_doc, true));
    }

    let version_id = new_id();
    let stored = store_content(data_dir, &version_id, &computed.new_full_content)?;
    let created_at = now_ms();
    let summary = change_summary.unwrap_or_else(|| "应用局部修改".to_owned());

    let write_result = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        let (owner, current_ver): (String, String) = tx.query_row(
            "SELECT conversation_id, current_version_id FROM artifacts WHERE id = ?1",
            [artifact_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure_conversation_owner(&owner, conversation_id)?;
        if current_ver != base_version_id {
            return Err(AppError::invalid(
                "artifact changed concurrently; stale base version rejected",
            ));
        }
        insert_version(
            &tx,
            &version_id,
            artifact_id,
            Some(base_version_id),
            source,
            message_id,
            current_doc.language.as_deref(),
            Some(&next_title),
            Some(&summary),
            None,
            &stored,
            request_id,
            tool_call_id,
            call_hash,
            created_at,
        )?;
        on_version_written(
            &tx,
            artifact_id,
            base_version_id,
            &version_id,
            &computed.new_full_content,
        )?;
        let changed = tx.execute(
            "UPDATE artifacts SET current_version_id = ?1, title = ?2, updated_at = ?3
             WHERE id = ?4 AND current_version_id = ?5",
            params![version_id, next_title, created_at, artifact_id, base_version_id],
        )?;
        if changed != 1 {
            return Err(AppError::invalid(
                "artifact changed concurrently; stale base version rejected",
            ));
        }
        tx.commit()?;
        Ok(())
    })();
    if write_result.is_err() {
        cleanup_stored_file(&stored);
    }
    write_result?;
    let updated = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(&version_id))?;
    Ok((updated, false))
}

/// Revert variant allowing caller to restore source bindings inside the same SQLite write transaction.
pub fn revert_with_hook<F>(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    target_version_id: &str,
    on_version_written: F,
) -> AppResult<ArtifactDocument>
where
    F: FnOnce(&Connection, &str, &str, &str, &str) -> AppResult<()>,
{
    if target_version_id == base_version_id {
        return Err(AppError::invalid("cannot revert to the current version"));
    }
    let target = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(target_version_id))?;
    let current = read_scoped(conn, data_dir, conversation_id, artifact_id, None)?;
    if current.version_id != base_version_id {
        return Err(AppError::invalid(
            "artifact changed since it was read; reload before reverting",
        ));
    }
    let summary = format!("恢复自 v{}", target.version_number);
    let version_id = new_id();
    let stored = store_content(data_dir, &version_id, &target.content)?;
    let created_at = now_ms();
    let write_result = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        let (owner, cur): (String, String) = tx.query_row(
            "SELECT conversation_id, current_version_id FROM artifacts WHERE id = ?1",
            [artifact_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure_conversation_owner(&owner, conversation_id)?;
        if cur != base_version_id {
            return Err(AppError::invalid(
                "artifact changed concurrently; reload before reverting",
            ));
        }
        insert_version(
            &tx,
            &version_id,
            artifact_id,
            Some(base_version_id),
            "user",
            None,
            target.language.as_deref(),
            Some(&target.title),
            Some(&summary),
            Some(target_version_id),
            &stored,
            None,
            None,
            None,
            created_at,
        )?;
        on_version_written(
            &tx,
            artifact_id,
            target_version_id,
            &version_id,
            &target.content,
        )?;
        let changed = tx.execute(
            "UPDATE artifacts SET current_version_id = ?1, title = ?2, updated_at = ?3
             WHERE id = ?4 AND current_version_id = ?5",
            params![version_id, target.title, created_at, artifact_id, base_version_id],
        )?;
        if changed != 1 {
            return Err(AppError::invalid(
                "artifact changed concurrently; reload before reverting",
            ));
        }
        tx.commit()?;
        Ok(())
    })();
    if write_result.is_err() {
        cleanup_stored_file(&stored);
    }
    write_result?;
    read_scoped(conn, data_dir, conversation_id, artifact_id, Some(&version_id))
}

// ---------------------------------------------------------------- version diff engine

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineDiffEntryKind {
    Equal,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineDiffEntry {
    pub kind: LineDiffEntryKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineDiffResult {
    pub entries: Vec<LineDiffEntry>,
    pub added_count: usize,
    pub removed_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StructuralDiffKind {
    Added,
    Removed,
    Modified,
    Moved,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuralDiffEntry {
    pub node_id: String,
    pub node_type: String,
    pub status: StructuralDiffKind,
    pub changed_fields: Vec<String>,
    pub before_json: Option<String>,
    pub after_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartFieldDiff {
    pub field: String,
    pub before_value: String,
    pub after_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDiffResult {
    pub artifact_id: String,
    pub artifact_type: ArtifactType,
    pub from_version_id: String,
    pub from_version_number: u32,
    pub to_version_id: String,
    pub to_version_number: u32,
    pub title_changed: bool,
    pub from_title: String,
    pub to_title: String,
    pub line_diff: LineDiffResult,
    pub node_diffs: Vec<StructuralDiffEntry>,
    pub chart_diffs: Vec<ChartFieldDiff>,
}

/// Computes a bounded line-by-line diff with prefix/suffix trimming and LCS backtracking.
pub fn compute_line_diff(from: &str, to: &str) -> LineDiffResult {
    let old_lines: Vec<&str> = from.lines().collect();
    let new_lines: Vec<&str> = to.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len() && prefix < new_lines.len() && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut old_end = old_lines.len();
    let mut new_end = new_lines.len();
    while old_end > prefix && new_end > prefix && old_lines[old_end - 1] == new_lines[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }

    let mut entries = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut truncated = false;

    for (idx, line) in old_lines[..prefix].iter().enumerate() {
        entries.push(LineDiffEntry {
            kind: LineDiffEntryKind::Equal,
            old_line: Some((idx + 1) as u32),
            new_line: Some((idx + 1) as u32),
            text: (*line).to_owned(),
        });
    }

    let mid_old = &old_lines[prefix..old_end];
    let mid_new = &new_lines[prefix..new_end];
    const MAX_DP_CELLS: usize = 1_500_000;
    if mid_old.len().saturating_mul(mid_new.len()) <= MAX_DP_CELLS {
        let m = mid_old.len();
        let n = mid_new.len();
        let stride = n + 1;
        let mut dp = vec![0u32; (m + 1) * stride];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * stride + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * stride + (j + 1)] + 1
                } else {
                    dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
                };
            }
        }
        let mut i = 0usize;
        let mut j = 0usize;
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                entries.push(LineDiffEntry {
                    kind: LineDiffEntryKind::Equal,
                    old_line: Some((prefix + i + 1) as u32),
                    new_line: Some((prefix + j + 1) as u32),
                    text: mid_old[i].to_owned(),
                });
                i += 1;
                j += 1;
            } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
                entries.push(LineDiffEntry {
                    kind: LineDiffEntryKind::Removed,
                    old_line: Some((prefix + i + 1) as u32),
                    new_line: None,
                    text: mid_old[i].to_owned(),
                });
                removed += 1;
                i += 1;
            } else {
                entries.push(LineDiffEntry {
                    kind: LineDiffEntryKind::Added,
                    old_line: None,
                    new_line: Some((prefix + j + 1) as u32),
                    text: mid_new[j].to_owned(),
                });
                added += 1;
                j += 1;
            }
        }
        while i < m {
            entries.push(LineDiffEntry {
                kind: LineDiffEntryKind::Removed,
                old_line: Some((prefix + i + 1) as u32),
                new_line: None,
                text: mid_old[i].to_owned(),
            });
            removed += 1;
            i += 1;
        }
        while j < n {
            entries.push(LineDiffEntry {
                kind: LineDiffEntryKind::Added,
                old_line: None,
                new_line: Some((prefix + j + 1) as u32),
                text: mid_new[j].to_owned(),
            });
            added += 1;
            j += 1;
        }
    } else {
        truncated = true;
        for (i, line) in mid_old.iter().enumerate() {
            entries.push(LineDiffEntry {
                kind: LineDiffEntryKind::Removed,
                old_line: Some((prefix + i + 1) as u32),
                new_line: None,
                text: (*line).to_owned(),
            });
            removed += 1;
        }
        for (j, line) in mid_new.iter().enumerate() {
            entries.push(LineDiffEntry {
                kind: LineDiffEntryKind::Added,
                old_line: None,
                new_line: Some((prefix + j + 1) as u32),
                text: (*line).to_owned(),
            });
            added += 1;
        }
    }

    let suffix_len = old_lines.len() - old_end;
    for k in 0..suffix_len {
        entries.push(LineDiffEntry {
            kind: LineDiffEntryKind::Equal,
            old_line: Some((old_end + k + 1) as u32),
            new_line: Some((new_end + k + 1) as u32),
            text: old_lines[old_end + k].to_owned(),
        });
    }

    LineDiffResult {
        entries,
        added_count: added,
        removed_count: removed,
        truncated,
    }
}

struct IndexedNode {
    node_type: String,
    parent_id: Option<String>,
    child_index: usize,
    value: Value,
}

fn index_composition_nodes(json_text: &str) -> AppResult<BTreeMap<String, IndexedNode>> {
    let parsed: Value = serde_json::from_str(json_text)
        .map_err(|err| AppError::invalid(format!("invalid composition JSON: {err}")))?;
    let mut map = BTreeMap::new();
    fn walk(
        node: &Value,
        parent_id: Option<&str>,
        child_index: usize,
        out: &mut BTreeMap<String, IndexedNode>,
    ) {
        let Some(obj) = node.as_object() else { return };
        let Some(id) = obj.get("id").and_then(Value::as_str) else { return };
        let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("Unknown").to_owned();
        out.insert(
            id.to_owned(),
            IndexedNode {
                node_type,
                parent_id: parent_id.map(str::to_owned),
                child_index,
                value: node.clone(),
            },
        );
        if let Some(children) = obj.get("children").and_then(Value::as_array) {
            for (idx, child) in children.iter().enumerate() {
                walk(child, Some(id), idx, out);
            }
        }
    }
    if let Some(root) = parsed.get("root") {
        walk(root, None, 0, &mut map);
    }
    Ok(map)
}

/// Computes structural diff across two `CompositionSpec` documents indexed by stable node `id`.
pub fn compute_composition_diff(from_json: &str, to_json: &str) -> AppResult<Vec<StructuralDiffEntry>> {
    let old_map = index_composition_nodes(from_json)?;
    let new_map = index_composition_nodes(to_json)?;
    let mut all_ids = BTreeSet::new();
    all_ids.extend(old_map.keys().cloned());
    all_ids.extend(new_map.keys().cloned());

    let mut out = Vec::new();
    for id in all_ids {
        match (old_map.get(&id), new_map.get(&id)) {
            (None, Some(after)) => out.push(StructuralDiffEntry {
                node_id: id,
                node_type: after.node_type.clone(),
                status: StructuralDiffKind::Added,
                changed_fields: Vec::new(),
                before_json: None,
                after_json: Some(serde_json::to_string_pretty(&after.value)?),
            }),
            (Some(before), None) => out.push(StructuralDiffEntry {
                node_id: id,
                node_type: before.node_type.clone(),
                status: StructuralDiffKind::Removed,
                changed_fields: Vec::new(),
                before_json: Some(serde_json::to_string_pretty(&before.value)?),
                after_json: None,
            }),
            (Some(before), Some(after)) => {
                let mut changed_fields = Vec::new();
                if let (Some(bo), Some(ao)) = (before.value.as_object(), after.value.as_object()) {
                    let mut keys = BTreeSet::new();
                    keys.extend(bo.keys().cloned());
                    keys.extend(ao.keys().cloned());
                    for k in keys {
                        // Compare container children by ID order separately so editing a grandchild
                        // does not mark every ancestor as content-modified.
                        if k == "children" {
                            let b_ids: Vec<_> = bo
                                .get(&k)
                                .and_then(Value::as_array)
                                .map(|arr| arr.iter().filter_map(|c| c.get("id").and_then(Value::as_str)).collect())
                                .unwrap_or_default();
                            let a_ids: Vec<_> = ao
                                .get(&k)
                                .and_then(Value::as_array)
                                .map(|arr| arr.iter().filter_map(|c| c.get("id").and_then(Value::as_str)).collect())
                                .unwrap_or_default();
                            if b_ids != a_ids {
                                changed_fields.push("childrenOrder".to_owned());
                            }
                            continue;
                        }
                        if bo.get(&k) != ao.get(&k) {
                            changed_fields.push(k);
                        }
                    }
                }
                let moved = before.parent_id != after.parent_id || before.child_index != after.child_index;
                let status = if !changed_fields.is_empty() {
                    StructuralDiffKind::Modified
                } else if moved {
                    StructuralDiffKind::Moved
                } else {
                    StructuralDiffKind::Unchanged
                };
                out.push(StructuralDiffEntry {
                    node_id: id,
                    node_type: after.node_type.clone(),
                    status,
                    changed_fields,
                    before_json: if status == StructuralDiffKind::Modified {
                        Some(serde_json::to_string_pretty(&before.value)?)
                    } else {
                        None
                    },
                    after_json: if status == StructuralDiffKind::Modified {
                        Some(serde_json::to_string_pretty(&after.value)?)
                    } else {
                        None
                    },
                });
            }
            (None, None) => {}
        }
    }
    Ok(out)
}

/// Computes field-level diff for two standalone `ChartSpec` JSON documents.
pub fn compute_chart_diff(from_json: &str, to_json: &str) -> AppResult<Vec<ChartFieldDiff>> {
    let old_val: Value = serde_json::from_str(from_json)
        .map_err(|err| AppError::invalid(format!("invalid chart JSON: {err}")))?;
    let new_val: Value = serde_json::from_str(to_json)
        .map_err(|err| AppError::invalid(format!("invalid chart JSON: {err}")))?;
    let (Some(old_obj), Some(new_obj)) = (old_val.as_object(), new_val.as_object()) else {
        return Err(AppError::invalid("chart JSON root must be an object"));
    };
    let mut keys = BTreeSet::new();
    keys.extend(old_obj.keys().cloned());
    keys.extend(new_obj.keys().cloned());
    let mut diffs = Vec::new();
    for key in keys {
        let bv = old_obj.get(&key);
        let av = new_obj.get(&key);
        if bv != av {
            diffs.push(ChartFieldDiff {
                field: key,
                before_value: bv.map(|v| serde_json::to_string(v).unwrap_or_default()).unwrap_or_else(|| "—".to_owned()),
                after_value: av.map(|v| serde_json::to_string(v).unwrap_or_default()).unwrap_or_else(|| "—".to_owned()),
            });
        }
    }
    Ok(diffs)
}

/// Compares any two versions of the same artifact (enforcing conversation ownership).
pub fn diff_versions(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
) -> AppResult<VersionDiffResult> {
    let from_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(from_version_id))?;
    let to_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(to_version_id))?;
    let line_diff = compute_line_diff(&from_doc.content, &to_doc.content);
    let node_diffs = if from_doc.r#type == ArtifactType::Composition {
        compute_composition_diff(&from_doc.content, &to_doc.content)?
    } else {
        Vec::new()
    };
    let chart_diffs = if from_doc.r#type == ArtifactType::Chart {
        compute_chart_diff(&from_doc.content, &to_doc.content)?
    } else {
        Vec::new()
    };
    Ok(VersionDiffResult {
        artifact_id: artifact_id.to_owned(),
        artifact_type: from_doc.r#type,
        from_version_id: from_doc.version_id,
        from_version_number: from_doc.version_number,
        to_version_id: to_doc.version_id,
        to_version_number: to_doc.version_number,
        title_changed: from_doc.title != to_doc.title,
        from_title: from_doc.title,
        to_title: to_doc.title,
        line_diff,
        node_diffs,
        chart_diffs,
    })
}

// ---------------------------------------------------------------- frozen Batch 0 contract bridges & proposal DB CRUD

pub fn target_to_patch_spec(target: &ArtifactEditTarget) -> AppResult<PatchTargetSpec> {
    match target.kind {
        ArtifactTargetKind::WholeDocument => Ok(PatchTargetSpec::WholeArtifact),
        ArtifactTargetKind::MarkdownParagraph => {
            let start_line = target
                .start_line
                .ok_or_else(|| AppError::invalid("markdownParagraph target requires startLine"))?;
            let end_line = target.end_line.unwrap_or(start_line);
            Ok(PatchTargetSpec::MarkdownParagraph {
                start_line,
                end_line,
                occurrence_index: target.occurrence,
                heading_path: if target.heading_path.is_empty() {
                    None
                } else {
                    Some(target.heading_path.join(" / "))
                },
            })
        }
        ArtifactTargetKind::CodeLines => {
            let start_line = target
                .start_line
                .ok_or_else(|| AppError::invalid("codeLines target requires startLine"))?;
            let end_line = target.end_line.unwrap_or(start_line);
            Ok(PatchTargetSpec::CodeLines {
                start_line,
                end_line,
            })
        }
        ArtifactTargetKind::CompositionNode => {
            let node_id = target
                .node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("compositionNode target requires nodeId"))?;
            Ok(PatchTargetSpec::CompositionNode {
                node_id: node_id.to_owned(),
            })
        }
    }
}

pub fn locate_target_contract(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    version_id: &str,
    target: &ArtifactEditTarget,
) -> AppResult<ArtifactTargetResolved> {
    let doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(version_id))?;
    let spec = target_to_patch_spec(target)?;
    let located = locate_target(doc.r#type, &doc.content, &spec, None)?;
    Ok(ArtifactTargetResolved {
        artifact_id: doc.id,
        version_id: doc.version_id,
        target: target.clone(),
        original_fragment: located.original_fragment,
        original_hash: located.original_hash,
        start_line: located.start_line,
        end_line: located.end_line,
        byte_start: located.start_byte,
        byte_end: located.end_byte,
    })
}

pub fn diff_versions_contract(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
) -> AppResult<ArtifactDiff> {
    let from_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(from_version_id))?;
    let to_doc = read_scoped(conn, data_dir, conversation_id, artifact_id, Some(to_version_id))?;
    let internal = diff_versions(
        conn,
        data_dir,
        conversation_id,
        artifact_id,
        from_version_id,
        to_version_id,
    )?;
    let lines: Vec<ArtifactDiffLine> = internal
        .line_diff
        .entries
        .into_iter()
        .map(|entry| ArtifactDiffLine {
            kind: match entry.kind {
                LineDiffEntryKind::Equal => DiffLineKind::Context,
                LineDiffEntryKind::Added => DiffLineKind::Added,
                LineDiffEntryKind::Removed => DiffLineKind::Removed,
            },
            from_line: entry.old_line,
            to_line: entry.new_line,
            text: entry.text,
        })
        .collect();
    let nodes: Vec<ArtifactNodeDiff> = internal
        .node_diffs
        .into_iter()
        .map(|node| ArtifactNodeDiff {
            node_id: node.node_id,
            node_type: node.node_type,
            kind: match node.status {
                StructuralDiffKind::Unchanged => ArtifactNodeDiffKind::Unchanged,
                StructuralDiffKind::Added => ArtifactNodeDiffKind::Added,
                StructuralDiffKind::Removed => ArtifactNodeDiffKind::Removed,
                StructuralDiffKind::Modified | StructuralDiffKind::Moved => {
                    ArtifactNodeDiffKind::Modified
                }
            },
            before_json: node.before_json,
            after_json: node.after_json,
        })
        .collect();
    let identical = from_doc.title == to_doc.title && from_doc.content == to_doc.content;
    let mut summary_items: Vec<String> = Vec::new();
    if from_doc.title != to_doc.title {
        summary_items.push(format!("标题由「{}」改为「{}」", from_doc.title, to_doc.title));
    }
    let changed_nodes: Vec<&ArtifactNodeDiff> = nodes
        .iter()
        .filter(|n| n.kind != ArtifactNodeDiffKind::Unchanged)
        .collect();
    if !changed_nodes.is_empty() {
        for n in changed_nodes {
            let verb = match n.kind {
                ArtifactNodeDiffKind::Added => "新增",
                ArtifactNodeDiffKind::Removed => "删除",
                ArtifactNodeDiffKind::Modified => "修改",
                ArtifactNodeDiffKind::Unchanged => continue,
            };
            summary_items.push(format!("{verb}组件 {} ({})", n.node_id, n.node_type));
        }
    } else {
        // Group contiguous changed line hunks into human-readable section summaries.
        let mut idx = 0usize;
        while idx < lines.len() {
            if lines[idx].kind == DiffLineKind::Context {
                idx += 1;
                continue;
            }
            let start = idx;
            let mut added = 0usize;
            let mut removed = 0usize;
            let mut start_line: Option<u32> = None;
            while idx < lines.len() && lines[idx].kind != DiffLineKind::Context {
                if start_line.is_none() {
                    start_line = lines[idx].to_line.or(lines[idx].from_line);
                }
                match lines[idx].kind {
                    DiffLineKind::Added => added += 1,
                    DiffLineKind::Removed => removed += 1,
                    DiffLineKind::Context => {}
                }
                idx += 1;
            }
            let snippet = lines[start..idx]
                .iter()
                .find(|l| !l.text.trim().is_empty())
                .map(|l| l.text.trim().chars().take(32).collect::<String>())
                .unwrap_or_default();
            let line_label = start_line.map(|n| format!("第 {n} 行附近")).unwrap_or_else(|| "内容变更".into());
            summary_items.push(format!("{line_label}：+{added}/-{removed} 行（{snippet}）"));
        }
    }
    Ok(ArtifactDiff {
        artifact_id: internal.artifact_id,
        artifact_type: internal.artifact_type,
        from_version_id: internal.from_version_id,
        from_version_number: internal.from_version_number,
        to_version_id: internal.to_version_id,
        to_version_number: internal.to_version_number,
        from_title: internal.from_title,
        to_title: internal.to_title,
        lines,
        nodes,
        summary_items,
        identical,
        from_content: from_doc.content,
        to_content: to_doc.content,
    })
}

fn proposal_from_row(row: &Row<'_>) -> rusqlite::Result<ArtifactEditProposal> {
    let target_json: String = row.get(4)?;
    let target: ArtifactEditTarget = serde_json::from_str(&target_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let status_str: String = row.get(12)?;
    let status = status_str.parse::<ArtifactProposalStatus>().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(12, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(ArtifactEditProposal {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        artifact_id: row.get(2)?,
        base_version_id: row.get(3)?,
        target,
        original_hash: row.get(5)?,
        original_fragment: row.get(6)?,
        proposed_fragment: row.get(7)?,
        proposed_title: row.get(8)?,
        change_summary: row.get(9)?,
        request_id: row.get(10)?,
        call_id: row.get(11)?,
        status,
        result_version_id: row.get(13)?,
        created_at: row.get(14)?,
        resolved_at: row.get(15)?,
    })
}

pub fn proposal_create(
    conn: &Connection,
    data_dir: &Path,
    input: &ArtifactEditProposalCreateInput,
) -> AppResult<ArtifactEditProposal> {
    let current = read_scoped(conn, data_dir, &input.conversation_id, &input.artifact_id, None)?;
    ensure_targeted_edit_allowed(current.r#type)?;
    if current.version_id != input.base_version_id {
        return Err(AppError::invalid(
            "artifact changed before proposal could be created; reload latest version",
        ));
    }
    let spec = target_to_patch_spec(&input.target)?;
    let located = locate_target(current.r#type, &current.content, &spec, None)?;
    // Validate the proposed fragment against the base document without writing a new version.
    let _computed = compute_targeted_patch(
        current.r#type,
        &current.content,
        &spec,
        &located.original_hash,
        &input.proposed_fragment,
    )?;
    if let Some(title) = input.proposed_title.as_deref() {
        validate_title(title)?;
    }
    let summary = validate_change_summary(input.change_summary.as_deref())?
        .unwrap_or_else(|| "局部修改提案".to_owned());
    let target_json = serde_json::to_string(&input.target)?;
    let id = new_id();
    let created_at = now_ms();
    conn.execute(
        "INSERT INTO artifact_edit_proposals
         (id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
          original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
          call_id, status, result_version_id, created_at, resolved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'pending', NULL, ?13, NULL)",
        params![
            id,
            input.conversation_id,
            input.artifact_id,
            input.base_version_id,
            target_json,
            located.original_hash,
            located.original_fragment,
            input.proposed_fragment,
            input.proposed_title,
            summary,
            input.request_id,
            input.call_id,
            created_at,
        ],
    )?;
    proposal_get(conn, &input.conversation_id, &id)
}

pub fn proposal_get(
    conn: &Connection,
    conversation_id: &str,
    proposal_id: &str,
) -> AppResult<ArtifactEditProposal> {
    let proposal: ArtifactEditProposal = conn.query_row(
        "SELECT id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
                original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
                call_id, status, result_version_id, created_at, resolved_at
         FROM artifact_edit_proposals
         WHERE id = ?1",
        [proposal_id],
        proposal_from_row,
    )?;
    ensure_conversation_owner(&proposal.conversation_id, conversation_id)?;
    Ok(proposal)
}

pub fn proposal_list(
    conn: &Connection,
    conversation_id: &str,
    artifact_id: Option<&str>,
) -> AppResult<Vec<ArtifactEditProposal>> {
    crate::repo::conversation::get(conn, conversation_id)?;
    let sql = if artifact_id.is_some() {
        "SELECT id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
                original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
                call_id, status, result_version_id, created_at, resolved_at
         FROM artifact_edit_proposals
         WHERE conversation_id = ?1 AND artifact_id = ?2
         ORDER BY created_at DESC, id DESC"
    } else {
        "SELECT id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
                original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
                call_id, status, result_version_id, created_at, resolved_at
         FROM artifact_edit_proposals
         WHERE conversation_id = ?1
         ORDER BY created_at DESC, id DESC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = if let Some(aid) = artifact_id {
        stmt.query_map(params![conversation_id, aid], proposal_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        stmt.query_map(params![conversation_id], proposal_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(rows)
}

pub fn proposal_reject(
    conn: &Connection,
    conversation_id: &str,
    proposal_id: &str,
) -> AppResult<ArtifactEditProposal> {
    let proposal = proposal_get(conn, conversation_id, proposal_id)?;
    if proposal.status != ArtifactProposalStatus::Pending {
        return Err(AppError::invalid("only pending proposals can be rejected"));
    }
    let resolved_at = now_ms();
    conn.execute(
        "UPDATE artifact_edit_proposals SET status = 'rejected', resolved_at = ?1
         WHERE id = ?2 AND status = 'pending'",
        params![resolved_at, proposal_id],
    )?;
    proposal_get(conn, conversation_id, proposal_id)
}

/// Cancels pending artifact edit proposals in `conversation_id` created at or after `since_ms`.
/// Existing artifacts and already-applied versions remain untouched.
pub fn cancel_pending_proposals_since(
    conn: &Connection,
    conversation_id: &str,
    since_ms: i64,
) -> AppResult<u32> {
    let resolved_at = now_ms();
    let affected = conn.execute(
        "UPDATE artifact_edit_proposals
         SET status = 'cancelled', resolved_at = ?1
         WHERE conversation_id = ?2 AND status = 'pending' AND created_at >= ?3",
        params![resolved_at, conversation_id, since_ms],
    )?;
    Ok(u32::try_from(affected).unwrap_or(u32::MAX))
}

/// Applies a pending edit proposal atomically. Marks stale proposals `stale` without overwriting,
/// skips creating a new version on identical no-op (`status = 'cancelled'`, `result_version_id = NULL`),
/// stores `edit_target_json` on the new version, and invokes `on_version_written` in the same tx.
pub fn proposal_apply_with_hook<F>(
    conn: &Connection,
    data_dir: &Path,
    conversation_id: &str,
    proposal_id: &str,
    on_version_written: F,
) -> AppResult<(ArtifactDocument, ArtifactEditProposal, bool)>
where
    F: FnOnce(&Connection, &str, &str, &str, &str) -> AppResult<()>,
{
    let proposal = proposal_get(conn, conversation_id, proposal_id)?;
    if proposal.status != ArtifactProposalStatus::Pending {
        return Err(AppError::invalid("proposal is no longer pending"));
    }
    let current = read_scoped(conn, data_dir, conversation_id, &proposal.artifact_id, None)?;
    // Pending proposals can predate this guard or arrive through an import.
    // Reject before even updating stale/cancelled status or invoking a hook.
    ensure_targeted_edit_allowed(current.r#type)?;
    if current.version_id != proposal.base_version_id {
        let now = now_ms();
        let _ = conn.execute(
            "UPDATE artifact_edit_proposals SET status = 'stale', resolved_at = ?1
             WHERE id = ?2 AND status = 'pending'",
            params![now, proposal_id],
        );
        return Err(AppError::invalid(
            "artifact changed since proposal was created; stale base version rejected",
        ));
    }

    let spec = target_to_patch_spec(&proposal.target)?;
    let target_json = serde_json::to_string(&proposal.target)?;
    let (doc, is_noop) = apply_targeted_patch_with_hook(
        conn,
        data_dir,
        conversation_id,
        &proposal.artifact_id,
        &proposal.base_version_id,
        &spec,
        &proposal.original_hash,
        &proposal.proposed_fragment,
        proposal.proposed_title.as_deref(),
        "agent",
        Some(&proposal.change_summary),
        None,
        None,
        None,
        None,
        |tx, art_id, from_ver, to_ver, new_content| {
            tx.execute(
                "UPDATE artifact_versions SET edit_target_json = ?1 WHERE id = ?2",
                params![target_json, to_ver],
            )?;
            on_version_written(tx, art_id, from_ver, to_ver, new_content)?;
            let now = now_ms();
            let changed = tx.execute(
                "UPDATE artifact_edit_proposals
                 SET status = 'applied', result_version_id = ?1, resolved_at = ?2
                 WHERE id = ?3 AND status = 'pending'",
                params![to_ver, now, proposal_id],
            )?;
            if changed != 1 {
                return Err(AppError::invalid("proposal was resolved concurrently"));
            }
            Ok(())
        },
    )?;

    if is_noop {
        let now = now_ms();
        conn.execute(
            "UPDATE artifact_edit_proposals SET status = 'cancelled', result_version_id = NULL, resolved_at = ?1
             WHERE id = ?2 AND status = 'pending'",
            params![now, proposal_id],
        )?;
    }

    let updated_proposal = proposal_get(conn, conversation_id, proposal_id)?;
    Ok((doc, updated_proposal, is_noop))
}

/// Copies immutable source bindings from `from_version_id` onto `to_version_id` inside the
/// caller's SQLite transaction. Used for version creation, targeted edits, and revert-to-old-version
/// until/alongside S4's `citations::binding` helpers.
pub fn copy_version_source_bindings(
    tx: &Connection,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
) -> AppResult<()> {
    let mut stmt = tx.prepare(
        "SELECT source_id, local_label, label_group, position, anchor_json, verification_status
         FROM artifact_version_sources
         WHERE artifact_id = ?1 AND version_id = ?2
         ORDER BY COALESCE(position, 999999) ASC, local_label ASC",
    )?;
    let rows = stmt
        .query_map(params![artifact_id, from_version_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let created_at = now_ms();
    for (source_id, local_label, label_group, position, anchor_json, verification_status) in rows {
        tx.execute(
            "INSERT INTO artifact_version_sources
             (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                new_id(),
                artifact_id,
                to_version_id,
                source_id,
                local_label,
                label_group,
                position,
                anchor_json,
                verification_status,
                created_at,
            ],
        )?;
    }
    Ok(())
}

/// Loads bound sources for an Artifact version for Markdown footnote, JSON manifest, and PNG
/// attribution exports. Preserves missing-attachment notices cleanly.
pub fn load_version_sources(
    conn: &Connection,
    artifact_id: &str,
    version_id: &str,
) -> AppResult<Vec<SourceAttributionEntry>> {
    let mut stmt = conn.prepare(
        "SELECT b.local_label, s.id, s.title, s.domain, s.safe_url, s.published_at, s.retrieved_at,
                s.provider_display_name, s.snippet_basis, s.locator_json, b.verification_status,
                s.asset_id, a.id
         FROM artifact_version_sources b
         JOIN source_snapshots s ON s.id = b.source_id
         LEFT JOIN assets a ON a.id = s.asset_id
         WHERE b.artifact_id = ?1 AND b.version_id = ?2
         ORDER BY COALESCE(b.position, 999999) ASC, b.local_label ASC",
    )?;
    let rows = stmt
        .query_map(params![artifact_id, version_id], |row| {
            let basis_raw: String = row.get(8)?;
            let basis_label = match basis_raw.as_str() {
                "searchSnippet" => "根据搜索摘要",
                "linkLeadOnly" => "仅链接线索（无摘要，不作事实支撑）",
                "attachmentExcerpt" => "本地附件摘录",
                "tableRow" => "表格行摘录",
                "manualEntry" => "手动引用",
                other => other,
            }
            .to_owned();
            let locator_json: Option<String> = row.get(9)?;
            let locator_summary = locator_json.as_deref().and_then(format_locator_summary);
            let ver_status: String = row.get(10)?;
            let snapshot_asset_id: Option<String> = row.get(11)?;
            let joined_asset_id: Option<String> = row.get(12)?;
            let missing_attachment = ver_status == "assetMissing"
                || (snapshot_asset_id.is_some() && joined_asset_id.is_none());
            Ok(SourceAttributionEntry {
                local_label: row.get(0)?,
                source_id: row.get(1)?,
                title: row.get(2)?,
                domain: row.get(3)?,
                safe_url: row.get(4)?,
                published_at: row.get(5)?,
                retrieved_at: row.get(6)?,
                provider_name: row.get(7)?,
                snippet_basis: basis_label,
                locator_summary,
                missing_attachment,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn format_locator_summary(json_str: &str) -> Option<String> {
    let val: Value = serde_json::from_str(json_str).ok()?;
    let obj = val.as_object()?;
    let mut parts = Vec::new();
    if let Some(sheet) = obj.get("sheetName").and_then(Value::as_str) {
        parts.push(format!("工作表 {sheet}"));
    }
    if let (Some(ps), Some(pe)) = (obj.get("pageStart").and_then(Value::as_u64), obj.get("pageEnd").and_then(Value::as_u64)) {
        if ps == pe {
            parts.push(format!("第 {ps} 页"));
        } else {
            parts.push(format!("第 {ps}–{pe} 页"));
        }
    } else if let Some(page) = obj.get("page").and_then(Value::as_u64) {
        parts.push(format!("第 {page} 页"));
    }
    if let (Some(rs), Some(re)) = (obj.get("rowStart").and_then(Value::as_u64), obj.get("rowEnd").and_then(Value::as_u64)) {
        if rs == re {
            parts.push(format!("第 {rs} 行"));
        } else {
            parts.push(format!("第 {rs}–{re} 行"));
        }
    } else if let Some(ls) = obj.get("lineStart").and_then(Value::as_u64) {
        let le = obj.get("lineEnd").and_then(Value::as_u64).unwrap_or(ls);
        if ls == le {
            parts.push(format!("第 {ls} 行"));
        } else {
            parts.push(format!("第 {ls}–{le} 行"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{MessageRole, MessageStatus};
    use crate::repo::{conversation, message, test_conn};

    fn test_dir(name: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-artifact-{name}-{}", new_id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn create_read_update_history_and_conflict_are_versioned() {
        let conn = test_conn();
        let conversation = conversation::create(&conn, "Artifact").unwrap();
        let message = message::insert(
            &conn,
            &conversation.id,
            MessageRole::Assistant,
            "Drafting an artifact",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let root = test_dir("version");
        let created = create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            " Notes ",
            "# Notes\n\nDraft",
            None,
            "agent",
            Some(&message.id),
            Some("request-1"),
            Some("call-1"),
            Some("hash-1"),
        )
        .unwrap();
        assert_eq!(created.title, "Notes");
        assert_eq!(created.content, "# Notes\n\nDraft");
        assert_eq!(created.source, "agent");
        assert_eq!(created.sha256, hash_bytes(created.content.as_bytes()));

        let duplicate = create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            "Notes",
            "# Notes\n\nDraft",
            None,
            "agent",
            Some(&message.id),
            Some("request-1"),
            Some("call-1"),
            Some("hash-1"),
        )
        .unwrap();
        assert_eq!(duplicate.id, created.id);
        assert_eq!(duplicate.version_id, created.version_id);
        assert!(create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            "Changed",
            "different",
            None,
            "agent",
            None,
            Some("request-1"),
            Some("call-1"),
            Some("hash-2"),
        )
        .is_err());

        let updated = update(
            &conn,
            &root,
            &created.id,
            &created.version_id,
            "# Notes\n\nRevised",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            updated.parent_version_id.as_deref(),
            Some(created.version_id.as_str())
        );
        assert_eq!(updated.source, "user");
        assert_eq!(
            read(&conn, &root, &created.id, Some(&created.version_id))
                .unwrap()
                .content,
            "# Notes\n\nDraft"
        );
        assert_eq!(history(&conn, &created.id).unwrap().len(), 2);
        assert!(update(
            &conn,
            &root,
            &created.id,
            &created.version_id,
            "stale update",
            "user",
            None,
            None,
            None,
            None,
        )
        .is_err());

        let reverted = revert(
            &conn,
            &root,
            &created.id,
            &updated.version_id,
            &created.version_id,
        )
        .unwrap();
        assert_eq!(reverted.content, created.content);
        assert_eq!(
            reverted.parent_version_id.as_deref(),
            Some(updated.version_id.as_str())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn large_versions_use_private_files_and_verify_hashes() {
        let conn = test_conn();
        let conversation = conversation::create(&conn, "Large artifact").unwrap();
        let root = test_dir("large");
        let content = "界".repeat((INLINE_LIMIT / 3) + 8);
        let document = create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Code,
            "large",
            &content,
            Some("rust"),
            "agent",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(document.content, content);
        let path: String = conn
            .query_row(
                "SELECT file_path FROM artifact_versions WHERE id = ?1",
                [&document.version_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(path.starts_with("artifacts"));
        conn.execute(
            "UPDATE artifact_versions SET sha256 = 'bad' WHERE id = ?1",
            [&document.version_id],
        )
        .unwrap();
        assert!(read(&conn, &root, &document.id, None).is_err());
        let files = file_paths_for_conversation(&conn, &root, &conversation.id).unwrap();
        assert_eq!(files.len(), 1);
        remove_files(&files).unwrap();
        assert_eq!(
            read(&conn, &root, &document.id, Some(&document.version_id))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Internal
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_file_write_does_not_advance_or_create_versions() {
        let conn = test_conn();
        let conversation = conversation::create(&conn, "write failure").unwrap();
        let root = test_dir("write-failure");
        let original = create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            "original",
            "small and intact",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        fs::write(root.join("artifacts"), b"not a directory").unwrap();
        assert!(update(
            &conn,
            &root,
            &original.id,
            &original.version_id,
            &"x".repeat(INLINE_LIMIT + 1),
            "user",
            None,
            None,
            None,
            None,
        )
        .is_err());
        let current = read(&conn, &root, &original.id, None).unwrap();
        assert_eq!(current.version_id, original.version_id);
        assert_eq!(current.content, "small and intact");
        assert_eq!(history(&conn, &original.id).unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_bounds_and_corrupt_hash_are_rejected() {
        let conn = test_conn();
        let conversation = conversation::create(&conn, "bounds").unwrap();
        let root = test_dir("bounds");
        assert!(create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            "bad",
            &"x".repeat(MAX_ARTIFACT_BYTES + 1),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .is_err());
        let doc = create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Markdown,
            "valid",
            "safe",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute(
            "UPDATE artifact_versions SET sha256 = 'bad' WHERE id = ?1",
            [&doc.version_id],
        )
        .unwrap();
        assert!(read(&conn, &root, &doc.id, None).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn title_edits_noop_dedup_revert_metadata_and_spec_validation_work() {
        let conn = test_conn();
        let conversation = conversation::create(&conn, "Showcase").unwrap();
        let root = test_dir("showcase");
        let v1_json = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let v2_json = include_str!("../../tests/fixtures/artifact/monthly_report_bar.json");

        // Invalid composition fails without persisting.
        assert!(create(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Composition,
            "Bad",
            r#"{"schemaVersion":1,"root":{"id":"r","type":"Section","children":[]}}"#,
            None,
            "agent",
            None,
            None,
            None,
            None,
        )
        .is_err());

        let v1 = create_with_summary(
            &conn,
            &root,
            &conversation.id,
            ArtifactType::Composition,
            "六月月报",
            v1_json,
            None,
            "agent",
            Some("创建六月月报（折线图）"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v1.version_number, 1);
        assert_eq!(v1.change_summary.as_deref(), Some("创建六月月报（折线图）"));

        // Identical no-op update must NOT create a new version.
        let noop = update_with_options(
            &conn,
            &root,
            &v1.id,
            &v1.version_id,
            v1_json,
            Some("六月月报"),
            "user",
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(noop.version_id, v1.version_id);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 1);

        let v2 = update_with_options(
            &conn,
            &root,
            &v1.id,
            &v1.version_id,
            v2_json,
            None,
            "agent",
            Some("将趋势改为柱状图"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v2.version_number, 2);

        // User renames title only -> v3, while v2 keeps its old title.
        let v3 = update_with_options(
            &conn,
            &root,
            &v1.id,
            &v2.version_id,
            v2_json,
            Some("六月经营月报"),
            "user",
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v3.version_number, 3);
        assert_eq!(v3.title, "六月经营月报");
        assert_eq!(v3.change_summary.as_deref(), Some("修改标题"));
        assert_eq!(read(&conn, &root, &v1.id, Some(&v2.version_id)).unwrap().title, "六月月报");

        // Revert v2 while at v3 -> v4 with v2's content & title and reverted_from pointer.
        let v4 = revert(&conn, &root, &v1.id, &v3.version_id, &v2.version_id).unwrap();
        assert_eq!(v4.version_number, 4);
        assert_eq!(v4.content, v2_json);
        assert_eq!(v4.title, "六月月报");
        assert_eq!(v4.reverted_from_version_id.as_deref(), Some(v2.version_id.as_str()));
        assert_eq!(v4.change_summary.as_deref(), Some("恢复自 v2"));

        let hist = history(&conn, &v1.id).unwrap();
        assert_eq!(hist.len(), 4);
        assert_eq!(hist.iter().map(|v| v.version_number).collect::<Vec<_>>(), vec![4, 3, 2, 1]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn targeted_patch_handles_utf8_duplicates_crlf_and_noop() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Patch").unwrap();
        let other = conversation::create(&conn, "Other").unwrap();
        let root = test_dir("patch");

        // Multi-byte UTF-8 + CRLF + duplicate paragraphs
        let md = "# 季度复盘\r\n\r\n待补充说明 📊\r\n\r\n中间内容 中文✅\r\n\r\n待补充说明 📊\r\n";
        let v1 = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Markdown,
            "复盘",
            md,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Cross-session read/history/patch must reject loudly.
        assert!(read_scoped(&conn, &root, &other.id, &v1.id, None).is_err());
        assert!(history_scoped(&conn, &other.id, &v1.id).is_err());

        // Locate duplicate #2 (line 7, occurrence_index = 1)
        let dup2_target = PatchTargetSpec::MarkdownParagraph {
            start_line: 7,
            end_line: 7,
            occurrence_index: Some(1),
            heading_path: Some("季度复盘".to_owned()),
        };
        let located = locate_target(ArtifactType::Markdown, &v1.content, &dup2_target, None).unwrap();
        assert_eq!(located.original_fragment, "待补充说明 📊");
        assert_eq!(located.line_ending, "\r\n");

        // Wrong occurrence_index for line 7 must reject!
        let wrong_occ = PatchTargetSpec::MarkdownParagraph {
            start_line: 7,
            end_line: 7,
            occurrence_index: Some(0),
            heading_path: None,
        };
        assert!(locate_target(ArtifactType::Markdown, &v1.content, &wrong_occ, Some(&located.original_hash)).is_err());

        // Cross-session patch apply must reject without creating versions.
        assert!(apply_targeted_patch_with_hook(
            &conn,
            &root,
            &other.id,
            &v1.id,
            &v1.version_id,
            &dup2_target,
            &located.original_hash,
            "已补充结论",
            None,
            "agent",
            Some("改第二段"),
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .is_err());
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 1);

        // Tampered hash must reject without creating versions.
        assert!(apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &dup2_target,
            "0000000000000000000000000000000000000000000000000000000000000000",
            "已补充结论",
            None,
            "agent",
            None,
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .is_err());

        // Identical no-op patch must NOT create a new version.
        let (same_doc, is_noop) = apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &dup2_target,
            &located.original_hash,
            "待补充说明 📊",
            None,
            "agent",
            None,
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap();
        assert!(is_noop);
        assert_eq!(same_doc.version_id, v1.version_id);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 1);

        // Apply LF replacement onto CRLF doc: preserves CRLF and leaves duplicate #1 untouched!
        let (v2, is_noop) = apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &dup2_target,
            &located.original_hash,
            "结论一\n结论二 🚀",
            None,
            "agent",
            Some("补充第二段"),
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap();
        assert!(!is_noop);
        assert_eq!(
            v2.content,
            "# 季度复盘\r\n\r\n待补充说明 📊\r\n\r\n中间内容 中文✅\r\n\r\n结论一\r\n结论二 🚀\r\n"
        );

        // Stale base_version_id conflict must reject without overwriting v2.
        assert!(apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &dup2_target,
            &located.original_hash,
            "陈旧覆盖",
            None,
            "agent",
            None,
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .is_err());
        assert_eq!(read(&conn, &root, &v1.id, None).unwrap().version_id, v2.version_id);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 2);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn targeted_patch_composition_node_and_structural_diff() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "CompPatch").unwrap();
        let root = test_dir("comp-patch");
        let v1_json = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let v1 = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Composition,
            "月报",
            v1_json,
            None,
            "agent",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let target = PatchTargetSpec::CompositionNode {
            node_id: "trend".to_owned(),
        };
        let located = locate_target(ArtifactType::Composition, &v1.content, &target, None).unwrap();

        // Changing node id must reject.
        let bad_id_node = r#"{"id":"renamed","type":"Chart","spec":{"schemaVersion":1,"kind":"bar","categories":["四月"],"series":[{"name":"收入","values":[1]}]}}"#;
        assert!(compute_targeted_patch(
            ArtifactType::Composition,
            &v1.content,
            &target,
            &located.original_hash,
            bad_id_node,
        )
        .is_err());

        // Valid single-node patch changes ONLY `trend` from line -> bar.
        let bar_node = r#"{"id":"trend","type":"Chart","spec":{"schemaVersion":1,"kind":"bar","title":"收入趋势","unit":"元","categories":["四月","五月","六月"],"series":[{"name":"收入","values":[70200,78100,86400]}]}}"#;
        let (v2, is_noop) = apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &target,
            &located.original_hash,
            bar_node,
            None,
            "agent",
            Some("将趋势图改为柱状图"),
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap();
        assert!(!is_noop);

        let diff = diff_versions(&conn, &root, &conv.id, &v1.id, &v1.version_id, &v2.version_id).unwrap();
        let modified: Vec<_> = diff
            .node_diffs
            .iter()
            .filter(|d| d.status == StructuralDiffKind::Modified)
            .collect();
        assert_eq!(modified.len(), 1);
        assert_eq!(modified[0].node_id, "trend");
        assert_eq!(modified[0].changed_fields, vec!["spec"]);
        assert!(diff.line_diff.added_count > 0);
        assert!(diff.line_diff.removed_count > 0);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn simulated_disk_full_and_tx_rollback_preserve_current_version_pointer() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Rollback").unwrap();
        let root = test_dir("rollback");
        let v1 = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Code,
            "large",
            "small v1",
            Some("rust"),
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // 1. Simulated disk-full during temp file write leaves zero `.tmp` files and keeps v1 intact.
        let big = "界".repeat((INLINE_LIMIT / 3) + 16);
        let err = store_content_with_hook(&root, "fake-ver-id", &big, || {
            Err(AppError::internal("simulated disk full (ENOSPC)"))
        })
        .err()
        .unwrap();
        assert!(err.message.contains("ENOSPC"));
        let art_dir = root.join("artifacts");
        if art_dir.exists() {
            let leftovers: Vec<_> = fs::read_dir(&art_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .collect();
            assert!(leftovers.is_empty());
        }

        // 2. Simulated failure inside DB transaction hook rolls back both DB row and written large file!
        let tx_err = apply_targeted_patch_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v1.version_id,
            &PatchTargetSpec::WholeArtifact,
            &v1.sha256,
            &big,
            None,
            "user",
            Some("fail tx"),
            None,
            None,
            None,
            None,
            |_, _, _, _, _| Err(AppError::internal("simulated citation tx failure")),
        )
        .unwrap_err();
        assert!(tx_err.message.contains("citation tx failure"));
        let cur = read(&conn, &root, &v1.id, None).unwrap();
        assert_eq!(cur.version_id, v1.version_id);
        assert_eq!(cur.content, "small v1");
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 1);
        let leftovers: Vec<_> = fs::read_dir(&art_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftovers.is_empty(), "orphan artifact file should be cleaned up on tx rollback");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chart_diff_and_revert_hook_restore_version_metadata() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "ChartDiff").unwrap();
        let root = test_dir("chart-diff");
        let c1 = r#"{"schemaVersion":1,"kind":"line","title":"收入","categories":["Q1","Q2"],"series":[{"name":"收入","values":[10,20]}]}"#;
        let c2 = r#"{"schemaVersion":1,"kind":"bar","title":"收入对比","categories":["Q1","Q2"],"series":[{"name":"收入","values":[10,25]}]}"#;

        let v1 = create(&conn, &root, &conv.id, ArtifactType::Chart, "图 v1", c1, None, "agent", None, None, None, None).unwrap();
        let v2 = update(&conn, &root, &v1.id, &v1.version_id, c2, "agent", None, None, None, None).unwrap();
        let diff = diff_versions(&conn, &root, &conv.id, &v1.id, &v1.version_id, &v2.version_id).unwrap();
        let fields: Vec<&str> = diff.chart_diffs.iter().map(|d| d.field.as_str()).collect();
        assert!(fields.contains(&"kind"));
        assert!(fields.contains(&"title"));
        assert!(fields.contains(&"series"));

        let mut restored_from = String::new();
        let v3 = revert_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v2.version_id,
            &v1.version_id,
            |_tx, _art, from_ver, _to_ver, _content| {
                restored_from = from_ver.to_owned();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(restored_from, v1.version_id);
        assert_eq!(v3.version_number, 3);
        assert_eq!(v3.reverted_from_version_id.as_deref(), Some(v1.version_id.as_str()));
        assert_eq!(v3.content, c1);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 3);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn proposal_lifecycle_citations_and_exports_match_plan_7_3() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "季度经营复盘").unwrap();
        let other_conv = conversation::create(&conn, "隔离会话").unwrap();
        let root = test_dir("plan-7-3");
        let v1_json = include_str!("../../tests/fixtures/artifact/monthly_report.json");

        // 1. Create composition report v1 + bind 2 immutable source snapshots (A1 manual + F1 attachment).
        let v1 = create_with_summary(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Composition,
            "季度经营复盘报告",
            v1_json,
            None,
            "agent",
            Some("创建经营复盘 v1"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let now = now_ms();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, domain, retrieved_at, provider_display_name, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('snap-a1', 'manual', '公开行业简报', 'https://example.org/brief', 'example.org', ?1, 'Exa · 默认', '行业增速 +9%', 'searchSnippet', 1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, asset_name, locator_json, created_at)
             VALUES ('snap-f1', 'tableRow', '季度营收.csv', ?1, '官网直营 48400', 'tableRow', 1, '季度营收.csv', '{\"rowStart\":2,\"rowEnd\":4}', ?1)",
            [now],
        )
        .unwrap();
        for (idx, (sid, label, group)) in [
            ("snap-a1", "A1", "manual"),
            ("snap-f1", "F1", "attachment"),
        ]
        .into_iter()
        .enumerate()
        {
            conn.execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'verified', ?8)",
                params![new_id(), v1.id, v1.version_id, sid, label, group, idx as i64, now],
            )
            .unwrap();
        }

        // 2. Propose modifying ONLY `trend` node from line -> bar.
        let bar_node = r#"{"id":"trend","type":"Chart","spec":{"schemaVersion":1,"kind":"bar","title":"收入趋势","unit":"元","categories":["四月","五月","六月"],"series":[{"name":"收入","values":[70200,78100,86400]}]}}"#;
        let create_input = ArtifactEditProposalCreateInput {
            conversation_id: conv.id.clone(),
            artifact_id: v1.id.clone(),
            base_version_id: v1.version_id.clone(),
            target: ArtifactEditTarget {
                kind: ArtifactTargetKind::CompositionNode,
                node_id: Some("trend".to_owned()),
                start_line: None,
                end_line: None,
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: Some("图表 · 收入趋势 (trend)".to_owned()),
            },
            proposed_fragment: bar_node.to_owned(),
            proposed_title: None,
            change_summary: Some("将趋势图改为柱状图".to_owned()),
            request_id: Some("req-1".to_owned()),
            call_id: Some("call-1".to_owned()),
        };

        // Rejecting a proposal creates ZERO new versions.
        let p_reject = proposal_create(&conn, &root, &create_input).unwrap();
        assert!(proposal_reject(&conn, &other_conv.id, &p_reject.id).is_err());
        let rejected = proposal_reject(&conn, &conv.id, &p_reject.id).unwrap();
        assert_eq!(rejected.status, ArtifactProposalStatus::Rejected);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 1);

        // 3. Create again & apply -> v2 with ONLY `trend` changed + citations copied.
        let p_accept = proposal_create(&conn, &root, &create_input).unwrap();
        let (v2, applied, is_noop) = proposal_apply_with_hook(
            &conn,
            &root,
            &conv.id,
            &p_accept.id,
            |tx, art_id, from_ver, to_ver, _content| {
                copy_version_source_bindings(tx, art_id, from_ver, to_ver)
            },
        )
        .unwrap();
        assert!(!is_noop);
        assert_eq!(applied.status, ArtifactProposalStatus::Applied);
        assert_eq!(applied.result_version_id.as_deref(), Some(v2.version_id.as_str()));
        assert_eq!(v2.version_number, 2);

        let diff_1_2 = diff_versions_contract(&conn, &root, &conv.id, &v1.id, &v1.version_id, &v2.version_id).unwrap();
        let changed_nodes: Vec<_> = diff_1_2
            .nodes
            .iter()
            .filter(|n| n.kind != ArtifactNodeDiffKind::Unchanged)
            .collect();
        assert_eq!(changed_nodes.len(), 1);
        assert_eq!(changed_nodes[0].node_id, "trend");

        let v2_sources = load_version_sources(&conn, &v1.id, &v2.version_id).unwrap();
        assert_eq!(v2_sources.len(), 2);

        // 4. Edit title -> v3, then revert to v2 -> v4 restoring v2 title/content/sources.
        let v3 = update_with_options(
            &conn,
            &root,
            &v1.id,
            &v2.version_id,
            &v2.content,
            Some("季度经营复盘（改名版）"),
            "user",
            Some("修改标题"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v3.version_number, 3);

        // Also ensure stale proposal created against v1 cannot overwrite v3.
        let stale_p = proposal_create(&conn, &root, &ArtifactEditProposalCreateInput {
            base_version_id: v3.version_id.clone(),
            ..create_input.clone()
        })
        .unwrap();
        // Now revert v2 -> v4
        let v4 = revert_with_hook(
            &conn,
            &root,
            &conv.id,
            &v1.id,
            &v3.version_id,
            &v2.version_id,
            |tx, art_id, from_ver, to_ver, _content| {
                copy_version_source_bindings(tx, art_id, from_ver, to_ver)
            },
        )
        .unwrap();
        assert_eq!(v4.version_number, 4);
        assert_eq!(v4.title, "季度经营复盘报告");
        assert_eq!(load_version_sources(&conn, &v1.id, &v4.version_id).unwrap().len(), 2);

        // Trying to apply stale_p (based on v3) against current v4 MUST fail and mark `stale`.
        assert!(proposal_apply_with_hook(
            &conn,
            &root,
            &conv.id,
            &stale_p.id,
            |_, _, _, _, _| Ok(()),
        )
        .is_err());
        assert_eq!(proposal_get(&conn, &conv.id, &stale_p.id).unwrap().status, ArtifactProposalStatus::Stale);
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 4);

        // 5. Export synthetic sample artifacts for verification under target/tmp/sample-exports
        let sample_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join("sample-exports");
        fs::create_dir_all(&sample_dir).unwrap();
        let v1_sources = load_version_sources(&conn, &v1.id, &v1.version_id).unwrap();
        let v4_sources = load_version_sources(&conn, &v1.id, &v4.version_id).unwrap();
        let v1_out = crate::export::export_artifact(
            &v1,
            &crate::export::ExportRequest {
                target_path: sample_dir.join("report-v1.json").to_string_lossy().into_owned(),
                mode: crate::export::ExportMode::Raw,
                allow_overwrite: true,
                include_sources_markdown: true,
                include_sources_json: false,
            },
            None,
            None,
            &v1_sources,
        )
        .unwrap();
        let v4_out = crate::export::export_artifact(
            &v4,
            &crate::export::ExportRequest {
                target_path: sample_dir.join("report-v4.json").to_string_lossy().into_owned(),
                mode: crate::export::ExportMode::Raw,
                allow_overwrite: true,
                include_sources_markdown: true,
                include_sources_json: false,
            },
            None,
            None,
            &v4_sources,
        )
        .unwrap();
        assert!(fs::read_to_string(&v1_out.written_path).unwrap().contains("公开行业简报"));
        assert!(fs::read_to_string(&v4_out.written_path).unwrap().contains("季度营收.csv"));

        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn validation_idempotency_and_update_branch_errors_are_enforced() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Validation").unwrap();
        let root = test_dir("validation");
        let long_title = "t".repeat(257);
        assert!(create(&conn, &root, &conv.id, ArtifactType::Markdown, &long_title, "x", None, "user", None, None, None, None)
            .unwrap_err()
            .message
            .contains("exceeds 256"));
        let long_lang = "l".repeat(65);
        assert!(create(&conn, &root, &conv.id, ArtifactType::Markdown, "T", "x", Some(&long_lang), "user", None, None, None, None)
            .unwrap_err()
            .message
            .contains("exceeds 64"));
        assert!(create_with_summary(&conn, &root, &conv.id, ArtifactType::Markdown, "T", "x", None, "user", Some(&"s".repeat(201)), None, None, None, None)
            .unwrap_err()
            .message
            .contains("change summary exceeds"));
        assert!(create(&conn, &root, &conv.id, ArtifactType::Markdown, "T", "x", None, "robot", None, None, None, None)
            .unwrap_err()
            .message
            .contains("source must be agent or user"));
        assert!(create(&conn, &root, &conv.id, ArtifactType::Markdown, "T", "x", None, "user", None, Some("req"), None, None)
            .unwrap_err()
            .message
            .contains("idempotency metadata is incomplete"));

        let a = create(&conn, &root, &conv.id, ArtifactType::Markdown, "A", "a", None, "user", None, Some("req-1"), Some("call-1"), Some("hash-1"))
            .unwrap();
        let b = create(&conn, &root, &conv.id, ArtifactType::Markdown, "B", "b", None, "user", None, None, None, None)
            .unwrap();
        // Idempotent update against a different artifact fails.
        let err = update(&conn, &root, &b.id, &b.version_id, "b2", "user", None, Some("req-1"), Some("call-1"), Some("hash-1"))
            .unwrap_err();
        assert!(err.message.contains("different artifact"));
        // Idempotent update against the same artifact returns the original version.
        let replay = update(&conn, &root, &a.id, &a.version_id, "changed", "user", None, Some("req-1"), Some("call-1"), Some("hash-1"))
            .unwrap();
        assert_eq!(replay.version_id, a.version_id);
        assert_eq!(replay.content, "a");
        // Incomplete idempotency on update.
        assert!(update(&conn, &root, &b.id, &b.version_id, "b2", "user", None, Some("req-x"), None, None).is_err());

        // Revert metadata with explicit summary None and reverted_from set.
        let reverted_like = update_with_options(
            &conn, &root, &b.id, &b.version_id, "b2", None, "user", None, Some(&a.version_id),
            None, None, None, None,
        )
        .unwrap();
        assert_eq!(reverted_like.change_summary, None);
        assert_eq!(reverted_like.reverted_from_version_id.as_deref(), Some(a.version_id.as_str()));

        // Title + content change summary.
        let both = update_with_options(
            &conn, &root, &b.id, &reverted_like.version_id, "b3", Some("B2"), "user", None,
            None, None, None, None, None,
        )
        .unwrap();
        assert_eq!(both.change_summary.as_deref(), Some("修改标题与内容"));

        // Revert to the current version is rejected.
        assert_eq!(
            revert(&conn, &root, &b.id, &both.version_id, &both.version_id)
                .unwrap_err()
                .message,
            "cannot revert to the current version"
        );

        // Update transaction detects concurrent pointer change via trigger and cleans up.
        conn.execute_batch(
            "CREATE TRIGGER tamper_update AFTER INSERT ON artifact_versions
             BEGIN UPDATE artifacts SET current_version_id = 'tampered' WHERE id = NEW.artifact_id; END;",
        )
        .unwrap();
        let large = "z".repeat(INLINE_LIMIT + 5);
        let err = update_with_options(
            &conn, &root, &b.id, &both.version_id, &large, None, "user", None, None,
            None, None, None, None,
        )
        .unwrap_err();
        assert!(err.message.contains("artifact changed since it was read"));
        conn.execute_batch("DROP TRIGGER tamper_update").unwrap();
        assert_eq!(read(&conn, &root, &b.id, None).unwrap().version_id, both.version_id);
        if root.join("artifacts").exists() {
            assert!(fs::read_dir(root.join("artifacts")).unwrap().next().is_none());
        }

        // Create cleanup when version insert fails inside the transaction.
        conn.execute_batch(
            "CREATE TRIGGER fail_version BEFORE INSERT ON artifact_versions
             BEGIN SELECT RAISE(ABORT, 'version insert blocked'); END;",
        )
        .unwrap();
        assert!(create(&conn, &root, &conv.id, ArtifactType::Code, "LargeFail", &large, Some("rust"), "user", None, None, None, None).is_err());
        conn.execute_batch("DROP TRIGGER fail_version").unwrap();
        if root.join("artifacts").exists() {
            assert!(fs::read_dir(root.join("artifacts")).unwrap().next().is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn idempotency_query_error_and_content_path_edge_cases() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "MissingTable").unwrap();
        conn.execute_batch("DROP TABLE artifact_versions").unwrap();
        assert!(create(
            &conn, std::path::Path::new("unused"), &conv.id, ArtifactType::Markdown, "T", "x", None,
            "user", None, Some("r"), Some("c"), Some("h"),
        )
        .is_err());
    }
    #[test]
    fn apply_patch_and_revert_hooks_cover_stale_and_concurrent_paths() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Hooks").unwrap();
        let root = test_dir("hooks");
        let v1 = create(
            &conn, &root, &conv.id, ArtifactType::Markdown, "Doc", "one", None, "user",
            None, None, None, None,
        )
        .unwrap();
        let large = "y".repeat(INLINE_LIMIT + 7);
        conn.execute_batch(
            "CREATE TRIGGER tamper_patch AFTER INSERT ON artifact_versions
             BEGIN UPDATE artifacts SET current_version_id = 'tampered' WHERE id = NEW.artifact_id; END;",
        )
        .unwrap();
        let err = apply_targeted_patch_with_hook(
            &conn, &root, &conv.id, &v1.id, &v1.version_id,
            &PatchTargetSpec::WholeArtifact, &v1.sha256, &large, None, "user", None, None, None, None, None,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.message.contains("artifact changed concurrently"));
        conn.execute_batch("DROP TRIGGER tamper_patch").unwrap();
        assert_eq!(read(&conn, &root, &v1.id, None).unwrap().version_id, v1.version_id);
        if root.join("artifacts").exists() {
            assert!(fs::read_dir(root.join("artifacts")).unwrap().next().is_none());
        }

        // Invalid proposed title is rejected before writing.
        assert!(apply_targeted_patch_with_hook(
            &conn, &root, &conv.id, &v1.id, &v1.version_id,
            &PatchTargetSpec::WholeArtifact, &v1.sha256, "two", Some("   "), "user", None, None, None, None, None,
            |_, _, _, _, _| Ok(()),
        )
        .is_err());

        // Revert hook concurrent and validation paths.
        let v2 = create(
            &conn, &root, &conv.id, ArtifactType::Code, "Big", &large, Some("rust"), "user",
            None, None, None, None,
        )
        .unwrap();
        let v3 = update(&conn, &root, &v2.id, &v2.version_id, "small", "user", None, None, None, None).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER tamper_revert AFTER INSERT ON artifact_versions
             BEGIN UPDATE artifacts SET current_version_id = 'tampered' WHERE id = NEW.artifact_id; END;",
        )
        .unwrap();
        let err = revert_with_hook(
            &conn, &root, &conv.id, &v2.id, &v3.version_id, &v2.version_id,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap_err();
        assert!(err.message.contains("artifact changed concurrently"));
        conn.execute_batch("DROP TRIGGER tamper_revert").unwrap();
        assert_eq!(read(&conn, &root, &v2.id, None).unwrap().version_id, v3.version_id);

        assert_eq!(
            revert_with_hook(&conn, &root, &conv.id, &v2.id, &v3.version_id, &v3.version_id, |_, _, _, _, _| Ok(()))
                .unwrap_err()
                .message,
            "cannot revert to the current version"
        );
        assert!(revert_with_hook(&conn, &root, &conv.id, &v2.id, &v2.version_id, &v3.version_id, |_, _, _, _, _| Ok(()))
            .unwrap_err()
            .message
            .contains("artifact changed since it was read"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn structural_chart_and_contract_diffs_cover_all_kinds() {
        assert!(compute_composition_diff("{bad", "{}").is_err());
        assert!(compute_composition_diff("{}", "{bad").is_err());
        assert!(compute_composition_diff("{}", "{}").unwrap().is_empty());

        let old = r#"{"root":{"id":"root","type":"Page","children":[
            {"id":"e","type":"Text","text":"same"},
            {"id":"a","type":"Text","text":"A"},
            {"id":"b","type":"Section","children":[
                {"id":"c","type":"Text","text":"C"},
                {"id":"m","type":"Text","text":"M"}
            ]}
        ]}}"#;
        let new = r#"{"root":{"id":"root","type":"Page","children":[
            {"id":"e","type":"Text","text":"same"},
            {"id":"b","type":"Section","children":[
                {"id":"m","type":"Text","text":"M"},
                {"id":"c","type":"Text","text":"C"}
            ]},
            {"id":"d","type":"Text","text":"D"}
        ]}}"#;
        let entries = compute_composition_diff(old, new).unwrap();
        let by_id = |id: &str| entries.iter().find(|e| e.node_id == id).unwrap();
        assert_eq!(by_id("e").status, StructuralDiffKind::Unchanged);
        assert_eq!(by_id("a").status, StructuralDiffKind::Removed);
        assert_eq!(by_id("d").status, StructuralDiffKind::Added);
        assert_eq!(by_id("c").status, StructuralDiffKind::Moved);
        assert_eq!(by_id("b").status, StructuralDiffKind::Modified);
        assert!(by_id("b").changed_fields.contains(&"childrenOrder".to_owned()));
        assert!(by_id("b").before_json.is_some());
        assert_eq!(by_id("root").status, StructuralDiffKind::Modified);
        let removed = by_id("a");
        assert!(removed.before_json.is_some());
        assert!(removed.after_json.is_none());
        let added = by_id("d");
        assert!(added.after_json.is_some());
        assert!(added.before_json.is_none());

        // Same child order and identical values -> unchanged.
        let same = compute_composition_diff(old, old).unwrap();
        assert!(same.iter().all(|e| e.status == StructuralDiffKind::Unchanged));

        assert!(compute_chart_diff("{bad", "{}").is_err());
        assert!(compute_chart_diff("{}", "{bad").is_err());
        assert!(compute_chart_diff("[]", "{}")
            .unwrap_err()
            .message
            .contains("chart JSON root must be an object"));
        let chart_diffs = compute_chart_diff(
            r#"{"a":1,"removed":2}"#,
            r#"{"a":2,"added":3}"#,
        )
        .unwrap();
        let field = |name: &str| chart_diffs.iter().find(|d| d.field == name).unwrap();
        assert_eq!(field("a").before_value, "1");
        assert_eq!(field("a").after_value, "2");
        assert_eq!(field("removed").after_value, "—");
        assert_eq!(field("added").before_value, "—");

        // target_to_patch_spec validation branches.
        let base_target = ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        assert!(matches!(target_to_patch_spec(&base_target).unwrap(), PatchTargetSpec::WholeArtifact));
        let paragraph_missing = ArtifactEditTarget {
            kind: ArtifactTargetKind::MarkdownParagraph,
            ..base_target.clone()
        };
        assert!(target_to_patch_spec(&paragraph_missing)
            .unwrap_err()
            .message
            .contains("requires startLine"));
        let paragraph_single = ArtifactEditTarget {
            kind: ArtifactTargetKind::MarkdownParagraph,
            start_line: Some(3),
            heading_path: vec!["A".into(), "B".into()],
            ..base_target.clone()
        };
        match target_to_patch_spec(&paragraph_single).unwrap() {
            PatchTargetSpec::MarkdownParagraph { start_line, end_line, heading_path, .. } => {
                assert_eq!((start_line, end_line), (3, 3));
                assert_eq!(heading_path.as_deref(), Some("A / B"));
            }
            _ => panic!("expected markdown paragraph"),
        }
        let code_missing = ArtifactEditTarget { kind: ArtifactTargetKind::CodeLines, ..base_target.clone() };
        assert!(target_to_patch_spec(&code_missing)
            .unwrap_err()
            .message
            .contains("requires startLine"));
        let code_single = ArtifactEditTarget {
            kind: ArtifactTargetKind::CodeLines,
            start_line: Some(2),
            ..base_target.clone()
        };
        assert!(matches!(target_to_patch_spec(&code_single).unwrap(), PatchTargetSpec::CodeLines { start_line: 2, end_line: 2 }));
        let node_missing = ArtifactEditTarget { kind: ArtifactTargetKind::CompositionNode, ..base_target.clone() };
        assert!(target_to_patch_spec(&node_missing)
            .unwrap_err()
            .message
            .contains("requires nodeId"));
        let node_blank = ArtifactEditTarget {
            kind: ArtifactTargetKind::CompositionNode,
            node_id: Some("   ".into()),
            ..base_target.clone()
        };
        assert!(target_to_patch_spec(&node_blank).is_err());
        let node_ok = ArtifactEditTarget {
            kind: ArtifactTargetKind::CompositionNode,
            node_id: Some("  trend  ".into()),
            ..base_target
        };
        match target_to_patch_spec(&node_ok).unwrap() {
            PatchTargetSpec::CompositionNode { node_id } => assert_eq!(node_id, "trend"),
            _ => panic!("expected composition node"),
        }

        // Contract diff with composition containing all node kinds.
        let conn = test_conn();
        let conv = conversation::create(&conn, "ContractDiff").unwrap();
        let root = test_dir("contract-diff");
        let composing = |content: &str| {
            create(
                &conn, &root, &conv.id, ArtifactType::Composition, "Composition", content, None,
                "agent", None, None, None, None,
            )
        };
        let v1_json = r#"{"schemaVersion":1,"root":{"id":"root","type":"Page","children":[
            {"id":"e","type":"Text","text":"same"},
            {"id":"a","type":"Text","text":"A"},
            {"id":"b","type":"Section","children":[
                {"id":"c","type":"Text","text":"C"},
                {"id":"m","type":"Text","text":"M"}
            ]}
        ]}}"#;
        let v2_json = r#"{"schemaVersion":1,"root":{"id":"root","type":"Page","children":[
            {"id":"e","type":"Text","text":"same"},
            {"id":"b","type":"Section","children":[
                {"id":"m","type":"Text","text":"M"},
                {"id":"c","type":"Text","text":"C"}
            ]},
            {"id":"d","type":"Text","text":"D"}
        ]}}"#;
        let c1 = composing(v1_json).unwrap();
        let c2 = update(&conn, &root, &c1.id, &c1.version_id, v2_json, "agent", None, None, None, None).unwrap();
        let contract = diff_versions_contract(&conn, &root, &conv.id, &c1.id, &c1.version_id, &c2.version_id).unwrap();
        use crate::contract::ArtifactNodeDiffKind;
        let kinds: Vec<ArtifactNodeDiffKind> = contract.nodes.iter().map(|n| n.kind).collect();
        assert!(kinds.contains(&ArtifactNodeDiffKind::Unchanged));
        assert!(kinds.contains(&ArtifactNodeDiffKind::Added));
        assert!(kinds.contains(&ArtifactNodeDiffKind::Removed));
        assert!(kinds.contains(&ArtifactNodeDiffKind::Modified));
        assert!(diff_versions_contract(&conn, &root, &conv.id, &c1.id, &c1.version_id, &c1.version_id).unwrap().identical);
        let plain = diff_versions(&conn, &root, &conv.id, &c1.id, &c1.version_id, &c2.version_id).unwrap();
        assert_eq!(plain.node_diffs.len(), contract.nodes.len());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn version_sources_and_locator_summary_cover_all_basis_and_shape_variants() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "Sources").unwrap();
        let root = test_dir("sources");
        let doc = create(
            &conn, &root, &conv.id, ArtifactType::Markdown, "Doc", "content", None, "user",
            None, None, None, None,
        )
        .unwrap();
        let now = now_ms();
        let bases = [
            ("snap-link", "linkLeadOnly"),
            ("snap-attach", "attachmentExcerpt"),
            ("snap-row", "tableRow"),
            ("snap-manual", "manualEntry"),
            ("snap-web", "webPageBody"),
        ];
        for (idx, (sid, basis)) in bases.iter().enumerate() {
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, domain, retrieved_at, provider_display_name, snippet, snippet_basis, supports_facts, locator_json, created_at)
                 VALUES (?1, 'manual', ?2, 'https://example.org', 'example.org', ?3, 'Exa', 'snip', ?4, 1, '{\"sheetName\":\"Sheet1\"}', ?3)",
                params![sid, format!("Title {idx}"), now, basis],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'manual', ?6, 'verified', ?7)",
                params![new_id(), doc.id, doc.version_id, sid, format!("L{idx}"), idx as i64, now],
            )
            .unwrap();
        }
        let entries = load_version_sources(&conn, &doc.id, &doc.version_id).unwrap();
        assert_eq!(entries.len(), 5);
        let basis_for = |label: &str| entries.iter().find(|e| e.local_label == label).unwrap().snippet_basis.as_str();
        assert_eq!(basis_for("L0"), "仅链接线索（无摘要，不作事实支撑）");
        assert_eq!(basis_for("L1"), "本地附件摘录");
        assert_eq!(basis_for("L2"), "表格行摘录");
        assert_eq!(basis_for("L3"), "手动引用");
        assert_eq!(basis_for("L4"), "webPageBody");
        assert_eq!(entries[0].locator_summary.as_deref(), Some("工作表 Sheet1"));

        // Corrupted row conversion surfaces errors in load and copy helpers.
        conn.execute("UPDATE artifact_version_sources SET local_label = X'FF' WHERE local_label = 'L4'", []).unwrap();
        assert!(load_version_sources(&conn, &doc.id, &doc.version_id).is_err());
        assert!(copy_version_source_bindings(&conn, &doc.id, &doc.version_id, "new-version").is_err());

        assert_eq!(
            format_locator_summary(r#"{"sheetName":"Sheet1"}"#).as_deref(),
            Some("工作表 Sheet1")
        );
        assert_eq!(format_locator_summary(r#"{"pageStart":3,"pageEnd":3}"#).as_deref(), Some("第 3 页"));
        assert_eq!(format_locator_summary(r#"{"pageStart":3,"pageEnd":5}"#).as_deref(), Some("第 3–5 页"));
        assert_eq!(format_locator_summary(r#"{"page":7}"#).as_deref(), Some("第 7 页"));
        assert_eq!(format_locator_summary(r#"{"rowStart":2,"rowEnd":2}"#).as_deref(), Some("第 2 行"));
        assert_eq!(format_locator_summary(r#"{"rowStart":2,"rowEnd":4}"#).as_deref(), Some("第 2–4 行"));
        assert_eq!(format_locator_summary(r#"{"lineStart":5}"#).as_deref(), Some("第 5 行"));
        assert_eq!(format_locator_summary(r#"{"lineStart":5,"lineEnd":5}"#).as_deref(), Some("第 5 行"));
        assert_eq!(format_locator_summary(r#"{"lineStart":5,"lineEnd":8}"#).as_deref(), Some("第 5–8 行"));
        assert_eq!(
            format_locator_summary(r#"{"sheetName":"S","pageStart":1,"pageEnd":2,"rowStart":3,"rowEnd":4}"#).as_deref(),
            Some("工作表 S · 第 1–2 页 · 第 3–4 行")
        );
        assert_eq!(format_locator_summary("{}"), None);
        assert_eq!(format_locator_summary("[]"), None);
        assert_eq!(format_locator_summary("not-json"), None);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn store_content_failures_clean_temp_files() {
        let root = test_dir("store-errors");
        let big = "x".repeat(INLINE_LIMIT + 10);
        // Subdirectory in version id makes the temp path parent missing.
        assert_eq!(
            store_content_with_hook(&root, "bad/sub", &big, || Ok(()))
                .err()
                .unwrap()
                .message,
            "artifact temporary file could not be created"
        );
        fs::create_dir_all(root.join("artifacts")).unwrap();
        // Existing directory at final path makes rename fail and cleans temp.
        let vid = "existing-dir";
        fs::create_dir_all(root.join("artifacts").join(format!("{vid}.txt"))).unwrap();
        assert_eq!(
            store_content_with_hook(&root, vid, &big, || Ok(()))
                .err()
                .unwrap()
                .message,
            "artifact content could not be atomically committed"
        );
        let leftovers: Vec<_> = fs::read_dir(root.join("artifacts"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod a02 {
    use super::*;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn regression_version_change_summary_and_sha256_preserved() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-a02-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "版本测试").unwrap();
        let v1 = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "初稿", "第一段\n\n第二段", None, "user", None, None, None, None).unwrap();
        let v2 = update_with_options(
            &conn, &dir, &v1.id, &v1.version_id, "第一段修订\n\n第二段修订", None, "user",
            Some("改两段"), None, None, None, None, None,
        ).unwrap();
        assert_eq!(v2.change_summary.as_deref(), Some("改两段"));
        assert_ne!(v1.sha256, v2.sha256);
        let d = diff_versions_contract(&conn, &dir, &conv.id, &v1.id, &v1.version_id, &v2.version_id).unwrap();
        assert!(!d.identical);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_version_label_milestone_columns_and_structured_diff_summary() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(artifact_versions)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "label") && cols.iter().any(|c| c == "milestone"),
            "RA02 gap: artifact_versions 缺少 label / milestone 列以支持命名版本与标星不改哈希，实际列为 {cols:?}"
        );
        // 行为核验：命名 v2 并标星、改两段摘要列两处、撤星不改源码哈希
        let dir = std::env::temp_dir().join(format!("mc-a02-beh-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "版本元数据行为").unwrap();
        let v1 = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "稿件", "甲段原文\n\n未改中间段\n\n乙段原文", None, "user", None, None, None, None).unwrap();
        let v2 = update_with_options(
            &conn, &dir, &v1.id, &v1.version_id, "甲段修订\n\n未改中间段\n\n乙段修订", None, "user",
            Some("改两段"), None, None, None, None, None,
        ).unwrap();
        let tagged = set_version_meta(&conn, &conv.id, &v1.id, &v2.version_id, Some(Some("发布候选 v2")), Some(true)).unwrap();
        assert_eq!(tagged.label.as_deref(), Some("发布候选 v2"));
        assert!(tagged.milestone);
        assert_eq!(tagged.sha256, v2.sha256);
        let unstarred = set_version_meta(&conn, &conv.id, &v1.id, &v2.version_id, None, Some(false)).unwrap();
        assert!(!unstarred.milestone);
        assert_eq!(unstarred.sha256, v2.sha256);
        let diff = diff_versions_contract(&conn, &dir, &conv.id, &v1.id, &v1.version_id, &v2.version_id).unwrap();
        assert!(diff.summary_items.len() >= 2, "改两段应产出至少 2 条摘要，实际 {:?}", diff.summary_items);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod a03 {
    use super::*;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn regression_revert_creates_new_version_keeping_history_readable() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-a03-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "分支回归").unwrap();
        let v1 = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "方案", "v1 内容", None, "user", None, None, None, None).unwrap();
        let v2 = update(&conn, &dir, &v1.id, &v1.version_id, "v2 内容", "user", None, None, None, None).unwrap();
        let v3 = revert(&conn, &dir, &v1.id, &v2.version_id, &v1.version_id).unwrap();
        assert_eq!(v3.reverted_from_version_id.as_deref(), Some(v1.version_id.as_str()));
        assert_eq!(history(&conn, &v1.id).unwrap().len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_branch_from_historical_version_and_branch_id_storage() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-a03-gap-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "分支缺口").unwrap();
        let v1 = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "方案", "v1", None, "user", None, None, None, None).unwrap();
        let v2 = update(&conn, &dir, &v1.id, &v1.version_id, "v2", "user", None, None, None, None).unwrap();
        let _v3 = update(&conn, &dir, &v1.id, &v2.version_id, "v3", "user", None, None, None, None).unwrap();
        // 从历史版本 v2 派生分支：当前 update 直接报过期冲突且表内无 branch_id
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(artifact_versions)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(
            cols.iter().any(|c| c == "branch_id"),
            "RA03 gap: artifact_versions 缺少 branch_id 列且不支持从非当前历史版本 v2 派生多方案分支，实际列为 {cols:?}"
        );
        // 行为核验：从历史 v2 派生两案与 v3 同看、切基准刷新差异、恢复另建版本三案均可读
        let dir2 = std::env::temp_dir().join(format!("mc-a03-beh-{}", new_id()));
        fs::create_dir_all(&dir2).unwrap();
        let conv2 = conversation::create(&conn, "多方案分支行为").unwrap();
        let b1 = create(&conn, &dir2, &conv2.id, ArtifactType::Markdown, "方案", "v1", None, "user", None, None, None, None).unwrap();
        let b2 = update(&conn, &dir2, &b1.id, &b1.version_id, "v2 公共基线", "user", None, None, None, None).unwrap();
        let b3 = update(&conn, &dir2, &b1.id, &b2.version_id, "v3 主线方案", "user", None, None, None, None).unwrap();
        let opt_a = create_branch(&conn, &dir2, &conv2.id, &b1.id, &b2.version_id, Some("方案A"), "v2 派生方案A", None, "user").unwrap();
        let opt_b = create_branch(&conn, &dir2, &conv2.id, &b1.id, &b2.version_id, Some("方案B"), "v2 派生方案B", None, "user").unwrap();
        assert_eq!(opt_a.parent_version_id.as_deref(), Some(b2.version_id.as_str()));
        assert_eq!(opt_b.parent_version_id.as_deref(), Some(b2.version_id.as_str()));
        let multi = compare_multi(&conn, &dir2, &conv2.id, &b1.id, &b2.version_id, &[b3.version_id.clone(), opt_a.version_id.clone(), opt_b.version_id.clone()]).unwrap();
        assert_eq!(multi.diffs.len(), 3);
        let switched = compare_multi(&conn, &dir2, &conv2.id, &b1.id, &b3.version_id, &[opt_a.version_id.clone(), opt_b.version_id.clone()]).unwrap();
        assert_eq!(switched.base_version_id, b3.version_id);
        let _ = fs::remove_dir_all(&dir2);
    }
}

#[cfg(test)]
mod b01 {
    use super::*;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn regression_list_multiple_artifacts_per_conversation() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-b01-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "多作品标签").unwrap();
        let a = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "甲", "A", None, "user", None, None, None, None).unwrap();
        let b = create(&conn, &dir, &conv.id, ArtifactType::Markdown, "乙", "B", None, "user", None, None, None, None).unwrap();
        let items = list(&conn, &conv.id).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|x| x.id == a.id) && items.iter().any(|x| x.id == b.id));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gap_artifact_tabs_layout_persistence_table() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='artifact_tab_layouts')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB01 gap: 缺少 artifact_tab_layouts 表持久化每个会话的 tabIds/pinned/split/activeId 顺序与并排状态"
        );
    }
}

#[cfg(test)]
mod f02 {
    use crate::repo::test_conn;

    #[test]
    fn gap_artifact_dependencies_graph_table_for_impact_and_cycle_detection() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='artifact_dependencies')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RF02 gap: 缺少 artifact_dependencies 依赖图持久化表以支持菱形去重、环路拒绝与选择性按需更新"
        );
    }
}

#[cfg(test)]
mod q02r2_05_branch_tests {
    use super::*;
    use crate::repo::conversation;
    use crate::repo::test_conn;

    fn temp_branch_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("q02r2-05-{name}-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn q02r2_05_a03_branch_validates_typed_content_preserves_source_and_cleans_files_on_failure() {
        let conn = test_conn();
        let dir = temp_branch_dir("branch");
        let conv = conversation::create(&conn, "Branch").unwrap();
        let composition = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"id":"n1","type":"Text","text":"Hello"}]}}"#;
        let doc = create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Composition,
            "Deck",
            composition,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        // Invalid composition content must be rejected before writing a version or file.
        let err = create_branch(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            Some("bad-branch"),
            r#"{"not":"a composition"}"#,
            None,
            "user",
        );
        assert!(err.is_err());
        assert_eq!(history(&conn, &doc.id).unwrap().len(), 1);
        let files_after_fail: Vec<_> = fs::read_dir(dir.join("artifacts"))
            .map(|rd| rd.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(files_after_fail.is_empty(), "invalid branch must not leave stored files");

        // Valid branch preserves caller-provided content exactly (no timestamp overwrite).
        let branch_content = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"id":"n1","type":"Text","text":"Branch A"}]}}"#;
        let branched = create_branch(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            Some("方案A"),
            branch_content,
            Some("Deck A"),
            "user",
        )
        .unwrap();
        assert_eq!(branched.content, branch_content);
        assert_ne!(branched.version_id, doc.version_id);
        assert_eq!(branched.title, "Deck A");
        assert_eq!(history(&conn, &doc.id).unwrap().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod coverage_artifact_tests {
    use super::*;
    use crate::contract::{
        ArtifactEditTarget, ArtifactEditProposalCreateInput, ArtifactTargetKind, ErrorKind,
    };
    use crate::repo::{conversation, test_conn};
    use std::cell::Cell;

    thread_local! {
        static ART_PROGRESS_COUNT: Cell<u32> = const { Cell::new(0) };
        static ART_PROGRESS_LIMIT: Cell<u32> = const { Cell::new(u32::MAX) };
    }

    unsafe extern "C" fn art_progress_cb(_: *mut std::ffi::c_void) -> std::os::raw::c_int {
        let count = ART_PROGRESS_COUNT.with(|c| {
            let next = c.get().saturating_add(1);
            c.set(next);
            next
        });
        if count >= ART_PROGRESS_LIMIT.with(|l| l.get()) { 1 } else { 0 }
    }

    fn with_progress_limit<T>(
        conn: &Connection,
        limit: u32,
        f: impl FnOnce() -> T,
    ) -> T {
        ART_PROGRESS_COUNT.with(|c| c.set(0));
        ART_PROGRESS_LIMIT.with(|l| l.set(limit));
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                conn.handle(),
                1,
                Some(art_progress_cb),
                std::ptr::null_mut(),
            );
        }
        let out = f();
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                conn.handle(),
                0,
                None,
                std::ptr::null_mut(),
            );
        }
        out
    }

    fn cov_dir(name: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("mc-artifact-cov-{name}-{}", new_id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn summary_history_scoped_and_storage_errors_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "cov-storage").unwrap();
        let root = cov_dir("storage");
        let doc = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Markdown,
            "doc",
            "one",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // summary_from_row type parse error.
        conn.execute_batch("PRAGMA ignore_check_constraints=ON;").unwrap();
        conn.execute(
            "UPDATE artifacts SET type = 'bogus' WHERE id = ?1",
            [&doc.id],
        )
        .unwrap();
        assert!(list(&conn, &conv.id).is_err());
        conn.execute(
            "UPDATE artifacts SET type = 'markdown' WHERE id = ?1",
            [&doc.id],
        )
        .unwrap();
        conn.execute_batch("PRAGMA ignore_check_constraints=OFF;").unwrap();

        // history_scoped success and missing artifact error path.
        assert_eq!(history_scoped(&conn, &conv.id, &doc.id).unwrap().len(), 1);
        assert_eq!(
            history_scoped(&conn, &conv.id, "missing-artifact")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // resolve succeeds but fs::read fails on a directory target.
        let doc2 = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Markdown,
            "dir",
            "abc",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        fs::create_dir_all(root.join("artifacts")).unwrap();
        fs::create_dir_all(root.join("artifacts/readdir.txt")).unwrap();
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = 'artifacts/readdir.txt', sha256 = ?1 WHERE id = ?2",
            params![hash_bytes(b"abc"), doc2.version_id],
        )
        .unwrap();
        let err = read(&conn, &root, &doc2.id, None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("could not be read"));

        // Invalid storage metadata (both inline content and file path).
        conn.execute(
            "UPDATE artifact_versions SET content = 'abc', file_path = 'artifacts/readdir.txt' WHERE id = ?1",
            [&doc2.version_id],
        )
        .unwrap();
        assert!(read(&conn, &root, &doc2.id, None).is_err());

        // Invalid UTF-8 file content.
        fs::write(root.join("artifacts/badutf.txt"), [0xffu8, 0xfe]).unwrap();
        conn.execute(
            "UPDATE artifact_versions SET content = NULL, file_path = 'artifacts/badutf.txt', sha256 = ?1 WHERE id = ?2",
            params![hash_bytes(&[0xffu8, 0xfe]), doc2.version_id],
        )
        .unwrap();
        let err = read(&conn, &root, &doc2.id, None).unwrap_err();
        assert!(err.message.contains("not valid UTF-8"));

        // history row decode error during collect.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "cov-history").unwrap();
        let root2 = cov_dir("history");
        let doc3 = create(
            &conn2,
            &root2,
            &conv2.id,
            ArtifactType::Markdown,
            "hist",
            "x",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn2
            .execute(
                "UPDATE artifact_versions SET sha256 = X'ff' WHERE id = ?1",
                [&doc3.version_id],
            )
            .unwrap();
        assert!(history(&conn2, &doc3.id).is_err());

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(root2).unwrap();
    }

    #[test]
    fn version_meta_branch_and_compare_error_paths_are_covered() {
        // Artifacts table missing -> owner lookup failure.
        let conn = test_conn();
        conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE artifacts;")
            .unwrap();
        assert!(set_version_meta(&conn, "c", "a", "v", None, Some(true)).is_err());

        // artifact_versions table missing -> version lookup failure.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "cov-meta2").unwrap();
        let root2 = cov_dir("meta2");
        let doc2 = create(
            &conn2,
            &root2,
            &conv2.id,
            ArtifactType::Markdown,
            "meta",
            "x",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn2
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE artifact_versions;")
            .unwrap();
        assert!(set_version_meta(
            &conn2,
            &conv2.id,
            &doc2.id,
            &doc2.version_id,
            None,
            Some(true)
        )
        .is_err());

        // Label length limit.
        let conn3 = test_conn();
        let conv3 = conversation::create(&conn3, "cov-meta3").unwrap();
        let root3 = cov_dir("meta3");
        let doc3 = create(
            &conn3,
            &root3,
            &conv3.id,
            ArtifactType::Markdown,
            "meta",
            "x",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let long_label = "标".repeat(121);
        let err = set_version_meta(
            &conn3,
            &conv3.id,
            &doc3.id,
            &doc3.version_id,
            Some(Some(&long_label)),
            None,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Update trigger deletes the row -> history().find() returns None.
        let conn4 = test_conn();
        let conv4 = conversation::create(&conn4, "cov-meta4").unwrap();
        let root4 = cov_dir("meta4");
        let doc4 = create(
            &conn4,
            &root4,
            &conv4.id,
            ArtifactType::Markdown,
            "meta",
            "x",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn4
            .execute_batch(&format!(
                "CREATE TRIGGER hide_version AFTER UPDATE ON artifact_versions
                 WHEN NEW.id = '{}'
                 BEGIN DELETE FROM artifact_versions WHERE id = NEW.id; END;",
                doc4.version_id
            ))
            .unwrap();
        assert_eq!(
            set_version_meta(
                &conn4,
                &conv4.id,
                &doc4.id,
                &doc4.version_id,
                None,
                Some(true)
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // create_branch: overlong title validation failure.
        let conn5 = test_conn();
        let conv5 = conversation::create(&conn5, "cov-branch5").unwrap();
        let root5 = cov_dir("branch5");
        let doc5 = create(
            &conn5,
            &root5,
            &conv5.id,
            ArtifactType::Markdown,
            "branch",
            "v1",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let long_title = "a".repeat(257);
        assert!(create_branch(
            &conn5,
            &root5,
            &conv5.id,
            &doc5.id,
            &doc5.version_id,
            Some("branch"),
            "v2",
            Some(&long_title),
            "user",
        )
        .is_err());

        // create_branch: write transaction error triggers stored-content cleanup.
        let conn6 = test_conn();
        let conv6 = conversation::create(&conn6, "cov-branch6").unwrap();
        let root6 = cov_dir("branch6");
        let doc6 = create(
            &conn6,
            &root6,
            &conv6.id,
            ArtifactType::Markdown,
            "branch6",
            "v1",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn6
            .execute_batch(
                "CREATE TRIGGER abort_branch_insert BEFORE INSERT ON artifact_versions
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(create_branch(
            &conn6,
            &root6,
            &conv6.id,
            &doc6.id,
            &doc6.version_id,
            None,
            "v2 branch",
            None,
            "user",
        )
        .is_err());

        // compare_multi rejects more than 8 comparison targets.
        let nine = vec![doc6.version_id.clone(); 9];
        assert!(compare_multi(
            &conn6,
            &root6,
            &conv6.id,
            &doc6.id,
            &doc6.version_id,
            &nine
        )
        .is_err());

        for root in [root2, root3, root4, root5, root6] {
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn remove_files_custom_validation_and_path_helpers_are_covered() {
        // remove_files error path for non-file directory target.
        let dir = cov_dir("remove-dir");
        let sub = dir.join("subdir");
        fs::create_dir_all(&sub).unwrap();
        let err = remove_files(&[sub]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(remove_files(&[dir.join("missing.txt")]).is_ok());
        fs::remove_dir_all(&dir).unwrap();

        // Custom artifact typed content size and JSON validation errors.
        let custom: ArtifactType = "custom:board".parse().unwrap();
        let oversized = "x".repeat(crate::artifact_spec::MAX_ARTIFACT_SPEC_BYTES + 1);
        assert!(validate_typed_content(custom, &oversized).is_err());
        assert!(validate_typed_content(custom, "not-json").is_err());
        assert!(validate_typed_content(custom, "[]").is_err());
        assert!(validate_typed_content(custom, r#"{"ok":true}"#).is_ok());

        // line_spans empty and trailing-CR edge cases.
        let empty = line_spans("");
        assert_eq!(empty.len(), 1);
        assert_eq!((empty[0].start, empty[0].content_end), (0, 0));
        let cr = line_spans("abc\r");
        assert_eq!(cr[0].content_end, 3);

        let root = cov_dir("paths");
        let root_canon = fs::canonicalize(&root).unwrap();

        // resolve_cleanup_path invalid component forms.
        assert!(resolve_cleanup_path(&root, "artifacts/..").is_err());
        assert!(resolve_cleanup_path(&root, "other/file.txt").is_err());
        assert!(resolve_cleanup_path(&root, "artifacts/a/b.txt").is_err());
        assert!(resolve_cleanup_path(&root.join("missing-root"), "artifacts/a.txt").is_err());

        // Missing artifacts directory is accepted and joined directly.
        let ok_path = resolve_cleanup_path(&root, "artifacts/a.txt").unwrap();
        assert_eq!(ok_path, root_canon.join("artifacts/a.txt"));

        // resolve_content_path invalid relative forms and missing root.
        assert!(resolve_content_path(&root, "/abs/path.txt").is_err());
        assert!(resolve_content_path(&root, "../escape.txt").is_err());
        assert!(resolve_content_path(&root, "artifacts/a/b.txt").is_err());
        assert!(resolve_content_path(&root, "other/a.txt").is_err());
        assert!(resolve_content_path(&root.join("missing-root"), "artifacts/a.txt").is_err());

        #[cfg(unix)]
        {
            // Non-directory data_dir parent yields a non-NotFound metadata error (ENOTDIR on Unix).
            let file_root = cov_dir("paths-file-parent").join("rootfile");
            fs::write(&file_root, b"x").unwrap();
            assert!(resolve_cleanup_path(&file_root, "artifacts/a.txt").is_err());
            if let Some(parent) = file_root.parent() {
                let _ = fs::remove_dir_all(parent);
            }

            // Broken artifacts symlink -> canonicalize failure.
            let root_broken = cov_dir("paths-broken");
            std::os::unix::fs::symlink(
                root_broken.join("missing-target"),
                root_broken.join("artifacts"),
            )
            .unwrap();
            assert!(resolve_cleanup_path(&root_broken, "artifacts/a.txt").is_err());

            // Artifacts symlink escapes the data root.
            let root_escape = cov_dir("paths-escape-root");
            let outside_escape = cov_dir("paths-escape-outside");
            std::os::unix::fs::symlink(&outside_escape, root_escape.join("artifacts")).unwrap();
            let err = resolve_cleanup_path(&root_escape, "artifacts/a.txt").unwrap_err();
            assert!(err.message.contains("escapes private storage"));

            // resolve_content_path symlink escape.
            let root_write = cov_dir("content-escape-root");
            let outside_write = cov_dir("content-escape-outside");
            fs::write(outside_write.join("secret.txt"), b"secret").unwrap();
            std::os::unix::fs::symlink(&outside_write, root_write.join("artifacts")).unwrap();
            let err = resolve_content_path(&root_write, "artifacts/secret.txt").unwrap_err();
            assert!(err.message.contains("escapes private storage"));

            for p in [
                root_broken,
                root_escape,
                outside_escape,
                root_write,
                outside_write,
            ] {
                let _ = fs::remove_dir_all(p);
            }
        }

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn locate_patch_composition_and_structural_edges_are_covered() {
        // Fence/heading/paragraph block counting.
        let md = "# Title\npara a\npara b\n## Section\n```rust\ncode 1\ncode 2\n```\n~~~\ntilde\n~~~\npara target";
        assert_eq!(count_identical_preceding_blocks(md, 12, "para target"), 0);
        assert_eq!(
            count_identical_preceding_blocks(
                "# Title\npara a\npara b\n## Section\n```rust\ncode 1\ncode 2\n```\n~~~\ntilde\n~~~\npara target\npara target",
                12,
                "para target"
            ),
            0
        );

        // WholeArtifact hash mismatch.
        assert!(locate_target(
            ArtifactType::Markdown,
            "abc",
            &PatchTargetSpec::WholeArtifact,
            Some("wrong-hash")
        )
        .is_err());

        // Markdown CRLF slice preserves CRLF line ending.
        let crlf_target = PatchTargetSpec::MarkdownParagraph {
            start_line: 1,
            end_line: 2,
            occurrence_index: None,
            heading_path: None,
        };
        let located = locate_target(
            ArtifactType::Markdown,
            "line1\r\nline2\r\n",
            &crlf_target,
            None,
        )
        .unwrap();
        assert_eq!(located.line_ending, "\r\n");

        // CompositionNode rejected on non-composition artifact.
        assert!(locate_target(
            ArtifactType::Markdown,
            "text",
            &PatchTargetSpec::CompositionNode {
                node_id: "n".to_owned()
            },
            None
        )
        .is_err());

        // Invalid composition JSON.
        assert!(locate_target(
            ArtifactType::Composition,
            "{bad",
            &PatchTargetSpec::CompositionNode {
                node_id: "n".to_owned()
            },
            None
        )
        .is_err());

        // Node not found, hash mismatch, and duplicate ids.
        let no_root = r#"{"schemaVersion":1,"root":{"id":"r","type":"Page","children":[]}}"#;
        assert_eq!(
            locate_target(
                ArtifactType::Composition,
                no_root,
                &PatchTargetSpec::CompositionNode {
                    node_id: "missing".to_owned()
                },
                None
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        let node_json = r#"{"root":{"id":"r","type":"Page","children":[{"id":"n","type":"Text","text":"a"},42]}}"#;
        assert!(locate_target(
            ArtifactType::Composition,
            node_json,
            &PatchTargetSpec::CompositionNode {
                node_id: "n".to_owned()
            },
            Some("wrong-hash")
        )
        .is_err());
        let located_node = locate_target(
            ArtifactType::Composition,
            node_json,
            &PatchTargetSpec::CompositionNode {
                node_id: "n".to_owned()
            },
            None,
        )
        .unwrap();
        let duplicate = r#"{"root":{"id":"dup","type":"Text","children":[{"id":"dup","type":"Text"}]}}"#;
        assert_eq!(
            locate_target(
                ArtifactType::Composition,
                duplicate,
                &PatchTargetSpec::CompositionNode {
                    node_id: "dup".to_owned()
                },
                None
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        // Incompatible target kind for composition artifact.
        assert!(locate_target(
            ArtifactType::Composition,
            "{}",
            &PatchTargetSpec::MarkdownParagraph {
                start_line: 1,
                end_line: 1,
                occurrence_index: None,
                heading_path: None,
            },
            None
        )
        .is_err());

        // Empty root JSON covers find_json_node without root.
        assert!(find_json_node(&serde_json::json!({}), "n").is_empty());
        let mut scalar = serde_json::json!("scalar");
        assert!(!replace_json_node(
            &mut scalar,
            "n",
            serde_json::json!({"id": "n"})
        ));

        // Invalid proposed node JSON.
        let target = PatchTargetSpec::CompositionNode {
            node_id: "n".to_owned(),
        };
        assert!(compute_targeted_patch(
            ArtifactType::Composition,
            node_json,
            &target,
            &located_node.original_hash,
            "not-json"
        )
        .is_err());
    }

    #[test]
    fn update_cleanup_and_progress_query_errors_are_covered() {
        // update_with_options_in_tx current-version SELECT error path.
        let conn = test_conn();
        let conv = conversation::create(&conn, "cov-update").unwrap();
        let root = cov_dir("update");
        let doc = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Markdown,
            "doc",
            "one",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER stop_update_insert BEFORE INSERT ON artifact_versions
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        for limit in 1..=4000u32 {
            let _ = with_progress_limit(&conn, limit, || {
                update_with_options(
                    &conn,
                    &root,
                    &doc.id,
                    &doc.version_id,
                    "two",
                    None,
                    "user",
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
            });
            if !conn.is_autocommit() {
                let _ = conn.execute_batch("ROLLBACK");
            }
        }
        assert_eq!(read(&conn, &root, &doc.id, None).unwrap().version_id, doc.version_id);

        // apply_targeted_patch_with_hook query error path.
        let target = PatchTargetSpec::WholeArtifact;
        for limit in 1..=4000u32 {
            let _ = with_progress_limit(&conn, limit, || {
                apply_targeted_patch_with_hook(
                    &conn,
                    &root,
                    &conv.id,
                    &doc.id,
                    &doc.version_id,
                    &target,
                    &doc.sha256,
                    "two",
                    None,
                    "user",
                    None,
                    None,
                    None,
                    None,
                    None,
                    |_, _, _, _, _| Ok(()),
                )
            });
            if !conn.is_autocommit() {
                let _ = conn.execute_batch("ROLLBACK");
            }
        }
        assert_eq!(read(&conn, &root, &doc.id, None).unwrap().version_id, doc.version_id);

        // revert_with_hook query error path.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "cov-revert").unwrap();
        let root2 = cov_dir("revert");
        let v1 = create(
            &conn2,
            &root2,
            &conv2.id,
            ArtifactType::Markdown,
            "doc",
            "one",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let v2 = update(
            &conn2,
            &root2,
            &v1.id,
            &v1.version_id,
            "two",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn2
            .execute_batch(
                "CREATE TRIGGER stop_revert_insert BEFORE INSERT ON artifact_versions
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        for limit in 1..=4000u32 {
            let _ = with_progress_limit(&conn2, limit, || {
                revert_with_hook(
                    &conn2,
                    &root2,
                    &conv2.id,
                    &v1.id,
                    &v2.version_id,
                    &v1.version_id,
                    |_, _, _, _, _| Ok(()),
                )
            });
            if !conn2.is_autocommit() {
                let _ = conn2.execute_batch("ROLLBACK");
            }
        }
        assert_eq!(
            read(&conn2, &root2, &v1.id, None).unwrap().version_id,
            v2.version_id
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(root2).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn store_content_sync_failure_cleans_temporary_file() {
        use std::os::unix::io::AsRawFd;
        unsafe extern "C" {
            fn dup2(oldfd: std::os::raw::c_int, newfd: std::os::raw::c_int) -> std::os::raw::c_int;
        }
        let root = cov_dir("sync-fail");
        let vid = new_id();
        let temp_path = root.join("artifacts").join(format!(".{vid}.tmp"));
        let final_path = root.join("artifacts").join(format!("{vid}.txt"));
        let big = "x".repeat(INLINE_LIMIT + 1);
        let err = store_content_with_hook(&root, &vid, &big, || {
            let dev_null = OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/null")
                .unwrap();
            for entry in fs::read_dir("/proc/self/fd").unwrap() {
                let entry = entry.unwrap();
                if let Ok(target) = fs::read_link(entry.path()) {
                    if target == temp_path {
                        if let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() {
                            // Replace the open temp FD with /dev/null so fsync fails with EINVAL.
                            unsafe {
                                dup2(dev_null.as_raw_fd(), fd);
                            }
                        }
                    }
                }
            }
            Ok(())
        })
        .err()
        .unwrap();
        assert!(err.message.contains("could not be synced"));
        assert!(!temp_path.exists());
        assert!(!final_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    fn proposal_input(
        conv: &crate::contract::Conversation,
        doc: &ArtifactDocument,
        proposed: &str,
    ) -> ArtifactEditProposalCreateInput {
        ArtifactEditProposalCreateInput {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            base_version_id: doc.version_id.clone(),
            target: ArtifactEditTarget {
                kind: ArtifactTargetKind::WholeDocument,
                node_id: None,
                start_line: None,
                end_line: None,
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: None,
            },
            proposed_fragment: proposed.to_owned(),
            proposed_title: None,
            change_summary: Some("更新内容".to_owned()),
            request_id: None,
            call_id: None,
        }
    }

    #[test]
    fn proposal_error_and_concurrent_resolution_paths_are_covered() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "cov-proposals").unwrap();
        let root = cov_dir("proposals");
        let doc = create(
            &conn,
            &root,
            &conv.id,
            ArtifactType::Markdown,
            "doc",
            "one",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Stale base version on create.
        let mut stale = proposal_input(&conv, &doc, "two");
        stale.base_version_id = "stale-version".to_owned();
        let err = proposal_create(&conn, &root, &stale).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Rejecting a non-pending proposal fails.
        let p_reject = proposal_create(&conn, &root, &proposal_input(&conv, &doc, "two")).unwrap();
        proposal_reject(&conn, &conv.id, &p_reject.id).unwrap();
        let err = proposal_reject(&conn, &conv.id, &p_reject.id).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Corrupt target_json produces conversion error in proposal_from_row.
        let p_bad_target =
            proposal_create(&conn, &root, &proposal_input(&conv, &doc, "three")).unwrap();
        conn.execute(
            "UPDATE artifact_edit_proposals SET target_json = '{bad' WHERE id = ?1",
            [&p_bad_target.id],
        )
        .unwrap();
        assert!(proposal_get(&conn, &conv.id, &p_bad_target.id).is_err());

        // proposal_list collect errors for both filtered and unfiltered branches.
        assert!(proposal_list(&conn, &conv.id, Some(&doc.id)).is_err());
        assert!(proposal_list(&conn, &conv.id, None).is_err());

        // Corrupt status string produces conversion error in proposal_from_row.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "cov-proposals2").unwrap();
        let root2 = cov_dir("proposals2");
        let doc2 = create(
            &conn2,
            &root2,
            &conv2.id,
            ArtifactType::Markdown,
            "doc2",
            "one",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let p_bad_status =
            proposal_create(&conn2, &root2, &proposal_input(&conv2, &doc2, "two")).unwrap();
        conn2
            .execute_batch("PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        conn2
            .execute(
                "UPDATE artifact_edit_proposals SET status = 'bogus' WHERE id = ?1",
                [&p_bad_status.id],
            )
            .unwrap();
        assert!(proposal_get(&conn2, &conv2.id, &p_bad_status.id).is_err());
        conn2
            .execute_batch("PRAGMA ignore_check_constraints=OFF;")
            .unwrap();

        // Proposal resolved concurrently inside the apply hook hits the update guard error.
        let pending = proposal_create(&conn2, &root2, &proposal_input(&conv2, &doc2, "new body")).unwrap();
        let proposal_id = pending.id.clone();
        let err = proposal_apply_with_hook(
            &conn2,
            &root2,
            &conv2.id,
            &pending.id,
            move |tx: &Connection, _: &str, _: &str, _: &str, _: &str| {
                tx.execute(
                    "UPDATE artifact_edit_proposals SET status = 'rejected' WHERE id = ?1",
                    [&proposal_id],
                )?;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(err.message.contains("proposal was resolved concurrently"));

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(root2).unwrap();
    }

    #[test]
    fn line_diff_and_dead_branch_edges_are_covered() {
        // Trailing removals after DP loop.
        let diff = compute_line_diff("a\nb\nc", "a");
        assert_eq!(diff.removed_count, 2);
        assert_eq!(diff.added_count, 0);

        // Truncated diff when DP cell budget is exceeded.
        let old = (0..1300)
            .map(|i| format!("old-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let new = (0..1300)
            .map(|i| format!("new-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let truncated = compute_line_diff(&old, &new);
        assert!(truncated.truncated);
        assert_eq!(truncated.removed_count, 1300);
        assert_eq!(truncated.added_count, 1300);

        // Composition diff with non-object child and equal children order.
        let from = r#"{"root":{"id":"r","type":"Page","children":[{"id":"a","type":"Text","text":"x"},7]}}"#;
        let to = r#"{"root":{"id":"r","type":"Page","children":[{"id":"a","type":"Text","text":"y"},7]}}"#;
        let entries = compute_composition_diff(from, to).unwrap();
        assert!(entries.iter().any(|e| e.node_id == "a" && e.status == StructuralDiffKind::Modified));
    }
}
