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

/// Includes typed webapp history and file-backed manifests. Callers with the
/// managed data directory should prefer this over the legacy asset-only API.
pub fn report_storage_usage_with_data_dir(conn: &Connection, data_dir: &Path) -> AppResult<Vec<StorageBlobEntry>> {
    let mut by_hash: BTreeMap<String, StorageBlobEntry> = report_storage_usage(conn)?
        .into_iter().map(|entry| (entry.hash.clone(), entry)).collect();
    for version in crate::webapp::store::collect_version_manifests(conn, data_dir)? {
        let project_id: Option<String> = conn.query_row(
            "SELECT project_id FROM conversations WHERE id=?1", [&version.conversation_id], |row| row.get(0),
        ).optional()?.flatten();
        for file in version.manifest.files {
            let entry = by_hash.entry(file.sha256.clone()).or_insert(StorageBlobEntry {
                hash: file.sha256, ref_count: 0, bytes: file.size_bytes, project_ids: Vec::new(),
            });
            if entry.bytes != file.size_bytes { return Err(AppError::invalid("webapp storage digest has inconsistent byte sizes")); }
            entry.ref_count = entry.ref_count.saturating_add(1);
            if let Some(project_id) = &project_id {
                if !entry.project_ids.contains(project_id) { entry.project_ids.push(project_id.clone()); }
            }
        }
    }
    let mut entries: Vec<_> = by_hash.into_values().collect();
    entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.hash.cmp(&b.hash)));
    Ok(entries)
}

