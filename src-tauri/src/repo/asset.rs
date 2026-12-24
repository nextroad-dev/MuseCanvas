//! SQLite repository for content-addressed `assets`, `message_assets`, `project_assets`,
//! reference-count tracking, and immutable attachment citation building.
//!
//! Aligned 1:1 with `migrations/0009_creation_workflow.sql` and `crate::contract::*`.
//!
//! Safety guarantees:
//! - Deleting a project or message NEVER deletes an underlying blob while ANY message,
//!   project, or `source_snapshots` row still references that asset.
//! - Same filename with different content creates distinct rows keyed by SHA-256.
//! - Only confirmed/attached assets persist across restart; unconfirmed orphans are swept.

use crate::attachments::budget::{build_citation, AssetCitation, AttachmentLocator};
use crate::attachments::sniff::AssetKind as SniffKind;
use crate::contract::{
    AppError, AppResult, AssetKind, AssetParseStatus, AssetRecord, AssetReferenceImpact,
    AssetSliceSelector, ConversationAssetItem, MessageAssetSummary, ProjectAssetBinding,
};
use crate::repo::{new_id, now_ms};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Safe parameter chunk size for dynamic SQLite `IN (?, ...)` clauses.
/// Well below even SQLite's historical 999 variable limit (with headroom for extra bound parameters).
pub const SQL_IN_CHUNK_SIZE: usize = 500;

pub struct UpsertAssetInput<'a> {
    pub sha256: &'a str,
    pub original_name: &'a str,
    pub kind: AssetKind,
    pub mime: &'a str,
    pub size_bytes: u64,
    pub relative_path: &'a str,
    pub parse_status: AssetParseStatus,
    pub parse_error: Option<&'a str>,
    pub meta: Option<&'a serde_json::Value>,
    pub confirmed: bool,
}

/// Maps a sniffed concrete file kind to the frozen contract `AssetKind`.
pub fn sniff_kind_to_contract(kind: SniffKind) -> AssetKind {
    match kind {
        SniffKind::Png | SniffKind::Jpeg | SniffKind::Webp => AssetKind::Image,
        SniffKind::Text => AssetKind::Text,
        SniffKind::Markdown => AssetKind::Markdown,
        SniffKind::Csv => AssetKind::Csv,
        SniffKind::Pdf => AssetKind::Pdf,
        SniffKind::Xlsx => AssetKind::Xlsx,
        SniffKind::Docx => AssetKind::Docx,
    }
}

/// Maps stored contract `AssetKind` + `mime` back to concrete parser `SniffKind`.
pub fn contract_to_sniff_kind(kind: AssetKind, mime: &str) -> AppResult<SniffKind> {
    match kind {
        AssetKind::Image => match mime.trim().to_ascii_lowercase().as_str() {
            "image/png" => Ok(SniffKind::Png),
            "image/jpeg" | "image/jpg" => Ok(SniffKind::Jpeg),
            "image/webp" => Ok(SniffKind::Webp),
            other => Err(AppError::invalid(format!("不支持的图片 MIME：{other}"))),
        },
        AssetKind::Text => Ok(SniffKind::Text),
        AssetKind::Markdown => Ok(SniffKind::Markdown),
        AssetKind::Csv => Ok(SniffKind::Csv),
        AssetKind::Pdf => Ok(SniffKind::Pdf),
        AssetKind::Xlsx => Ok(SniffKind::Xlsx),
        AssetKind::Docx => Ok(SniffKind::Docx),
        AssetKind::Other => Err(AppError::invalid("不支持解析此附件类型")),
    }
}

fn map_asset_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<(AssetRecord, String)> {
    let kind_raw: String = row.get(offset + 3)?;
    let kind = kind_raw.parse::<AssetKind>().unwrap_or(AssetKind::Other);
    let mime: String = row.get(offset + 4)?;
    let size_bytes = row.get::<_, i64>(offset + 5)?.max(0) as u64;
    let relative_path: String = row.get(offset + 6)?;
    let status_raw: String = row.get(offset + 7)?;
    let parse_status = status_raw
        .parse::<AssetParseStatus>()
        .unwrap_or(AssetParseStatus::Failed);
    let parse_error: Option<String> = row.get(offset + 8)?;
    let meta_raw: Option<String> = row.get(offset + 9)?;
    let meta = meta_raw.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let ref_count = row.get::<_, i64>(offset + 10)?.max(0) as u32;
    let confirmed = row.get::<_, i64>(offset + 11)? != 0;
    let created_at: i64 = row.get(offset + 12)?;
    let updated_at: i64 = row.get(offset + 13)?;
    Ok((
        AssetRecord {
            id: row.get(offset)?,
            sha256: row.get(offset + 1)?,
            original_name: row.get(offset + 2)?,
            kind,
            mime,
            size_bytes,
            parse_status,
            parse_error,
            meta,
            ref_count,
            confirmed,
            created_at,
            updated_at,
        },
        relative_path,
    ))
}

const ASSET_SELECT: &str = "SELECT id, sha256, original_name, kind, mime, size_bytes, \
    relative_path, parse_status, parse_error, meta_json, ref_count, confirmed, created_at, updated_at \
    FROM assets";

pub fn get(conn: &Connection, asset_id: &str) -> AppResult<AssetRecord> {
    Ok(get_with_path(conn, asset_id)?.0)
}

/// Returns both the public DTO and internal private `relative_path` (never exposed to frontend).
pub fn get_with_path(conn: &Connection, asset_id: &str) -> AppResult<(AssetRecord, String)> {
    conn.query_row(
        &format!("{ASSET_SELECT} WHERE id = ?1"),
        [asset_id],
        |r| map_asset_row(r, 0),
    )
    .map_err(Into::into)
}

pub fn get_by_sha256(conn: &Connection, sha256: &str) -> AppResult<Option<AssetRecord>> {
    conn.query_row(
        &format!("{ASSET_SELECT} WHERE sha256 = ?1"),
        [sha256],
        |r| Ok(map_asset_row(r, 0)?.0),
    )
    .optional()
    .map_err(Into::into)
}

/// Inserts a new content-addressed asset or updates metadata for the same SHA-256.
pub fn upsert_by_sha256(conn: &Connection, input: UpsertAssetInput<'_>) -> AppResult<AssetRecord> {
    let meta_json = input
        .meta
        .map(serde_json::to_string)
        .transpose()?;
    if let Some(existing) = get_by_sha256(conn, input.sha256)? {
        let now = now_ms();
        let new_confirmed = existing.confirmed || input.confirmed;
        if new_confirmed != existing.confirmed
            || existing.parse_status != input.parse_status
            || meta_json.is_some()
        {
            conn.execute(
                "UPDATE assets SET parse_status = ?1, parse_error = ?2, meta_json = COALESCE(?3, meta_json), confirmed = ?4, updated_at = ?5 WHERE id = ?6",
                params![
                    input.parse_status.as_str(),
                    input.parse_error,
                    meta_json,
                    if new_confirmed { 1i64 } else { 0i64 },
                    now,
                    existing.id
                ],
            )?;
        }
        return get(conn, &existing.id);
    }

    let id = new_id();
    let now = now_ms();
    conn.execute(
        "INSERT INTO assets (
            id, sha256, original_name, kind, mime, size_bytes, relative_path,
            parse_status, parse_error, meta_json, ref_count, confirmed, created_at, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?12)",
        params![
            id,
            input.sha256,
            input.original_name,
            input.kind.as_str(),
            input.mime,
            input.size_bytes as i64,
            input.relative_path,
            input.parse_status.as_str(),
            input.parse_error,
            meta_json,
            if input.confirmed { 1i64 } else { 0i64 },
            now
        ],
    )?;
    get(conn, &id)
}

pub fn recompute_ref_count(conn: &Connection, asset_id: &str) -> AppResult<AssetReferenceImpact> {
    let _ = get(conn, asset_id)?;
    let message_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM message_assets WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    let project_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_assets WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    // B04: Protect assets referenced by project brand profiles (`project_brands.asset_ids_json`)
    let brand_refs: i64 = {
        let mut stmt = conn.prepare("SELECT asset_ids_json FROM project_brands")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut count = 0i64;
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                    if ids.iter().any(|id| id == asset_id) {
                        count += 1;
                    }
                }
            }
        }
        count
    };
    let source_snapshot_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM source_snapshots WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    let total_project_refs = project_refs + brand_refs;
    let total = message_refs + total_project_refs + source_snapshot_refs;
    let now = now_ms();
    conn.execute(
        "UPDATE assets SET ref_count = ?1, confirmed = CASE WHEN ?1 > 0 THEN 1 ELSE confirmed END, updated_at = ?2 WHERE id = ?3",
        params![total, now, asset_id],
    )?;
    Ok(AssetReferenceImpact {
        asset_id: asset_id.to_owned(),
        message_ref_count: message_refs.max(0) as u32,
        project_ref_count: total_project_refs.max(0) as u32,
        source_snapshot_count: source_snapshot_refs.max(0) as u32,
        total_refs: total.max(0) as u32,
        can_delete_file: total == 0,
    })
}

