//! Storage usage reporting, deduplicated blob reference counting, quarantine-first cleanup
//! preview/commit, and backup retention management (F04).

use crate::contract::{
    AppError, AppResult, BackupRetentionPolicy, StorageBlobEntry, StorageCleanupPreview,
};
use crate::repo;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::path::Path;

/// Reports deduplicated storage usage by SHA-256 across all projects, conversations, and snapshots.
pub fn report_storage_usage(conn: &Connection) -> AppResult<Vec<StorageBlobEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, sha256, size_bytes, ref_count FROM assets ORDER BY size_bytes DESC, sha256 ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as u64,
                r.get::<_, i64>(3)?.max(0) as u32,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut by_hash: BTreeMap<String, StorageBlobEntry> = BTreeMap::new();
    for (asset_id, hash, bytes, ref_count) in rows {
        let mut proj_stmt =
            conn.prepare("SELECT project_id FROM project_assets WHERE asset_id = ?1")?;
        let project_ids: Vec<String> = proj_stmt
            .query_map([&asset_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let entry = by_hash.entry(hash.clone()).or_insert(StorageBlobEntry {
            hash,
            ref_count: 0,
            bytes,
            project_ids: Vec::new(),
        });
        entry.ref_count = entry.ref_count.saturating_add(ref_count);
        for pid in project_ids {
            if !entry.project_ids.contains(&pid) {
                entry.project_ids.push(pid);
            }
        }
    }
    Ok(by_hash.into_values().collect())
}

/// Collects all asset IDs currently referenced by project brand profiles (`project_brands.asset_ids_json`).
fn collect_brand_referenced_assets(conn: &Connection) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    if let Ok(mut stmt) = conn.prepare("SELECT asset_ids_json FROM project_brands") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for raw in rows.flatten() {
                if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) {
                    for id in ids {
                        set.insert(id);
                    }
                }
            }
        }
    }
    set
}

/// Checks whether an asset ID is referenced from JSON/serialized workspace records
/// (boards, artifact versions, templates) as well as file mentions.
fn is_asset_id_referenced_extra(conn: &Connection, asset_id: &str) -> AppResult<bool> {
    let mentioned: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 WHERE
              EXISTS (SELECT 1 FROM message_mentions WHERE kind = 'file' AND target_id = ?1)
              OR EXISTS (SELECT 1 FROM project_boards WHERE instr(nodes_json, ?1) > 0 OR instr(edges_json, ?1) > 0)
              OR EXISTS (SELECT 1 FROM artifact_versions WHERE instr(COALESCE(content, ''), ?1) > 0)
              OR EXISTS (SELECT 1 FROM local_templates WHERE instr(content, ?1) > 0 OR instr(params_json, ?1) > 0 OR instr(defaults_json, ?1) > 0)
        )",
        [asset_id],
        |r| r.get(0),
    )?;
    Ok(mentioned)
}

/// Scans zero-reference assets (quarantine stage) and computes exact reclaimable bytes without deleting yet.
/// Protects assets referenced by `project_assets`, `message_assets` (including trashed/history conversations),
/// `source_snapshots`, `project_brands`, `message_mentions`, boards, artifact versions, and templates (B04 & F04).
pub fn preview_storage_cleanup(conn: &Connection) -> AppResult<StorageCleanupPreview> {
    let brand_refs = collect_brand_referenced_assets(conn);
    let mut stmt = conn.prepare(
        "SELECT id, sha256, size_bytes FROM assets
         WHERE ref_count = 0
           AND NOT EXISTS (SELECT 1 FROM project_assets pa WHERE pa.asset_id = assets.id)
           AND NOT EXISTS (SELECT 1 FROM message_assets ma WHERE ma.asset_id = assets.id)
           AND NOT EXISTS (SELECT 1 FROM source_snapshots ss WHERE ss.asset_id = assets.id)
           AND NOT EXISTS (SELECT 1 FROM message_mentions mm WHERE mm.kind = 'file' AND mm.target_id = assets.id)",
    )?;
    let unreferenced: Vec<(String, String, u64)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as u64,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut hashes = Vec::new();
    let mut bytes = 0u64;
    for (aid, h, sz) in unreferenced {
        if brand_refs.contains(&aid) {
            continue;
        }
        if is_asset_id_referenced_extra(conn, &aid)? {
            continue;
        }
        if !hashes.contains(&h) {
            hashes.push(h);
            bytes = bytes.saturating_add(sz);
        }
    }
    let preview_id = repo::new_id();
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO storage_cleanup_previews (preview_id, quarantined_hashes_json, reclaimable_bytes, committed, created_at)
         VALUES (?1, ?2, ?3, 0, ?4)",
        params![
            preview_id,
            serde_json::to_string(&hashes)?,
            bytes as i64,
            now,
        ],
    )?;
    Ok(StorageCleanupPreview {
        preview_id,
        reclaimable_bytes: bytes,
        quarantined_hashes: hashes,
        committed: false,
    })
}