fn is_reserved_artifact_or_unsafe_path(path: &str) -> bool {
    // Asset cleanup owns neither immutable version manifests nor webapp blobs,
    // including malformed paths that could alias them after host normalization.
    // No webapp blob GC exists in M1;
    // unreferenced immutable objects are intentionally retained (safe leakage).
    crate::backup::archive::validate_archive_rel_path(path).is_err()
        || path.to_ascii_lowercase().starts_with("artifacts/")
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
    let has_relative_path = crate::backup::snapshot::column_exists(conn, "assets", "relative_path")?;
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
        if has_relative_path {
            let path: String = conn.query_row("SELECT relative_path FROM assets WHERE id=?1", [&aid], |row| row.get(0))?;
            if is_reserved_artifact_or_unsafe_path(&path) { continue; }
        }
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
            if is_reserved_artifact_or_unsafe_path(&rel_path) { continue; }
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
            // Anchor deletion to a non-link parent handle: an asset-directory
            // symlink must not turn legacy cleanup into webapp blob deletion.
            let relative = Path::new(&rel_path);
            let parent = relative.parent().unwrap_or_else(|| Path::new(""));
            let directory = crate::webapp::store::SafeDir::open(&data_dir.join(parent), false).ok();
            conn.execute("DELETE FROM assets WHERE id = ?1", [&aid])?;
            if let (Some(directory), Some(name)) = (directory, relative.file_name().and_then(|name| name.to_str())) {
                directory.remove_file(name);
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

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::BackupRetentionPolicy;
    use rusqlite::params;

    fn insert_asset(
        conn: &Connection,
        id: &str,
        sha: &str,
        size: i64,
        ref_count: i64,
        rel_path: &str,
    ) {
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES (?1, ?2, 'file.txt', 'text', 'text/plain', ?3, ?4, 'parsed', ?5, 1, 1, 1)",
            params![id, sha, size, rel_path, ref_count],
        )
        .unwrap();
    }

    fn insert_project(conn: &Connection, id: &str, name: &str) {
        conn.execute(
            "INSERT INTO projects (id, name, description, archived, created_at, updated_at)
             VALUES (?1, ?2, '', 0, 1, 1)",
            params![id, name],
        )
        .unwrap();
    }

    #[test]
    fn report_usage_and_extra_reference_detection() {
        let conn = repo::test_conn();
        insert_project(&conn, "p1", "P1");
        insert_asset(&conn, "a1", "h1", 100, 2, "a/1");
        insert_asset(&conn, "a2", "h2", 50, 0, "a/2");
        insert_asset(&conn, "a3", "h3", 10, 0, "a/3");
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES ('p1', 'a1', NULL, 0, 1)",
            [],
        )
        .unwrap();
        let usage = report_storage_usage(&conn).unwrap();
        assert_eq!(usage.len(), 3);
        let h1 = usage.iter().find(|e| e.hash == "h1").unwrap();
        assert_eq!(h1.bytes, 100);
        assert_eq!(h1.ref_count, 2);
        assert_eq!(h1.project_ids, vec!["p1".to_string()]);

        // Extra reference detection across boards, mentions, artifact versions and templates.
        assert!(!is_asset_id_referenced_extra(&conn, "a2").unwrap());
        insert_project(&conn, "p2", "P2");
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, updated_at)
             VALUES ('p2', '{\"asset\":\"a2\"}', '[]', 1)",
            [],
        )
        .unwrap();
        assert!(is_asset_id_referenced_extra(&conn, "a2").unwrap());
        let conv = repo::conversation::create(&conn, "c").unwrap();
        conn.execute(
            "INSERT INTO message_mentions (id, conversation_id, kind, target_id, scope, excerpt_hash, created_at)
             VALUES ('m1', ?1, 'file', 'a3', 'msg', 'h', 1)",
            [&conv.id],
        )
        .unwrap();
        assert!(is_asset_id_referenced_extra(&conn, "a3").unwrap());
        insert_asset(&conn, "a4", "h4", 20, 0, "a/4");
        conn.execute(
            "INSERT INTO local_templates (id, name, artifact_type, content, params_json, defaults_json, created_at, updated_at)
             VALUES ('t1', 'T', 'markdown', 'uses a4', '[]', '{}', 1, 1)",
            [],
        )
        .unwrap();
        assert!(is_asset_id_referenced_extra(&conn, "a4").unwrap());
        insert_asset(&conn, "a5", "h5", 30, 0, "a/5");
        let artifact = repo::artifact::create(
            &conn,
            Path::new("/tmp"),
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "doc",
            "content mentions a5",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(artifact.content, "content mentions a5");
        assert!(is_asset_id_referenced_extra(&conn, "a5").unwrap());

        // Brand asset ids parse valid JSON and ignore invalid JSON.
        insert_project(&conn, "p3", "P3");
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
             VALUES ('p3', '[\"a1\"]', 1)",
            [],
        )
        .unwrap();
        insert_project(&conn, "p4", "P4");
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at)
             VALUES ('p4', 'not json', 1)",
            [],
        )
        .unwrap();
        let brands = collect_brand_referenced_assets(&conn);
        assert!(brands.contains("a1"));
        assert_eq!(brands.len(), 1);
    }

    #[test]
    fn preview_and_commit_storage_cleanup_cover_skips_and_idempotency() {
        let dir = std::env::temp_dir().join(format!("mc-storage-cov-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        insert_project(&conn, "p1", "P1");
        insert_project(&conn, "p2", "P2");
        insert_project(&conn, "p3", "P3");
        let conv = repo::conversation::create(&conn, "c").unwrap();

        // Candidate 1: truly unreferenced, file exists.
        insert_asset(&conn, "ok1", "hash_ok1", 40, 0, "objects/ok1.bin");
        let ok1_path = dir.join("objects/ok1.bin");
        std::fs::create_dir_all(ok1_path.parent().unwrap()).unwrap();
        std::fs::write(&ok1_path, b"data").unwrap();
        // Candidate 2: brand referenced.
        insert_asset(&conn, "brand1", "hash_brand", 10, 0, "objects/brand.bin");
        conn.execute(
            "INSERT INTO project_brands (project_id, asset_ids_json, updated_at) VALUES ('p3', '[\"brand1\"]', 1)",
            [],
        )
        .unwrap();
        // Candidate 3: board referenced.
        insert_asset(&conn, "board1", "hash_board", 20, 0, "objects/board.bin");
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, updated_at)
             VALUES ('p2', '{\"asset\":\"board1\"}', '[]', 1)",
            [],
        )
        .unwrap();
        // Candidate 4: referenced by ref_count > 0.
        insert_asset(&conn, "used", "hash_used", 30, 1, "objects/used.bin");
        // Candidate 5: unreferenced, missing file.
        insert_asset(&conn, "nofile", "hash_nofile", 5, 0, "objects/missing.bin");

        let preview = preview_storage_cleanup(&conn).unwrap();
        assert!(!preview.committed);
        assert_eq!(preview.quarantined_hashes.len(), 2);
        assert!(preview.quarantined_hashes.contains(&"hash_ok1".to_string()));
        assert!(preview.quarantined_hashes.contains(&"hash_nofile".to_string()));
        assert_eq!(preview.reclaimable_bytes, 45);

        let committed = commit_storage_cleanup(&conn, &dir, &preview.preview_id).unwrap();
        assert!(committed.committed);
        assert_eq!(committed.reclaimable_bytes, 45);
        assert!(!ok1_path.exists());
        assert!(conn
            .query_row("SELECT COUNT(*) FROM assets WHERE id = 'ok1'", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 0);
        assert!(conn
            .query_row("SELECT COUNT(*) FROM assets WHERE id = 'brand1'", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 1);
        assert!(conn
            .query_row("SELECT COUNT(*) FROM assets WHERE id = 'board1'", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 1);
        assert!(conn
            .query_row("SELECT COUNT(*) FROM assets WHERE id = 'used'", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 1);

        // Committing an already-committed preview returns the recorded result.
        let again = commit_storage_cleanup(&conn, &dir, &preview.preview_id).unwrap();
        assert!(again.committed);
        assert_eq!(again.reclaimable_bytes, 45);

        // Missing preview id -> NotFound.
        assert_eq!(
            commit_storage_cleanup(&conn, &dir, "missing").unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );

        // Commit-time reference checks: project_assets, message_assets, brand added after preview.
        insert_asset(&conn, "late_project", "hash_late_project", 7, 0, "objects/lp.bin");
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, selected_for_context, added_at)
             VALUES ('p1', 'late_project', 0, 1)",
            [],
        )
        .unwrap();
        insert_asset(&conn, "late_msg", "hash_late_msg", 8, 0, "objects/lm.bin");
        let msg = crate::repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "hi",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, selected_for_send, created_at)
             VALUES ('ma1', ?1, 'late_msg', 1, 1)",
            [&msg.id],
        )
        .unwrap();
        insert_asset(&conn, "late_brand", "hash_late_brand", 9, 0, "objects/lb.bin");
        insert_asset(&conn, "late_extra", "hash_late_extra", 11, 0, "objects/le.bin");
        conn.execute(
            "INSERT INTO local_templates (id, name, artifact_type, content, params_json, defaults_json, created_at, updated_at)
             VALUES ('tlate', 'T', 'markdown', 'mentions late_extra', '[]', '{}', 1, 1)",
            [],
        )
        .unwrap();
        insert_asset(&conn, "late_ok", "hash_late_ok", 12, 0, "objects/lok.bin");
        let late_path = dir.join("objects/lok.bin");
        std::fs::write(&late_path, b"x").unwrap();
        conn.execute(
            "UPDATE project_brands SET asset_ids_json = '[\"brand1\",\"late_brand\"]', updated_at = 2 WHERE project_id = 'p3'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO storage_cleanup_previews (preview_id, quarantined_hashes_json, reclaimable_bytes, committed, created_at)
             VALUES ('manual', ?1, 0, 0, 1)",
            [serde_json::to_string(&vec![
                "hash_late_project",
                "hash_late_msg",
                "hash_late_brand",
                "hash_late_extra",
                "hash_late_ok",
            ])
            .unwrap()],
        )
        .unwrap();
        let manual = commit_storage_cleanup(&conn, &dir, "manual").unwrap();
        assert_eq!(manual.reclaimable_bytes, 12);
        assert!(!late_path.exists());
        for kept in ["late_project", "late_msg", "late_brand", "late_extra"] {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM assets WHERE id = ?1", [kept], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1, "{kept} must be kept");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_retention_handles_missing_invalid_and_valid_archives() {
        let dir = std::env::temp_dir().join(format!("mc-retention-cov-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let policy = BackupRetentionPolicy {
            keep_latest: true,
            retention: 1,
        };
        assert!(apply_backup_retention(&dir.join("missing"), &policy)
            .unwrap()
            .is_empty());

        // Non-zip files are ignored; an invalid newest zip aborts retention safely.
        std::fs::write(dir.join("notes.txt"), b"not a backup").unwrap();
        assert!(apply_backup_retention(&dir, &policy).unwrap().is_empty());
        std::fs::write(dir.join("bad.zip"), b"not a zip").unwrap();
        let err = apply_backup_retention(&dir, &policy).unwrap_err();
        assert!(err.message.contains("最新备份不可恢复"));

        // Valid backups: retention keeps newest, deletes older ones.
        let valid_dir = std::env::temp_dir().join(format!("mc-retention-valid-{}", repo::new_id()));
        std::fs::create_dir_all(&valid_dir).unwrap();
        let data_dir = std::env::temp_dir().join(format!("mc-retention-data-{}", repo::new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = repo::test_conn();
        let old_backup = valid_dir.join("old.zip");
        let new_backup = valid_dir.join("new.zip");
        crate::backup::snapshot::export_backup_with_overwrite(
            &conn,
            &data_dir,
            &old_backup,
            repo::now_ms(),
            "test",
            crate::backup::ArchiveLimits::default(),
            true,
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        crate::backup::snapshot::export_backup_with_overwrite(
            &conn,
            &data_dir,
            &new_backup,
            repo::now_ms(),
            "test",
            crate::backup::ArchiveLimits::default(),
            true,
        )
        .unwrap();
        std::fs::write(valid_dir.join("ignore.txt"), b"x").unwrap();
        let removed = apply_backup_retention(
            &valid_dir,
            &BackupRetentionPolicy {
                keep_latest: false,
                retention: 1,
            },
        )
        .unwrap();
        assert_eq!(removed.len(), 1);
        assert!(removed[0].ends_with("old.zip"));
        assert!(new_backup.exists());
        assert!(!old_backup.exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&valid_dir);
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn storage_usage_and_preview_cover_malformed_rows_and_missing_tables() {
        // Malformed assets row fails during collection.
        let bad_usage = Connection::open_in_memory().unwrap();
        bad_usage
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 BLOB, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a', x'ff', 1, 0);",
            )
            .unwrap();
        assert!(report_storage_usage(&bad_usage).is_err());

        // Malformed project_assets project_id fails while collecting project ids.
        let bad_projects = Connection::open_in_memory().unwrap();
        bad_projects
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 TEXT, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a', 'h', 1, 0);
                 CREATE TABLE project_assets (asset_id TEXT, project_id BLOB);
                 INSERT INTO project_assets VALUES ('a', x'ff');",
            )
            .unwrap();
        assert!(report_storage_usage(&bad_projects).is_err());

        // Same hash linked twice to same project deduplicates project_ids.
        let dup_project = Connection::open_in_memory().unwrap();
        dup_project
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 TEXT, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a1', 'same', 10, 0), ('a2', 'same', 10, 0);
                 CREATE TABLE project_assets (asset_id TEXT, project_id TEXT);
                 INSERT INTO project_assets VALUES ('a1', 'p1'), ('a2', 'p1');",
            )
            .unwrap();
        let usage = report_storage_usage(&dup_project).unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].project_ids, vec!["p1".to_string()]);

        // Missing project_brands table returns empty brand set; missing extra-ref tables error.
        let bare = Connection::open_in_memory().unwrap();
        assert!(collect_brand_referenced_assets(&bare).is_empty());
        assert!(is_asset_id_referenced_extra(&bare, "a").is_err());

        // Malformed unreferenced assets row fails during preview collection.
        let bad_preview = Connection::open_in_memory().unwrap();
        bad_preview
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 BLOB, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a', x'ff', 1, 0);
                 CREATE TABLE project_assets (asset_id TEXT);
                 CREATE TABLE message_assets (asset_id TEXT);
                 CREATE TABLE source_snapshots (asset_id TEXT);
                 CREATE TABLE message_mentions (kind TEXT, target_id TEXT);",
            )
            .unwrap();
        assert!(preview_storage_cleanup(&bad_preview).is_err());

        // Duplicate unreferenced hash is quarantined once and bytes counted once.
        let dup_hash = Connection::open_in_memory().unwrap();
        dup_hash
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 TEXT, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a1', 'same', 10, 0), ('a2', 'same', 10, 0);
                 CREATE TABLE project_assets (asset_id TEXT);
                 CREATE TABLE message_assets (asset_id TEXT);
                 CREATE TABLE source_snapshots (asset_id TEXT);
                 CREATE TABLE message_mentions (kind TEXT, target_id TEXT);
                 CREATE TABLE project_boards (nodes_json TEXT, edges_json TEXT);
                 CREATE TABLE artifact_versions (content TEXT);
                 CREATE TABLE local_templates (content TEXT, params_json TEXT, defaults_json TEXT);
                 CREATE TABLE storage_cleanup_previews (preview_id TEXT, quarantined_hashes_json TEXT, reclaimable_bytes INTEGER, committed INTEGER, created_at INTEGER);",
            )
            .unwrap();
        let preview = preview_storage_cleanup(&dup_hash).unwrap();
        assert_eq!(preview.quarantined_hashes, vec!["same".to_string()]);
        assert_eq!(preview.reclaimable_bytes, 10);

        // Missing preview table surfaces insert error.
        let no_preview_table = Connection::open_in_memory().unwrap();
        no_preview_table
            .execute_batch(
                "CREATE TABLE assets (id TEXT, sha256 TEXT, size_bytes INTEGER, ref_count INTEGER);
                 CREATE TABLE project_assets (asset_id TEXT);
                 CREATE TABLE message_assets (asset_id TEXT);
                 CREATE TABLE source_snapshots (asset_id TEXT);
                 CREATE TABLE message_mentions (kind TEXT, target_id TEXT);
                 CREATE TABLE project_boards (nodes_json TEXT, edges_json TEXT);
                 CREATE TABLE artifact_versions (content TEXT);
                 CREATE TABLE local_templates (content TEXT, params_json TEXT, defaults_json TEXT);",
            )
            .unwrap();
        assert!(preview_storage_cleanup(&no_preview_table).is_err());
    }

    #[test]
    fn commit_cleanup_and_retention_surface_query_and_read_dir_errors() {
        // Missing preview table -> query_row error.
        let bare = Connection::open_in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("mc-storage-err-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(commit_storage_cleanup(&bare, &dir, "any").is_err());

        // Malformed asset row fails when collecting targets.
        let bad_targets = Connection::open_in_memory().unwrap();
        bad_targets
            .execute_batch(
                "CREATE TABLE storage_cleanup_previews (preview_id TEXT, quarantined_hashes_json TEXT, reclaimable_bytes INTEGER, committed INTEGER, created_at INTEGER);
                 INSERT INTO storage_cleanup_previews VALUES ('p', '[\"h\"]', 0, 0, 1);
                 CREATE TABLE assets (id TEXT, sha256 TEXT, relative_path TEXT, size_bytes BLOB, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a', 'h', 'a/1', x'ff', 0);",
            )
            .unwrap();
        assert!(commit_storage_cleanup(&bad_targets, &dir, "p").is_err());

        // Missing project_assets table fails the still-referenced query.
        let missing_ref_tables = Connection::open_in_memory().unwrap();
        missing_ref_tables
            .execute_batch(
                "CREATE TABLE storage_cleanup_previews (preview_id TEXT, quarantined_hashes_json TEXT, reclaimable_bytes INTEGER, committed INTEGER, created_at INTEGER);
                 INSERT INTO storage_cleanup_previews VALUES ('p', '[\"h\"]', 0, 0, 1);
                 CREATE TABLE assets (id TEXT, sha256 TEXT, relative_path TEXT, size_bytes INTEGER, ref_count INTEGER);
                 INSERT INTO assets VALUES ('a', 'h', 'a/1', 5, 0);",
            )
            .unwrap();
        assert!(commit_storage_cleanup(&missing_ref_tables, &dir, "p").is_err());

        // backup_dir exists but is a regular file -> read_dir error.
        let not_dir = dir.join("not-a-dir");
        std::fs::write(&not_dir, b"x").unwrap();
        let err = apply_backup_retention(
            &not_dir,
            &BackupRetentionPolicy {
                keep_latest: true,
                retention: 1,
            },
        )
        .unwrap_err();
        assert!(err.message.contains("读取备份目录失败"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