pub fn get_reference_impact(conn: &Connection, asset_id: &str) -> AppResult<AssetReferenceImpact> {
    recompute_ref_count(conn, asset_id)
}

/// Binds an explicitly selected attachment slice to a persisted message.
pub fn attach_to_message(
    conn: &Connection,
    message_id: &str,
    asset_id: &str,
    local_label: Option<&str>,
    slice: Option<&AssetSliceSelector>,
    selected_for_send: bool,
) -> AppResult<AssetReferenceImpact> {
    let slice_json = slice.map(serde_json::to_string).transpose()?;
    let now = now_ms();
    let id = new_id();
    conn.execute(
        "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            message_id,
            asset_id,
            local_label,
            slice_json,
            if selected_for_send { 1i64 } else { 0i64 },
            now
        ],
    )?;
    recompute_ref_count(conn, asset_id)
}

/// Lists attachment summaries bound to a single persisted message.
pub fn list_for_message(
    conn: &Connection,
    message_id: &str,
) -> AppResult<Vec<MessageAssetSummary>> {
    let mut stmt = conn.prepare(
        "SELECT ma.asset_id, a.original_name, a.kind, a.mime, a.size_bytes,
                ma.local_label, ma.slice_json, ma.selected_for_send
         FROM message_assets ma
         INNER JOIN assets a ON a.id = ma.asset_id
         WHERE ma.message_id = ?1
         ORDER BY ma.created_at ASC, ma.id ASC",
    )?;
    let rows = stmt
        .query_map([message_id], |r| {
            let kind_raw: String = r.get(2)?;
            let kind = kind_raw.parse::<AssetKind>().unwrap_or(AssetKind::Other);
            let slice_raw: Option<String> = r.get(6)?;
            let slice =
                slice_raw.and_then(|s| serde_json::from_str::<AssetSliceSelector>(&s).ok());
            Ok(MessageAssetSummary {
                asset_id: r.get(0)?,
                original_name: r.get(1)?,
                kind,
                mime: r.get(3)?,
                size_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                local_label: r.get(5)?,
                slice,
                selected_for_send: r.get::<_, i64>(7)? != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Batch-loads attachment summaries keyed by `message_id`.
/// Deduplicates input message IDs and chunks `IN` clauses by `SQL_IN_CHUNK_SIZE` so large
/// conversations never hit SQLite's variable limit; propagates any DB error via `AppResult`.
pub fn list_for_messages(
    conn: &Connection,
    message_ids: &[String],
) -> AppResult<HashMap<String, Vec<MessageAssetSummary>>> {
    list_for_messages_with_chunk_size(conn, message_ids, SQL_IN_CHUNK_SIZE)
}

pub(crate) fn list_for_messages_with_chunk_size(
    conn: &Connection,
    message_ids: &[String],
    chunk_size: usize,
) -> AppResult<HashMap<String, Vec<MessageAssetSummary>>> {
    let mut map: HashMap<String, Vec<MessageAssetSummary>> = HashMap::new();
    if message_ids.is_empty() {
        return Ok(map);
    }
    let effective_chunk = chunk_size.max(1);
    let mut seen = HashSet::with_capacity(message_ids.len());
    let unique_ids: Vec<&str> = message_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .collect();
    if unique_ids.is_empty() {
        return Ok(map);
    }
    for chunk in unique_ids.chunks(effective_chunk) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT ma.message_id, ma.asset_id, a.original_name, a.kind, a.mime, a.size_bytes,
                    ma.local_label, ma.slice_json, ma.selected_for_send
             FROM message_assets ma
             INNER JOIN assets a ON a.id = ma.asset_id
             WHERE ma.message_id IN ({placeholders})
             ORDER BY ma.created_at ASC, ma.id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let params = rusqlite::params_from_iter(chunk.iter().copied());
        let rows = stmt
            .query_map(params, |r| {
                let message_id: String = r.get(0)?;
                let kind_raw: String = r.get(3)?;
                let kind = kind_raw.parse::<AssetKind>().unwrap_or(AssetKind::Other);
                let slice_raw: Option<String> = r.get(7)?;
                let slice =
                    slice_raw.and_then(|s| serde_json::from_str::<AssetSliceSelector>(&s).ok());
                Ok((
                    message_id,
                    MessageAssetSummary {
                        asset_id: r.get(1)?,
                        original_name: r.get(2)?,
                        kind,
                        mime: r.get(4)?,
                        size_bytes: r.get::<_, i64>(5)?.max(0) as u64,
                        local_label: r.get(6)?,
                        slice,
                        selected_for_send: r.get::<_, i64>(8)? != 0,
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (msg_id, summary) in rows {
            map.entry(msg_id).or_default().push(summary);
        }
    }
    Ok(map)
}

/// Lists non-revoked assets explicitly authorized for this conversation:
/// 1. `message_assets` (`selected_for_send = 1`) on messages belonging to this conversation.
/// 2. `project_assets` (`selected_for_context = 1`) on this conversation's project (if any).
/// Strictly excludes assets belonging exclusively to other conversations or other projects.
pub fn list_authorized_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Vec<ConversationAssetItem>> {
    let mut by_asset: HashMap<String, ConversationAssetItem> = HashMap::new();

    // 1. Conversation-bound non-revoked message assets (latest binding wins per asset_id).
    {
        let mut stmt = conn.prepare(
            "SELECT a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                    a.relative_path, a.parse_status, a.parse_error, a.meta_json, a.ref_count,
                    a.confirmed, a.created_at, a.updated_at,
                    ma.slice_json, ma.created_at
             FROM message_assets ma
             INNER JOIN messages m ON m.id = ma.message_id
             INNER JOIN assets a ON a.id = ma.asset_id
             WHERE m.conversation_id = ?1
               AND ma.selected_for_send = 1
               AND a.confirmed = 1
             ORDER BY ma.created_at DESC, ma.id DESC",
        )?;
        let rows = stmt
            .query_map([conversation_id], |r| {
                let (asset, _) = map_asset_row(r, 0)?;
                let slice_raw: Option<String> = r.get(14)?;
                let last_slice =
                    slice_raw.and_then(|s| serde_json::from_str::<AssetSliceSelector>(&s).ok());
                let updated_at: i64 = r.get(15)?;
                Ok(ConversationAssetItem {
                    display_name: asset.original_name.clone(),
                    asset,
                    source: "conversation".to_owned(),
                    last_slice,
                    revoked: false,
                    updated_at,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for item in rows {
            by_asset.entry(item.asset.id.clone()).or_insert(item);
        }
    }

    // 2. Project-bound context-selected assets for this conversation's project (if any).
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();

    if let Some(pid) = project_id {
        let mut stmt = conn.prepare(
            "SELECT a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                    a.relative_path, a.parse_status, a.parse_error, a.meta_json, a.ref_count,
                    a.confirmed, a.created_at, a.updated_at,
                    pa.display_name, pa.selected_slice_json, pa.added_at
             FROM project_assets pa
             INNER JOIN assets a ON a.id = pa.asset_id
             WHERE pa.project_id = ?1
               AND pa.selected_for_context = 1
               AND a.confirmed = 1
             ORDER BY pa.added_at DESC, a.original_name ASC",
        )?;
        let rows = stmt
            .query_map([pid], |r| {
                let (asset, _) = map_asset_row(r, 0)?;
                let display_name: Option<String> = r.get(14)?;
                let slice_raw: Option<String> = r.get(15)?;
                let last_slice =
                    slice_raw.and_then(|s| serde_json::from_str::<AssetSliceSelector>(&s).ok());
                let added_at: i64 = r.get(16)?;
                Ok(ConversationAssetItem {
                    display_name: display_name.unwrap_or_else(|| asset.original_name.clone()),
                    asset,
                    source: "project".to_owned(),
                    last_slice,
                    revoked: false,
                    updated_at: added_at,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for item in rows {
            by_asset.entry(item.asset.id.clone()).or_insert(item);
        }
    }

    let mut items: Vec<ConversationAssetItem> = by_asset.into_values().collect();
    items.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    Ok(items)
}

/// Revokes conversation-level send authorization for `asset_id` by clearing
/// `message_assets.selected_for_send = 0` on all messages in `conversation_id`.
/// If the asset is only authorized via project context, returns an error so
/// other conversations in the same project are not silently affected.
pub fn revoke_for_conversation(
    conn: &Connection,
    conversation_id: &str,
    asset_id: &str,
) -> AppResult<bool> {
    let updated = conn.execute(
        "UPDATE message_assets
         SET selected_for_send = 0
         WHERE asset_id = ?1
           AND selected_for_send = 1
           AND message_id IN (SELECT id FROM messages WHERE conversation_id = ?2)",
        params![asset_id, conversation_id],
    )?;
    if updated > 0 {
        return Ok(true);
    }

    let in_project_context: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM conversations c
                INNER JOIN project_assets pa ON pa.project_id = c.project_id
                WHERE c.id = ?1
                  AND pa.asset_id = ?2
                  AND pa.selected_for_context = 1
            )",
            params![conversation_id, asset_id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if in_project_context {
        return Err(AppError::invalid(
            "该文件来自项目资料授权，请在项目资料列表中关闭「用于对话」以撤销",
        ));
    }

    Ok(false)
}

/// Strictly validates whether `conversation_id` is authorized to read `asset_id`.
///
/// Allowed ONLY when `asset.confirmed == true`, NOT revoked in this conversation, and:
/// - (a) bound to this conversation with `selected_for_send = 1`, OR
/// - (b) bound to this conversation's project with `selected_for_context = 1`, OR
/// - (c) freshly imported with zero references across all tables (`ref_count == 0`).
///
/// Assets belonging exclusively to another conversation or project are rejected.
pub fn validate_conversation_asset_access(
    conn: &Connection,
    conversation_id: &str,
    asset_id: &str,
) -> AppResult<AssetRecord> {
    let asset = get(conn, asset_id)?;
    if !asset.confirmed {
        return Err(AppError::invalid("该附件尚未确认导入，无权访问"));
    }

    // Check conversation-level bindings first.
    let conv_active: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM message_assets ma
         INNER JOIN messages m ON m.id = ma.message_id
         WHERE m.conversation_id = ?1 AND ma.asset_id = ?2 AND ma.selected_for_send = 1",
        params![conversation_id, asset_id],
        |r| r.get(0),
    )?;
    if conv_active > 0 {
        return Ok(asset);
    }

    let conv_revoked: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM message_assets ma
         INNER JOIN messages m ON m.id = ma.message_id
         WHERE m.conversation_id = ?1 AND ma.asset_id = ?2 AND ma.selected_for_send = 0",
        params![conversation_id, asset_id],
        |r| r.get(0),
    )?;
    if conv_revoked > 0 {
        return Err(AppError::invalid("该附件在当前会话中的授权已撤销，无法访问"));
    }

    // Check current conversation's project context binding.
    let project_active: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM conversations c
                INNER JOIN project_assets pa ON pa.project_id = c.project_id
                WHERE c.id = ?1
                  AND pa.asset_id = ?2
                  AND pa.selected_for_context = 1
            )",
            params![conversation_id, asset_id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if project_active {
        return Ok(asset);
    }

    // Allow freshly imported confirmed assets with zero references anywhere.
    let total_msg_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM message_assets WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    let total_proj_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_assets WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    let total_snap_refs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM source_snapshots WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    if asset.ref_count == 0 && total_msg_refs == 0 && total_proj_refs == 0 && total_snap_refs == 0 {
        return Ok(asset);
    }

    Err(AppError::invalid(
        "无权访问该附件：它属于其他会话或项目，且未授权给当前会话",
    ))
}

/// Lists all assets attached to a project alongside explicit context-selection state.
pub fn list_for_project(conn: &Connection, project_id: &str) -> AppResult<Vec<ProjectAssetBinding>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                a.relative_path, a.parse_status, a.parse_error, a.meta_json, a.ref_count,
                a.confirmed, a.created_at, a.updated_at,
                pa.display_name, pa.selected_slice_json, pa.selected_for_context, pa.added_at
         FROM project_assets pa
         INNER JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1
         ORDER BY pa.added_at DESC, a.original_name ASC",
    )?;
    let rows = stmt
        .query_map([project_id], |r| {
            let (asset, _) = map_asset_row(r, 0)?;
            let display_name: Option<String> = r.get(14)?;
            let slice_raw: Option<String> = r.get(15)?;
            let selected_slice =
                slice_raw.and_then(|s| serde_json::from_str::<AssetSliceSelector>(&s).ok());
            let selected_for_context = r.get::<_, i64>(16)? != 0;
            let added_at: i64 = r.get(17)?;
            Ok(ProjectAssetBinding {
                project_id: project_id.to_owned(),
                display_name: display_name.unwrap_or_else(|| asset.original_name.clone()),
                asset,
                selected_slice,
                selected_for_context,
                added_at,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Attaches an asset to a project (visibility != sendability: caller sets `selected_for_context`).
pub fn attach_to_project(
    conn: &Connection,
    project_id: &str,
    asset_id: &str,
    display_name: Option<&str>,
    selected_slice: Option<&AssetSliceSelector>,
    selected_for_context: bool,
) -> AppResult<ProjectAssetBinding> {
    let slice_json = selected_slice.map(serde_json::to_string).transpose()?;
    let now = now_ms();
    conn.execute(
        "INSERT INTO project_assets (project_id, asset_id, display_name, selected_slice_json, selected_for_context, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(project_id, asset_id) DO UPDATE SET
           display_name = COALESCE(excluded.display_name, project_assets.display_name),
           selected_slice_json = COALESCE(excluded.selected_slice_json, project_assets.selected_slice_json),
           selected_for_context = excluded.selected_for_context",
        params![
            project_id,
            asset_id,
            display_name,
            slice_json,
            if selected_for_context { 1i64 } else { 0i64 },
            now
        ],
    )?;
    recompute_ref_count(conn, asset_id)?;
    let items = list_for_project(conn, project_id)?;
    items
        .into_iter()
        .find(|item| item.asset.id == asset_id)
        .ok_or_else(|| AppError::not_found("项目资料绑定未找到"))
}

pub fn set_project_asset_selection(
    conn: &Connection,
    project_id: &str,
    asset_id: &str,
    selected_slice: Option<&AssetSliceSelector>,
    selected_for_context: bool,
) -> AppResult<ProjectAssetBinding> {
    let slice_json = selected_slice.map(serde_json::to_string).transpose()?;
    let updated = conn.execute(
        "UPDATE project_assets
         SET selected_slice_json = ?1, selected_for_context = ?2
         WHERE project_id = ?3 AND asset_id = ?4",
        params![
            slice_json,
            if selected_for_context { 1i64 } else { 0i64 },
            project_id,
            asset_id
        ],
    )?;
    if updated == 0 {
        return Err(AppError::not_found("该资料尚未绑定到此项目"));
    }
    let items = list_for_project(conn, project_id)?;
    items
        .into_iter()
        .find(|item| item.asset.id == asset_id)
        .ok_or_else(|| AppError::not_found("项目资料绑定未找到"))
}

/// Detaches an asset from a project without deleting the underlying file if still referenced.
pub fn detach_from_project(
    conn: &Connection,
    project_id: &str,
    asset_id: &str,
) -> AppResult<AssetReferenceImpact> {
    conn.execute(
        "DELETE FROM project_assets WHERE project_id = ?1 AND asset_id = ?2",
        params![project_id, asset_id],
    )?;
    recompute_ref_count(conn, asset_id)
}

/// Returns ONLY assets explicitly marked `selected_for_context = 1` for a project.
pub fn list_selected_project_asset_ids(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT asset_id FROM project_assets
         WHERE project_id = ?1 AND selected_for_context = 1
         ORDER BY added_at ASC",
    )?;
    let ids = stmt
        .query_map([project_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// Builds an immutable attachment citation snapshot bound to the asset's verified SHA-256.
pub fn build_attachment_citation(
    conn: &Connection,
    asset_id: &str,
    locator: &AttachmentLocator,
    snippet: &str,
    local_label: &str,
    warnings: Vec<String>,
) -> AppResult<AssetCitation> {
    let asset = get(conn, asset_id)?;
    let sniff_kind = contract_to_sniff_kind(asset.kind, &asset.mime)?;
    Ok(build_citation(
        &asset.id,
        &asset.sha256,
        &asset.original_name,
        sniff_kind,
        locator.clone(),
        snippet,
        local_label,
        warnings,
    ))
}

/// Deletes an asset row ONLY if zero references remain across messages, projects, and snapshots.
/// Returns `Some(relative_path)` when caller should unlink the private blob file on disk.
pub fn remove_row_if_unreferenced(conn: &Connection, asset_id: &str) -> AppResult<Option<String>> {
    let impact = recompute_ref_count(conn, asset_id)?;
    if !impact.can_delete_file {
        return Ok(None);
    }
    let rel: String = conn.query_row(
        "SELECT relative_path FROM assets WHERE id = ?1",
        [asset_id],
        |r| r.get(0),
    )?;
    conn.execute("DELETE FROM assets WHERE id = ?1", [asset_id])?;
    Ok(Some(rel))
}

/// Finds unconfirmed, unreferenced assets older than `older_than_ms` for restart/idle cleanup.
pub fn purge_unconfirmed_orphans(conn: &Connection, older_than_ms: i64) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM assets
         WHERE confirmed = 0 AND updated_at < ?1
           AND NOT EXISTS (SELECT 1 FROM message_assets WHERE asset_id = assets.id)
           AND NOT EXISTS (SELECT 1 FROM project_assets WHERE asset_id = assets.id)
           AND NOT EXISTS (SELECT 1 FROM source_snapshots WHERE asset_id = assets.id)",
    )?;
    let candidate_ids = stmt
        .query_map([older_than_ms], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut removed_paths = Vec::new();
    for id in candidate_ids {
        if let Some(rel) = remove_row_if_unreferenced(conn, &id)? {
            removed_paths.push(rel);
        }
    }
    Ok(removed_paths)
}

/// Lists distinct asset IDs referenced by messages of the given conversation.
/// Call this BEFORE deleting the conversation (cascades remove `message_assets`).
pub fn asset_ids_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT ma.asset_id
         FROM message_assets ma
         JOIN messages m ON m.id = ma.message_id
         WHERE m.conversation_id = ?1",
    )?;
    let rows = stmt.query_map([conversation_id], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Lists distinct asset IDs referenced by a specific subset of messages.
/// Call this BEFORE deleting those messages so ref counts and orphan blobs can be maintained.
pub fn asset_ids_for_messages(conn: &Connection, message_ids: &[String]) -> AppResult<Vec<String>> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut seen_msgs = HashSet::with_capacity(message_ids.len());
    let unique_msgs: Vec<&str> = message_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty() && seen_msgs.insert(*id))
        .collect();
    let mut seen_assets = HashSet::new();
    let mut out = Vec::new();
    for chunk in unique_msgs.chunks(SQL_IN_CHUNK_SIZE) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT DISTINCT asset_id FROM message_assets WHERE message_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for aid in rows {
            if seen_assets.insert(aid.clone()) {
                out.push(aid);
            }
        }
    }
    Ok(out)
}

/// Recomputes reference counts for the given assets and purges any that are no
/// longer referenced by messages, projects, or source snapshots.
///
/// Conversation deletion cascades `messages` and `message_assets`; without this
/// step the asset rows keep stale `ref_count` values and their blobs linger on
/// disk. Assets still referenced by other conversations, projects, or snapshots
/// are preserved. Returns the number of asset rows purged.
///
/// Note: `source_snapshots.asset_id` is `ON DELETE SET NULL`, so any direct
/// delete of an asset row must only proceed when the snapshot reference count is
/// zero (enforced above by `impact.can_delete_file`); otherwise a surviving
/// snapshot would silently lose its asset link.
pub fn purge_assets_by_ids(
    conn: &Connection,
    data_dir: &Path,
    asset_ids: &[String],
) -> AppResult<u32> {
    let mut purged = 0u32;
    for asset_id in asset_ids {
        let impact = recompute_ref_count(conn, asset_id)?;
        if !impact.can_delete_file {
            continue;
        }
        let rel: Option<String> = conn
            .query_row(
                "SELECT relative_path FROM assets WHERE id = ?1",
                [asset_id],
                |r| r.get(0),
            )
            .optional()?;
        conn.execute("DELETE FROM assets WHERE id = ?1", [asset_id])?;
        if let Some(rel) = rel {
            // Best-effort blob unlink: a missing file must not fail the deletion.
            let _ = crate::attachments::store::delete_object_if_present(data_dir, &rel);
        }
        purged += 1;
    }
    Ok(purged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::budget::AttachmentLocator;
    use crate::repo::{conversation, message, test_conn};

    fn insert_project(conn: &Connection, id: &str, name: &str) {
        conn.execute(
            "INSERT INTO projects (id, name, description, archived, created_at, updated_at)
             VALUES (?1, ?2, '', 0, 1, 1)",
            params![id, name],
        )
        .unwrap();
    }

    #[test]
    fn repo_asset_dedups_by_sha256_isolates_projects_and_guards_refcounts() {
        let conn = test_conn();
        insert_project(&conn, "p1", "项目甲");
        insert_project(&conn, "p2", "项目乙");
        let conv = conversation::create(&conn, "会话").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "hi",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let asset_a = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha_a,
                original_name: "数据.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 120,
                relative_path: "attachments/objects/aa/aa/aaa.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .unwrap();
        // Same filename, DIFFERENT content -> different SHA-256 -> distinct asset row!
        let asset_b = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha_b,
                original_name: "数据.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 240,
                relative_path: "attachments/objects/bb/bb/bbb.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        assert_ne!(asset_a.id, asset_b.id);

        // Attach A to p1 (NOT selected for context yet: visibility != sendability).
        let bound_p1 = attach_to_project(
            &conn,
            "p1",
            &asset_a.id,
            None,
            Some(&AssetSliceSelector {
                row_start: Some(1),
                row_end: Some(5),
                col_start: Some(1),
                col_end: Some(2),
                ..Default::default()
            }),
            false,
        )
        .unwrap();
        assert!(!bound_p1.selected_for_context);
        assert!(list_selected_project_asset_ids(&conn, "p1").unwrap().is_empty());
        assert!(list_for_project(&conn, "p2").unwrap().is_empty());

        // Toggle context selection on p1 -> ONLY A shows up in p1, never in p2.
        set_project_asset_selection(&conn, "p1", &asset_a.id, bound_p1.selected_slice.as_ref(), true)
            .unwrap();
        assert_eq!(list_selected_project_asset_ids(&conn, "p1").unwrap(), vec![asset_a.id.clone()]);
        assert!(list_selected_project_asset_ids(&conn, "p2").unwrap().is_empty());

        // Also attach A to a message -> detaching from p1 MUST NOT allow deleting blob!
        attach_to_message(&conn, &msg.id, &asset_a.id, Some("F1"), None, true).unwrap();
        let impact = detach_from_project(&conn, "p1", &asset_a.id).unwrap();
        assert_eq!(impact.project_ref_count, 0);
        assert_eq!(impact.message_ref_count, 1);
        assert!(!impact.can_delete_file);
        assert!(remove_row_if_unreferenced(&conn, &asset_a.id).unwrap().is_none());

        // Immutable citation carries sha256 and tableRow basis.
        let cit = build_attachment_citation(
            &conn,
            &asset_a.id,
            &AttachmentLocator {
                kind: "csv".into(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: Some(1),
                row_end: Some(5),
                col_start: Some(1),
                col_end: Some(2),
                line_start: None,
                line_end: None,
                para_start: None,
                para_end: None,
                width: None,
                height: None,
            },
            "营收 1200",
            "F1",
            vec![],
        )
        .unwrap();
        assert_eq!(cit.sha256, sha_a);
        assert_eq!(cit.source_kind, "tableRow");

        // Deleting unreferenced asset_b returns its relative_path for disk removal.
        assert_eq!(
            remove_row_if_unreferenced(&conn, &asset_b.id).unwrap(),
            Some("attachments/objects/bb/bb/bbb.csv".to_owned())
        );

        // Unconfirmed orphan cleanup respects timestamp and leaves referenced rows alone.
        let orphan = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &"c".repeat(64),
                original_name: "tmp.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 10,
                relative_path: "attachments/objects/cc/cc/ccc.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .unwrap();
        let purged = purge_unconfirmed_orphans(&conn, now_ms() + 1_000).unwrap();
        assert_eq!(purged, vec!["attachments/objects/cc/cc/ccc.txt".to_owned()]);
        assert!(get(&conn, &orphan.id).is_err());
        assert!(get(&conn, &asset_a.id).is_ok());
    }

    #[test]
    fn purge_assets_by_ids_keeps_shared_references_and_purges_orphans() {
        let conn = test_conn();
        let conv1 = conversation::create(&conn, "会话一").unwrap();
        let conv2 = conversation::create(&conn, "会话二").unwrap();
        let msg1 = message::insert(
            &conn,
            &conv1.id,
            crate::contract::MessageRole::User,
            "one",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg2 = message::insert(
            &conn,
            &conv2.id,
            crate::contract::MessageRole::User,
            "two",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        let asset_a = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &"a".repeat(64),
                original_name: "共享.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 120,
                relative_path: "attachments/objects/aa/aa/aaa.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let asset_b = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &"b".repeat(64),
                original_name: "孤立.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 240,
                relative_path: "attachments/objects/bb/bb/bbb.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();

        attach_to_message(&conn, &msg1.id, &asset_a.id, Some("F1"), None, true).unwrap();
        attach_to_message(&conn, &msg2.id, &asset_a.id, Some("F1"), None, true).unwrap();
        attach_to_message(&conn, &msg1.id, &asset_b.id, Some("F2"), None, true).unwrap();

        // Simulate the cascade after deleting conv1: remove msg1 and its message_assets.
        message::delete(&conn, &msg1.id).unwrap();

        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-asset-purge-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let purged = purge_assets_by_ids(&conn, &data_dir, &[asset_a.id.clone(), asset_b.id.clone()]).unwrap();
        assert_eq!(purged, 1);
        // Shared with conv2 -> retained; orphaned by conv1 -> purged.
        assert!(get(&conn, &asset_a.id).is_ok());
        assert!(get(&conn, &asset_b.id).is_err());
        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    #[test]
    fn purge_assets_by_ids_keeps_project_and_snapshot_references() {
        let conn = test_conn();
        insert_project(&conn, "p1", "项目甲");
        let conv = conversation::create(&conn, "会话").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "one",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        // asset_x: attached to the conversation message, bound to a project, and
        // referenced by a source snapshot. After the conversation cascade it must
        // survive: project + snapshot refs keep its row and blob alive.
        let asset_x = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &"x".repeat(64),
                original_name: "项目资料.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 120,
                relative_path: "attachments/objects/xx/xx/xxx.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        // asset_y: only referenced by the conversation message -> purged.
        let asset_y = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &"y".repeat(64),
                original_name: "孤立.csv",
                kind: AssetKind::Csv,
                mime: "text/csv",
                size_bytes: 240,
                relative_path: "attachments/objects/yy/yy/yyy.csv",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();

        attach_to_message(&conn, &msg.id, &asset_x.id, Some("F1"), None, true).unwrap();
        attach_to_message(&conn, &msg.id, &asset_y.id, Some("F2"), None, true).unwrap();
        attach_to_project(&conn, "p1", &asset_x.id, None, None, false).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots
                (id, kind, title, retrieved_at, snippet_basis, asset_id, created_at)
             VALUES (?1, 'attachmentPage', '快照', ?2, 'attachmentExcerpt', ?3, ?2)",
            params![new_id(), now_ms(), asset_x.id],
        )
        .unwrap();

        // Simulate the cascade after deleting the conversation: remove msg + its message_assets.
        message::delete(&conn, &msg.id).unwrap();

        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-asset-purge-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let purged = purge_assets_by_ids(&conn, &data_dir, &[asset_x.id.clone(), asset_y.id.clone()]).unwrap();
        assert_eq!(purged, 1);

        // x retained: row + relative path survive; ref_count = 1 project + 1 snapshot = 2.
        let kept = get(&conn, &asset_x.id).unwrap();
        let kept_rel: String = conn
            .query_row(
                "SELECT relative_path FROM assets WHERE id = ?1",
                [asset_x.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept_rel, "attachments/objects/xx/xx/xxx.csv");
        assert_eq!(kept.ref_count, 2);
        // y orphaned by the cascade -> purged.
        assert!(get(&conn, &asset_y.id).is_err());
        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    #[test]
    fn conversation_asset_scope_lists_revokes_and_isolates_sessions_and_projects() {
        let conn = test_conn();
        insert_project(&conn, "p1", "项目一");
        insert_project(&conn, "p2", "项目二");
        let conv1 = conversation::create(&conn, "会话一").unwrap();
        let conv2 = conversation::create(&conn, "会话二").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = 'p1' WHERE id = ?1",
            [&conv1.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = 'p2' WHERE id = ?1",
            [&conv2.id],
        )
        .unwrap();

        let msg1 = message::insert(
            &conn,
            &conv1.id,
            crate::contract::MessageRole::User,
            "m1",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg2 = message::insert(
            &conn,
            &conv2.id,
            crate::contract::MessageRole::User,
            "m2",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();

        let make_asset = |ch: char, name: &str, confirmed: bool| {
            upsert_by_sha256(
                &conn,
                UpsertAssetInput {
                    sha256: &ch.to_string().repeat(64),
                    original_name: name,
                    kind: AssetKind::Text,
                    mime: "text/plain",
                    size_bytes: 42,
                    relative_path: &format!("attachments/objects/{ch}{ch}/{ch}{ch}/{ch}.txt"),
                    parse_status: AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed,
                },
            )
            .unwrap()
        };

        let a_conv1 = make_asset('1', "会话一文件.txt", true);
        let a_conv2 = make_asset('2', "会话二文件.txt", true);
        let a_proj1 = make_asset('3', "项目一资料.txt", true);
        let a_proj2 = make_asset('4', "项目二资料.txt", true);
        let a_fresh = make_asset('5', "新导入未绑定.txt", true);
        let a_unconfirmed = make_asset('6', "未确认.txt", false);

        let slice = AssetSliceSelector {
            line_start: Some(1),
            line_end: Some(10),
            ..Default::default()
        };
        attach_to_message(&conn, &msg1.id, &a_conv1.id, Some("F1"), Some(&slice), true).unwrap();
        attach_to_message(&conn, &msg2.id, &a_conv2.id, Some("F1"), None, true).unwrap();
        attach_to_project(&conn, "p1", &a_proj1.id, Some("项目一文档"), Some(&slice), true).unwrap();
        attach_to_project(&conn, "p2", &a_proj2.id, Some("项目二文档"), None, true).unwrap();

        // Message summaries (single + batch).
        let single = list_for_message(&conn, &msg1.id).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].asset_id, a_conv1.id);
        assert_eq!(single[0].local_label.as_deref(), Some("F1"));
        assert!(single[0].selected_for_send);
        let batch = list_for_messages(&conn, &[msg1.id.clone(), msg2.id.clone()]).unwrap();
        assert_eq!(batch.get(&msg1.id).unwrap().len(), 1);
        assert_eq!(batch.get(&msg2.id).unwrap()[0].asset_id, a_conv2.id);

        // Authorized list for conv1 contains ONLY a_conv1 and a_proj1.
        let auth1 = list_authorized_for_conversation(&conn, &conv1.id).unwrap();
        let auth1_ids: Vec<&str> = auth1.iter().map(|i| i.asset.id.as_str()).collect();
        assert_eq!(auth1_ids.len(), 2);
        assert!(auth1_ids.contains(&a_conv1.id.as_str()));
        assert!(auth1_ids.contains(&a_proj1.id.as_str()));
        assert!(!auth1_ids.contains(&a_conv2.id.as_str()));
        assert!(!auth1_ids.contains(&a_proj2.id.as_str()));

        // Access validation enforces strict isolation.
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_conv1.id).is_ok());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_proj1.id).is_ok());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_fresh.id).is_ok());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_conv2.id).is_err());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_proj2.id).is_err());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_unconfirmed.id).is_err());

        // Revoking a_conv1 removes it from list and blocks future access.
        assert!(revoke_for_conversation(&conn, &conv1.id, &a_conv1.id).unwrap());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_conv1.id).is_err());
        let auth1_after = list_authorized_for_conversation(&conn, &conv1.id).unwrap();
        assert_eq!(auth1_after.len(), 1);
        assert_eq!(auth1_after[0].asset.id, a_proj1.id);

        // Revoking a project-context asset returns an explicit error instead of silently mutating project.
        assert!(revoke_for_conversation(&conn, &conv1.id, &a_proj1.id).is_err());
        assert!(validate_conversation_asset_access(&conn, &conv1.id, &a_proj1.id).is_ok());
    }

    #[test]
    fn list_for_messages_chunking_boundaries_dedup_order_and_errors() {
        use crate::contract::{MessageRole, MessageStatus};
        use crate::repo::{conversation, message};
        use rusqlite::ffi;

        let conn = crate::repo::test_conn();
        let conv = conversation::create(&conn, "chunk-conv").unwrap();
        let make_asset = |n: usize| {
            let sha = format!("{:064x}", 50_000 + n);
            upsert_by_sha256(
                &conn,
                UpsertAssetInput {
                    sha256: &sha,
                    original_name: &format!("doc-{n}.txt"),
                    kind: AssetKind::Text,
                    mime: "text/plain",
                    size_bytes: 64,
                    relative_path: &format!("assets/{sha}.txt"),
                    parse_status: AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap()
        };

        let a1 = make_asset(1);
        let a2 = make_asset(2);
        let a3 = make_asset(3);

        // 1. Empty slice
        assert!(list_for_messages(&conn, &[]).unwrap().is_empty());

        // 2. Single message with multiple attachments (verify ordering preserved & duplicate message IDs deduped)
        let m_multi = message::insert(&conn, &conv.id, MessageRole::User, "multi", MessageStatus::Done, None).unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES ('ma-2', ?1, ?2, 'F2', NULL, 1, 2000)",
            params![m_multi.id, a2.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES ('ma-1', ?1, ?2, 'F1', NULL, 1, 1000)",
            params![m_multi.id, a1.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES ('ma-3', ?1, ?2, 'F3', NULL, 1, 2000)",
            params![m_multi.id, a3.id],
        )
        .unwrap();

        let single_res = list_for_messages(&conn, &[m_multi.id.clone(), m_multi.id.clone()]).unwrap();
        let multi_atts = single_res.get(&m_multi.id).unwrap();
        assert_eq!(multi_atts.len(), 3);
        assert_eq!(
            multi_atts.iter().map(|x| x.local_label.as_deref()).collect::<Vec<_>>(),
            vec![Some("F1"), Some("F2"), Some("F3")]
        );

        // 3, 4, 5. Exact chunk boundary (chunk=4 -> 4 ids), over boundary (5 ids), and multi-batch (1,200 ids under limit=999!)
        let mut msg_ids = Vec::with_capacity(1200);
        {
            let tx = conn.unchecked_transaction().unwrap();
            for i in 0..1200usize {
                let mid = format!("msg-chunk-{i:04}");
                tx.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                     VALUES (?1, ?2, 'user', 'hi', 'done', ?3)",
                    params![mid, conv.id, 10_000 + i as i64],
                )
                .unwrap();
                if i % 10 == 0 {
                    let aid = if i % 20 == 0 { &a1.id } else { &a2.id };
                    tx.execute(
                        "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
                         VALUES (?1, ?2, ?3, 'F1', NULL, 1, ?4)",
                        params![format!("att-{i:04}"), mid, aid, 10_000 + i as i64],
                    )
                    .unwrap();
                }
                msg_ids.push(mid);
            }
            tx.commit().unwrap();
        }

        // Exact boundary & +1 boundary with small chunk size
        let exact = list_for_messages_with_chunk_size(&conn, &msg_ids[..40], 40).unwrap();
        assert_eq!(exact.len(), 4);
        let over = list_for_messages_with_chunk_size(&conn, &msg_ids[..41], 40).unwrap();
        assert_eq!(over.len(), 5);

        // Real multi-batch over classic SQLite 999 variable limit (1,200 IDs -> 3 chunks of 500)
        let prev_limit = unsafe { ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, 999) };
        let multi_batch = list_for_messages(&conn, &msg_ids).unwrap();
        assert_eq!(multi_batch.len(), 120);
        let distinct_assets = asset_ids_for_messages(&conn, &msg_ids).unwrap();
        assert_eq!(distinct_assets.len(), 2);
        unsafe {
            ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, prev_limit);
        }

        // 7 & 8. Second-batch query failure must propagate Err (not silently return partial batch 1!)
        // Inject an invalid BLOB into local_label on a message that lands strictly in chunk #2 (index 40 with chunk_size=40).
        conn.execute(
            "UPDATE message_assets SET local_label = X'deadbeef' WHERE message_id = ?1",
            [&msg_ids[40]],
        )
        .unwrap();

        // Chunk 1 alone succeeds:
        assert!(list_for_messages_with_chunk_size(&conn, &msg_ids[..40], 40).is_ok());
        // Spanning chunk 1 + chunk 2 fails on batch 2 and propagates Err:
        let err = list_for_messages_with_chunk_size(&conn, &msg_ids[..80], 40).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);
    }

    #[test]
    fn kind_conversion_upsert_updates_and_attachment_errors() {
        use crate::attachments::sniff::AssetKind as SniffKind;

        assert_eq!(sniff_kind_to_contract(SniffKind::Png), AssetKind::Image);
        assert_eq!(sniff_kind_to_contract(SniffKind::Jpeg), AssetKind::Image);
        assert_eq!(sniff_kind_to_contract(SniffKind::Webp), AssetKind::Image);
        assert_eq!(sniff_kind_to_contract(SniffKind::Text), AssetKind::Text);
        assert_eq!(sniff_kind_to_contract(SniffKind::Markdown), AssetKind::Markdown);
        assert_eq!(sniff_kind_to_contract(SniffKind::Csv), AssetKind::Csv);
        assert_eq!(sniff_kind_to_contract(SniffKind::Pdf), AssetKind::Pdf);
        assert_eq!(sniff_kind_to_contract(SniffKind::Xlsx), AssetKind::Xlsx);
        assert_eq!(sniff_kind_to_contract(SniffKind::Docx), AssetKind::Docx);

        assert_eq!(
            contract_to_sniff_kind(AssetKind::Image, " IMAGE/PNG ").unwrap(),
            SniffKind::Png
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Image, "image/jpeg").unwrap(),
            SniffKind::Jpeg
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Image, "image/jpg").unwrap(),
            SniffKind::Jpeg
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Image, "image/webp").unwrap(),
            SniffKind::Webp
        );
        assert!(contract_to_sniff_kind(AssetKind::Image, "image/gif").is_err());
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Text, "text/plain").unwrap(),
            SniffKind::Text
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Markdown, "text/markdown").unwrap(),
            SniffKind::Markdown
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Csv, "text/csv").unwrap(),
            SniffKind::Csv
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Pdf, "application/pdf").unwrap(),
            SniffKind::Pdf
        );
        assert_eq!(
            contract_to_sniff_kind(AssetKind::Xlsx, "application/vnd.ms-excel").unwrap(),
            SniffKind::Xlsx
        );
        assert_eq!(
            contract_to_sniff_kind(
                AssetKind::Docx,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            )
            .unwrap(),
            SniffKind::Docx
        );
        assert!(contract_to_sniff_kind(AssetKind::Other, "application/octet-stream").is_err());

        let conn = test_conn();
        let sha = "d".repeat(64);
        let first = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: "doc.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 12,
                relative_path: "assets/dd/dd/d.txt",
                parse_status: AssetParseStatus::Pending,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .unwrap();
        assert!(!first.confirmed);

        let meta = serde_json::json!({"pages": 2});
        let updated = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: "doc.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 12,
                relative_path: "assets/dd/dd/d.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: Some("partial"),
                meta: Some(&meta),
                confirmed: true,
            },
        )
        .unwrap();
        assert_eq!(updated.id, first.id);
        assert!(updated.confirmed);
        assert_eq!(updated.parse_status, AssetParseStatus::Parsed);
        assert_eq!(updated.meta, Some(meta.clone()));

        // Same status/confirmed without meta skips the UPDATE branch but still returns the row.
        let noop = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: "ignored-name",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 12,
                relative_path: "ignored-path",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        assert_eq!(noop.id, first.id);
        assert_eq!(noop.original_name, "doc.txt");
        assert_eq!(noop.meta, Some(meta));

        let conv = conversation::create(&conn, "Attach errors").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "hi",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        assert!(attach_to_message(&conn, "missing-msg", &first.id, None, None, true).is_err());
        assert!(attach_to_project(&conn, "missing-project", &first.id, None, None, false).is_err());

        insert_project(&conn, "p1", "项目一");
        assert_eq!(
            set_project_asset_selection(&conn, "p1", &first.id, None, true)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
        let bound = attach_to_project(&conn, "p1", &first.id, Some("Doc"), None, false).unwrap();
        assert_eq!(bound.display_name, "Doc");
        // Re-attaching without display name preserves the existing display name.
        let rebound = attach_to_project(&conn, "p1", &first.id, None, None, true).unwrap();
        assert_eq!(rebound.display_name, "Doc");
        assert!(rebound.selected_for_context);

        // Blank/non-unique message IDs return an empty map without querying.
        assert!(list_for_messages_with_chunk_size(&conn, &[], 10).unwrap().is_empty());
        assert!(list_for_messages_with_chunk_size(&conn, &[String::new()], 10)
            .unwrap()
            .is_empty());
        // Chunk size zero clamps to one and still returns attachments.
        attach_to_message(&conn, &msg.id, &first.id, Some("F1"), None, true).unwrap();
        let loaded = list_for_messages_with_chunk_size(&conn, &[msg.id.clone()], 0).unwrap();
        assert_eq!(loaded.get(&msg.id).unwrap().len(), 1);
        assert!(asset_ids_for_messages(&conn, &[]).unwrap().is_empty());
    }

    #[test]
    fn authorized_assets_sort_ties_and_missing_conversation() {
        let conn = test_conn();
        insert_project(&conn, "p-tie", "排序项目");
        let conv = conversation::create(&conn, "排序会话").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = 'p-tie' WHERE id = ?1",
            [&conv.id],
        )
        .unwrap();

        let make_asset = |ch: char, name: &str| {
            upsert_by_sha256(
                &conn,
                UpsertAssetInput {
                    sha256: &ch.to_string().repeat(64),
                    original_name: name,
                    kind: AssetKind::Text,
                    mime: "text/plain",
                    size_bytes: 1,
                    relative_path: &format!("assets/{ch}/{ch}/{ch}.txt"),
                    parse_status: AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap()
        };
        let asset_b = make_asset('b', "B original");
        let asset_a = make_asset('a', "A original");
        let asset_c = make_asset('c', "C original");
        attach_to_project(&conn, "p-tie", &asset_b.id, Some("Zeta"), None, true).unwrap();
        attach_to_project(&conn, "p-tie", &asset_a.id, Some("Alpha"), None, true).unwrap();
        attach_to_project(&conn, "p-tie", &asset_c.id, None, None, true).unwrap();
        conn.execute(
            "UPDATE project_assets SET added_at = 500 WHERE project_id = 'p-tie'",
            [],
        )
        .unwrap();

        let items = list_authorized_for_conversation(&conn, &conv.id).unwrap();
        assert_eq!(items.len(), 3);
        // All share updated_at, so display_name breaks the tie ascending.
        assert_eq!(
            items.iter().map(|i| i.display_name.as_str()).collect::<Vec<_>>(),
            vec!["Alpha", "C original", "Zeta"]
        );
        assert_eq!(items[0].source, "project");

        // Missing conversation has no project context and returns empty.
        assert!(list_authorized_for_conversation(&conn, "missing-conv")
            .unwrap()
            .is_empty());
    }
}