/// Commits a previously previewed cleanup, deleting ONLY zero-ref assets matching quarantined hashes
/// so actual reclaimed bytes match previewed reclaimable bytes.
pub fn commit_storage_cleanup(
    conn: &Connection,
    data_dir: &Path,
    preview_id: &str,
) -> AppResult<StorageCleanupPreview> {
    let row: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT quarantined_hashes_json, reclaimable_bytes, committed
             FROM storage_cleanup_previews WHERE preview_id = ?1",
            [preview_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (hashes_raw, expected_bytes, committed) =
        row.ok_or_else(|| AppError::not_found("存储清理预览不存在"))?;
    let hashes: Vec<String> = serde_json::from_str(&hashes_raw).unwrap_or_default();
    if committed != 0 {
        return Ok(StorageCleanupPreview {
            preview_id: preview_id.to_owned(),
            reclaimable_bytes: expected_bytes.max(0) as u64,
            quarantined_hashes: hashes,
            committed: true,
        });
    }

    let mut reclaimed = 0u64;
    for hash in &hashes {
        let mut stmt = conn.prepare(
            "SELECT id, relative_path, size_bytes FROM assets WHERE sha256 = ?1 AND ref_count = 0",
        )?;
        let targets: Vec<(String, String, u64)> = stmt
            .query_map([hash], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?.max(0) as u64,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (aid, rel_path, sz) in targets {
            let fresh_brand_refs = collect_brand_referenced_assets(conn);
            if fresh_brand_refs.contains(&aid) {
                continue;
            }
            let still_referenced: i64 = conn.query_row(
                "SELECT (SELECT COUNT(*) FROM project_assets WHERE asset_id = ?1)
                      + (SELECT COUNT(*) FROM message_assets WHERE asset_id = ?1)
                      + (SELECT COUNT(*) FROM source_snapshots WHERE asset_id = ?1)
                      + (SELECT COUNT(*) FROM message_mentions WHERE kind = 'file' AND target_id = ?1)",
                [&aid],
                |r| r.get(0),
            )?;
            if still_referenced > 0 || is_asset_id_referenced_extra(conn, &aid)? {
                continue;
            }
            conn.execute("DELETE FROM assets WHERE id = ?1", [&aid])?;
            let full = data_dir.join(&rel_path);
            if full.exists() {
                let _ = std::fs::remove_file(full);
            }
            reclaimed = reclaimed.saturating_add(sz);
        }
    }
    conn.execute(
        "UPDATE storage_cleanup_previews SET committed = 1, reclaimable_bytes = ?1 WHERE preview_id = ?2",
        params![reclaimed as i64, preview_id],
    )?;
    Ok(StorageCleanupPreview {
        preview_id: preview_id.to_owned(),
        reclaimable_bytes: reclaimed,
        quarantined_hashes: hashes,
        committed: true,
    })
}

/// Applies backup retention policy while ALWAYS preserving at least the most recent restorable backup.
pub fn apply_backup_retention(
    backup_dir: &Path,
    policy: &BackupRetentionPolicy,
) -> AppResult<Vec<String>> {
    let min_keep = if policy.keep_latest {
        policy.retention.max(1) as usize
    } else {
        policy.retention.max(1) as usize
    };
    if !backup_dir.exists() {
        return Ok(Vec::new());
    }
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(backup_dir)
        .map_err(|e| AppError::internal(format!("读取备份目录失败：{e}")))?
    {
        let entry = entry.map_err(|e| AppError::internal(e.to_string()))?;
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("zip") {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            files.push((mtime, path));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((_, newest)) = files.first() {
        // Refuse destructive retention if the most recent backup is not restorable.
        crate::backup::inspect_backup(
            newest,
            crate::db::latest_schema_version(),
            crate::backup::ArchiveLimits::default(),
        )
        .map_err(|e| {
            AppError::invalid(format!(
                "最新备份不可恢复，已终止保留策略清理：{}",
                e.message
            ))
        })?;
    }
    let mut removed = Vec::new();
    for (_, path) in files.into_iter().skip(min_keep) {
        if std::fs::remove_file(&path).is_ok() {
            removed.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(removed)
}