#[cfg(test)]
mod b04 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_referenced_asset_cannot_be_deleted_while_bound() {
        let conn = test_conn();
        let asset = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: "b04_logo_hash_001",
                original_name: "logo.png",
                kind: AssetKind::Image,
                mime: "image/png",
                size_bytes: 128,
                relative_path: "objects/b04_logo_001.png",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let project = crate::projects::repo::create(&conn, "品牌项目甲", None, None).unwrap();
        crate::projects::repo::attach_asset(&conn, &project.id, &asset.id, Some("logo.png"), None, true).unwrap();
        let impact = get_reference_impact(&conn, &asset.id).unwrap();
        assert!(!impact.can_delete_file);
        assert_eq!(impact.project_ref_count, 1);
    }

    #[test]
    fn gap_project_brand_profiles_table_and_font_fallback_schema() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_brands')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB04 gap: 缺少 project_brands 表以隔离项目级品牌色板 (palette)、字体引用 (fontRefs) 与品牌资源库 (assetIds)"
        );
    }

    #[test]
    fn b04_brand_referenced_asset_cannot_be_deleted_even_without_project_assets_binding() {
        let conn = test_conn();
        let asset = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: "b04_brand_only_logo_hash",
                original_name: "brand-mark.png",
                kind: AssetKind::Image,
                mime: "image/png",
                size_bytes: 256,
                relative_path: "objects/b04_brand_mark.png",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let project = crate::projects::repo::create(&conn, "品牌保护测试项目", None, None).unwrap();

        // Bind asset ONLY in project_brands.asset_ids_json (not in project_assets)
        let asset_ids_json = serde_json::to_string(&vec![&asset.id]).unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
             VALUES (?1, '{\"primary\":\"#1E3A8A\"}', '[\"Google Sans\"]', ?2, 100)",
            params![project.id, asset_ids_json],
        )
        .unwrap();

        // Recomputing reference count MUST detect brand reference and block deletion
        let total = recompute_ref_count(&conn, &asset.id).unwrap();
        assert!(total.total_refs >= 1, "brand-referenced asset must have ref_count >= 1");
        let impact = get_reference_impact(&conn, &asset.id).unwrap();
        assert!(!impact.can_delete_file, "brand-referenced asset must not be deletable");
        assert_eq!(impact.project_ref_count, 1);
        assert!(
            remove_row_if_unreferenced(&conn, &asset.id).unwrap().is_none(),
            "remove_row_if_unreferenced must refuse to delete a brand-referenced asset"
        );

        // Once brand profile clears the asset reference, cleanup becomes allowed
        conn.execute(
            "UPDATE project_brands SET asset_ids_json = '[]' WHERE project_id = ?1",
            [&project.id],
        )
        .unwrap();
        let after_clear = recompute_ref_count(&conn, &asset.id).unwrap();
        assert_eq!(after_clear.total_refs, 0);
        let impact_after = get_reference_impact(&conn, &asset.id).unwrap();
        assert!(impact_after.can_delete_file);
        assert!(remove_row_if_unreferenced(&conn, &asset.id).unwrap().is_some());
    }
}

#[cfg(test)]
mod coverage_asset_tests {
    use super::*;
    use crate::attachments::budget::AttachmentLocator;
    use crate::contract::{ErrorKind, AssetKind, AssetParseStatus, AssetRecord};
    use crate::repo::{conversation, message, test_conn};
    use std::cell::Cell;

    thread_local! {
        static PROGRESS_COUNT: Cell<u32> = const { Cell::new(0) };
        static PROGRESS_LIMIT: Cell<u32> = const { Cell::new(u32::MAX) };
    }

    unsafe extern "C" fn progress_cb(_: *mut std::ffi::c_void) -> std::os::raw::c_int {
        let count = PROGRESS_COUNT.with(|c| {
            let next = c.get().saturating_add(1);
            c.set(next);
            next
        });
        if count >= PROGRESS_LIMIT.with(|l| l.get()) { 1 } else { 0 }
    }

    fn with_progress_limit<T>(
        conn: &Connection,
        limit: u32,
        f: impl FnOnce() -> T,
    ) -> T {
        PROGRESS_COUNT.with(|c| c.set(0));
        PROGRESS_LIMIT.with(|l| l.set(limit));
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                conn.handle(),
                1,
                Some(progress_cb),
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

    fn exercise_interrupts<T>(
        conn: &Connection,
        max_limit: u32,
        mut f: impl FnMut() -> AppResult<T>,
    ) {
        for limit in 1..=max_limit {
            let _ = with_progress_limit(conn, limit, || f());
        }
    }

    fn insert_project(conn: &Connection, id: &str, name: &str) {
        conn.execute(
            "INSERT INTO projects (id, name, description, archived, created_at, updated_at)
             VALUES (?1, ?2, '', 0, 1, 1)",
            params![id, name],
        )
        .unwrap();
    }

    fn make_asset(conn: &Connection, ch: u8, name: &str, confirmed: bool) -> AssetRecord {
        let sha = format!("{:064x}", ch as u32);
        let relative = format!("attachments/objects/{ch:02x}/{ch:02x}/{ch:02x}.txt");
        upsert_by_sha256(
            conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: name,
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 10,
                relative_path: &relative,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed,
            },
        )
        .unwrap()
    }

    #[test]
    fn upsert_write_errors_and_recompute_query_errors_are_covered() {
        // Update path failure on an existing SHA.
        let conn = test_conn();
        let existing = make_asset(&conn, 1, "existing.txt", false);
        conn.execute_batch(
            "CREATE TRIGGER abort_asset_update BEFORE UPDATE ON assets
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        let sha = format!("{:064x}", 1u32);
        let err = upsert_by_sha256(
            &conn,
            UpsertAssetInput {
                sha256: &sha,
                original_name: "existing.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 10,
                relative_path: "attachments/objects/01/01/01.txt",
                parse_status: AssetParseStatus::Failed,
                parse_error: Some("bad"),
                meta: None,
                confirmed: true,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert_eq!(get(&conn, &existing.id).unwrap().parse_status, AssetParseStatus::Parsed);

        // Insert path failure for a brand-new SHA.
        let conn2 = test_conn();
        conn2
            .execute_batch(
                "CREATE TRIGGER abort_asset_insert BEFORE INSERT ON assets
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        let sha2 = format!("{:064x}", 2u32);
        assert!(upsert_by_sha256(
            &conn2,
            UpsertAssetInput {
                sha256: &sha2,
                original_name: "new.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 10,
                relative_path: "attachments/objects/02/02/02.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .is_err());

        // Each reference-count count query failure propagates.
        for dropped in ["message_assets", "project_assets", "source_snapshots"] {
            let conn = test_conn();
            let asset = make_asset(&conn, 10, "refs.txt", true);
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF; DROP TABLE {dropped};"
            ))
            .unwrap();
            assert!(recompute_ref_count(&conn, &asset.id).is_err(), "drop {dropped}");
        }

        // Brand rows: malformed JSON and corrupt non-text payloads are ignored.
        let conn = test_conn();
        insert_project(&conn, "pb1", "品牌一");
        insert_project(&conn, "pb2", "品牌二");
        insert_project(&conn, "pb3", "品牌三");
        let asset = make_asset(&conn, 11, "brand.txt", true);
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
             VALUES ('pb1', '{bad', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
             VALUES ('pb2', X'ff', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
             VALUES ('pb3', ?1, 1)",
            [serde_json::to_string(&vec![asset.id.clone()]).unwrap()],
        )
        .unwrap();
        let impact = recompute_ref_count(&conn, &asset.id).unwrap();
        assert_eq!(impact.project_ref_count, 1);
        assert_eq!(impact.total_refs, 1);
    }

    fn corrupt_asset_meta(conn: &Connection, asset_id: &str) {
        conn.execute(
            "UPDATE assets SET meta_json = X'ff' WHERE id = ?1",
            [asset_id],
        )
        .unwrap();
    }

    #[test]
    fn authorized_and_project_listing_decode_errors_are_covered() {
        // Conversation branch collect failure.
        let conn = test_conn();
        let conv = conversation::create(&conn, "conv-list").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "hi",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let asset = make_asset(&conn, 20, "conv.txt", true);
        attach_to_message(&conn, &msg.id, &asset.id, Some("F1"), None, true).unwrap();
        corrupt_asset_meta(&conn, &asset.id);
        assert!(list_authorized_for_conversation(&conn, &conv.id).is_err());

        // conversations lookup failure propagates through optional().
        let conn2 = test_conn();
        conn2
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE conversations;")
            .unwrap();
        assert!(list_authorized_for_conversation(&conn2, "missing").is_err());

        // Project branch collect failure.
        let conn3 = test_conn();
        insert_project(&conn3, "p-list", "项目列表");
        let conv3 = conversation::create(&conn3, "conv3").unwrap();
        conn3
            .execute(
                "UPDATE conversations SET project_id = 'p-list' WHERE id = ?1",
                [&conv3.id],
            )
            .unwrap();
        let asset3 = make_asset(&conn3, 21, "proj.txt", true);
        attach_to_project(&conn3, "p-list", &asset3.id, None, None, true).unwrap();
        corrupt_asset_meta(&conn3, &asset3.id);
        assert!(list_authorized_for_conversation(&conn3, &conv3.id).is_err());

        // list_for_project collect failure.
        let conn4 = test_conn();
        insert_project(&conn4, "p4", "项目四");
        let asset4 = make_asset(&conn4, 22, "proj4.txt", true);
        attach_to_project(&conn4, "p4", &asset4.id, None, None, true).unwrap();
        corrupt_asset_meta(&conn4, &asset4.id);
        assert!(list_for_project(&conn4, "p4").is_err());

        // list_selected_project_asset_ids decode failure.
        let conn5 = test_conn();
        conn5.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        conn5
            .execute(
                "INSERT INTO project_assets (project_id, asset_id, selected_for_context, added_at)
                 VALUES ('p5', X'ff', 1, 1)",
                [],
            )
            .unwrap();
        assert!(list_selected_project_asset_ids(&conn5, "p5").is_err());

        // attach_to_project missing row path (trigger removes inserted binding).
        let conn6 = test_conn();
        insert_project(&conn6, "p6", "项目六");
        let asset6 = make_asset(&conn6, 23, "proj6.txt", true);
        conn6
            .execute_batch(
                "CREATE TRIGGER vanish_insert AFTER INSERT ON project_assets
                 BEGIN
                   DELETE FROM project_assets
                   WHERE project_id = NEW.project_id AND asset_id = NEW.asset_id;
                 END;",
            )
            .unwrap();
        assert_eq!(
            attach_to_project(&conn6, "p6", &asset6.id, None, None, true)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // set_project_asset_selection update failure.
        let conn7 = test_conn();
        insert_project(&conn7, "p7", "项目七");
        let asset7 = make_asset(&conn7, 24, "proj7.txt", true);
        attach_to_project(&conn7, "p7", &asset7.id, None, None, false).unwrap();
        conn7
            .execute_batch(
                "CREATE TRIGGER abort_project_asset BEFORE UPDATE ON project_assets
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        assert!(set_project_asset_selection(&conn7, "p7", &asset7.id, None, true).is_err());

        // set_project_asset_selection missing row path (trigger deletes updated binding).
        let conn8 = test_conn();
        insert_project(&conn8, "p8", "项目八");
        let asset8 = make_asset(&conn8, 25, "proj8.txt", true);
        attach_to_project(&conn8, "p8", &asset8.id, None, None, false).unwrap();
        conn8
            .execute_batch(
                "CREATE TRIGGER vanish_update AFTER UPDATE ON project_assets
                 BEGIN
                   DELETE FROM project_assets
                   WHERE project_id = NEW.project_id AND asset_id = NEW.asset_id;
                 END;",
            )
            .unwrap();
        assert_eq!(
            set_project_asset_selection(&conn8, "p8", &asset8.id, None, true)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn validation_query_errors_are_covered_with_progress_interrupts() {
        // Fresh confirmed asset with zero references exercises all COUNT queries.
        let conn = test_conn();
        let conv = conversation::create(&conn, "validate-zero").unwrap();
        let fresh = make_asset(&conn, 30, "fresh.txt", true);
        exercise_interrupts(&conn, 2000, || {
            validate_conversation_asset_access(&conn, &conv.id, &fresh.id)
        });
        assert!(validate_conversation_asset_access(&conn, &conv.id, &fresh.id).is_ok());

        // Revoked binding exercises the revoked COUNT query.
        let conn2 = test_conn();
        let conv2 = conversation::create(&conn2, "validate-revoked").unwrap();
        let msg = message::insert(
            &conn2,
            &conv2.id,
            crate::contract::MessageRole::User,
            "hi",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let revoked = make_asset(&conn2, 31, "revoked.txt", true);
        attach_to_message(&conn2, &msg.id, &revoked.id, Some("F1"), None, false).unwrap();
        exercise_interrupts(&conn2, 2000, || {
            validate_conversation_asset_access(&conn2, &conv2.id, &revoked.id)
        });
        assert!(validate_conversation_asset_access(&conn2, &conv2.id, &revoked.id).is_err());

        // Missing message_assets table triggers the active COUNT error directly.
        let conn3 = test_conn();
        let conv3 = conversation::create(&conn3, "validate-missing").unwrap();
        let asset3 = make_asset(&conn3, 32, "missing.txt", true);
        conn3
            .execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE message_assets;")
            .unwrap();
        assert!(validate_conversation_asset_access(&conn3, &conv3.id, &asset3.id).is_err());
    }

    #[test]
    fn purge_paths_reference_update_and_rel_none_are_covered() {
        // remove_row_if_unreferenced: relative_path query error branch while DELETE is blocked.
        let conn = test_conn();
        let asset = make_asset(&conn, 40, "remove.txt", true);
        conn.execute_batch(
            "CREATE TRIGGER abort_asset_delete BEFORE DELETE ON assets
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
        exercise_interrupts(&conn, 2000, || remove_row_if_unreferenced(&conn, &asset.id));

        // purge_unconfirmed_orphans collect error via corrupt id column.
        let conn2 = test_conn();
        let orphan = make_asset(&conn2, 41, "orphan.txt", false);
        conn2
            .execute("UPDATE assets SET id = X'ff' WHERE id = ?1", [&orphan.id])
            .unwrap();
        assert!(purge_unconfirmed_orphans(&conn2, now_ms() + 10_000).is_err());

        // Brand reference keeps an unconfirmed orphan out of deletion (None branch).
        let conn3 = test_conn();
        insert_project(&conn3, "brand-p", "品牌保护");
        let branded = make_asset(&conn3, 42, "branded.txt", false);
        conn3
            .execute(
                "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
                 VALUES ('brand-p', ?1, 1)",
                [serde_json::to_string(&vec![branded.id.clone()]).unwrap()],
            )
            .unwrap();
        assert!(purge_unconfirmed_orphans(&conn3, now_ms() + 10_000)
            .unwrap()
            .is_empty());
        assert!(get(&conn3, &branded.id).is_ok());

        // asset_ids_for_messages decode error via corrupt asset_id.
        let conn4 = test_conn();
        conn4.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        conn4
            .execute(
                "INSERT INTO message_assets (id, message_id, asset_id, selected_for_send, created_at)
                 VALUES ('bad-ma', 'm-bad', X'ff', 1, 1)",
                [],
            )
            .unwrap();
        assert!(asset_ids_for_messages(&conn4, &["m-bad".to_owned()]).is_err());

        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-asset-remove-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();

        // purge_assets_by_ids: relative_path query error branch with DELETE blocked.
        let conn5 = test_conn();
        let asset5 = make_asset(&conn5, 43, "purge-err.txt", true);
        conn5
            .execute_batch(
                "CREATE TRIGGER abort_purge_delete BEFORE DELETE ON assets
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        exercise_interrupts(&conn5, 2500, || {
            purge_assets_by_ids(&conn5, &data_dir, &[asset5.id.clone()])
        });

        // purge_assets_by_ids: relative_path query returns None after trigger removes row.
        let conn6 = test_conn();
        let asset6 = make_asset(&conn6, 44, "purge-none.txt", true);
        conn6
            .execute_batch(
                "CREATE TRIGGER remove_after_refresh AFTER UPDATE ON assets
                 BEGIN DELETE FROM assets WHERE id = NEW.id; END;",
            )
            .unwrap();
        let purged = purge_assets_by_ids(&conn6, &data_dir, &[asset6.id.clone()]).unwrap();
        assert_eq!(purged, 1);
        assert!(get(&conn6, &asset6.id).is_err());

        // Build citation validation still works.
        let citation = build_attachment_citation(
            &conn,
            &asset.id,
            &AttachmentLocator {
                kind: "text".into(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: None,
                row_end: None,
                col_start: None,
                col_end: None,
                line_start: Some(1),
                line_end: Some(2),
                para_start: None,
                para_end: None,
                width: None,
                height: None,
            },
            "snippet",
            "F1",
            vec![],
        )
        .unwrap();
        assert_eq!(citation.asset_id, asset.id);
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
