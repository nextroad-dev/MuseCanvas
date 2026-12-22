//! Consistent SQLite snapshot creation, secret/cache scrubbing, and backup archive export.

use crate::backup::archive::{
    validate_archive_rel_path, write_zip_archive_with_overwrite, ArchiveLimits, ArchiveSource,
};
use crate::backup::manifest::{
    file_protection_note, is_excluded_settings_key, sha256_file, BACKUP_FORMAT_VERSION,
    DB_ENTRY_PATH, EXCLUDED_CATEGORIES, MANIFEST_ENTRY_PATH,
};
use crate::backup::rollback::create_isolated_staging_dir;
use crate::contract::{
    AppError, AppResult, BackupCounts, BackupExportResult, BackupFileEntry, BackupManifest,
};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub fn table_exists(conn: &Connection, table_name: &str) -> AppResult<bool> {
    let exists: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table_name],
        |r| r.get(0),
    )?;
    Ok(exists != 0)
}

pub fn column_exists(conn: &Connection, table_name: &str, col_name: &str) -> AppResult<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table_name})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == col_name {
            return Ok(true);
        }
    }
    Ok(false)
}

fn count_table(conn: &Connection, table_name: &str) -> AppResult<u64> {
    if !table_exists(conn, table_name)? {
        return Ok(0);
    }
    let count: i64 =
        conn.query_row(&format!("SELECT COUNT(*) FROM {table_name}"), [], |r| r.get(0))?;
    Ok(u64::try_from(count.max(0)).unwrap_or(0))
}

pub fn collect_counts(conn: &Connection) -> AppResult<BackupCounts> {
    Ok(BackupCounts {
        projects: count_table(conn, "projects")?,
        conversations: count_table(conn, "conversations")?,
        messages: count_table(conn, "messages")?,
        artifacts: count_table(conn, "artifacts")?,
        artifact_versions: count_table(conn, "artifact_versions")?,
        assets: count_table(conn, "assets")?,
        research_runs: count_table(conn, "research_runs")?,
        search_batches: count_table(conn, "search_batches")?,
        source_snapshots: count_table(conn, "source_snapshots")?,
        search_providers: count_table(conn, "search_providers")?,
    })
}

pub fn check_sqlite_integrity(conn: &Connection) -> AppResult<()> {
    let mut stmt = conn.prepare("PRAGMA integrity_check")?;
    let messages = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if messages.len() != 1 || messages[0] != "ok" {
        return Err(AppError::invalid(format!(
            "SQLite integrity check failed: {}",
            messages.join("; ")
        )));
    }
    drop(stmt);

    let mut fk_stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let first_fk: Option<String> = fk_stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .next()
        .transpose()?;
    if let Some(table) = first_fk {
        return Err(AppError::invalid(format!(
            "SQLite foreign key check failed on table {table}"
        )));
    }
    Ok(())
}

/// Scrubs credentials metadata, capability verification evidence, rebuildable caches,
/// runtime statuses, and excluded settings keys from an isolated snapshot DB copy.
/// Never runs against the live database.
pub fn scrub_snapshot_db(conn: &Connection) -> AppResult<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;

    if table_exists(conn, "smart_settings")? { conn.execute("UPDATE smart_settings SET enabled=0", [])?; }
    for table in [
        "eligible_users", "learning_queue", "memory_changes",
        "memory_proposals",
        "user_memories",
        "model_capability_evidence",
        "model_capability_cache",
        "model_capability_catalog",
        "model_sync_state",
    ] {
        if table_exists(conn, table)? {
            conn.execute(&format!("DELETE FROM {table}"), [])?;
        }
    }

    if table_exists(conn, "providers")? && column_exists(conn, "providers", "account_meta")? {
        conn.execute("UPDATE providers SET account_meta = NULL", [])?;
    }

    if table_exists(conn, "search_providers")? {
        conn.execute(
            "UPDATE search_providers
             SET last_test_at = NULL, last_test_status = NULL, last_test_error = NULL",
            [],
        )?;
    }

    if table_exists(conn, "fetch_providers")? {
        conn.execute(
            "UPDATE fetch_providers
             SET last_test_at = NULL, last_test_status = NULL, last_test_error = NULL",
            [],
        )?;
    }

    if table_exists(conn, "settings")? {
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        for (key, value) in rows {
            if is_excluded_settings_key(&key) {
                conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
                continue;
            }
            // Strip ephemeral runtime MCP state and ensure env var list contains names only.
            if key == "mcp.servers.v1" {
                if let Ok(mut servers) = serde_json::from_str::<Vec<Value>>(&value) {
                    let mut changed = false;
                    for srv in &mut servers {
                        if let Some(obj) = srv.as_object_mut() {
                            if obj.get("statusMessage").is_some_and(|v| !v.is_null()) {
                                obj.insert("statusMessage".to_owned(), Value::Null);
                                changed = true;
                            }
                            if let Some(cfg) = obj.get_mut("config").and_then(Value::as_object_mut)
                            {
                                if let Some(env_list) = cfg
                                    .get_mut("environmentVariables")
                                    .and_then(Value::as_array_mut)
                                {
                                    let before = env_list.len();
                                    env_list.retain(|item| {
                                        item.as_str()
                                            .is_some_and(|s| !s.is_empty() && !s.contains('='))
                                    });
                                    if env_list.len() != before {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    if changed {
                        let cleaned = serde_json::to_string(&servers)?;
                        conn.execute(
                            "UPDATE settings SET value = ?2 WHERE key = ?1",
                            rusqlite::params![key, cleaned],
                        )?;
                    }
                }
            }
        }
    }

    // Remove unconfirmed temporary assets that are not referenced anywhere.
    if table_exists(conn, "assets")? && column_exists(conn, "assets", "confirmed")? {
        let mut cond = vec!["confirmed = 0".to_owned()];
        if table_exists(conn, "message_assets")? {
            cond.push(
                "NOT EXISTS (SELECT 1 FROM message_assets m WHERE m.asset_id = assets.id)"
                    .to_owned(),
            );
        }
        if table_exists(conn, "project_assets")? {
            cond.push(
                "NOT EXISTS (SELECT 1 FROM project_assets p WHERE p.asset_id = assets.id)"
                    .to_owned(),
            );
        }
        if table_exists(conn, "source_snapshots")? {
            cond.push(
                "NOT EXISTS (SELECT 1 FROM source_snapshots s WHERE s.asset_id = assets.id)"
                    .to_owned(),
            );
        }
        conn.execute(
            &format!("DELETE FROM assets WHERE {}", cond.join(" AND ")),
            [],
        )?;
    }

    // Switch snapshot to single-file rollback journal and VACUUM so scrubbed pages are cleared.
    conn.execute_batch("PRAGMA journal_mode = DELETE; VACUUM;")?;
    Ok(())
}

pub fn resolve_data_rel_file(
    data_dir: &Path,
    expected_prefix: &str,
    rel: &str,
) -> AppResult<PathBuf> {
    let normalized = validate_archive_rel_path(rel)?;
    if !normalized.starts_with(expected_prefix) {
        return Err(AppError::invalid(format!(
            "referenced file path must reside under {expected_prefix}: {normalized}"
        )));
    }
    let rel_path = Path::new(&normalized);
    if rel_path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(AppError::invalid(format!(
            "referenced file path is unsafe: {normalized}"
        )));
    }
    let root = fs::canonicalize(data_dir)
        .map_err(|e| AppError::internal(format!("data directory unavailable: {e}")))?;
    let joined = root.join(rel_path);
    let meta = fs::symlink_metadata(&joined)
        .map_err(|_| AppError::invalid(format!("referenced file is missing: {normalized}")))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(AppError::invalid(format!(
            "referenced file must be a regular non-symlink file: {normalized}"
        )));
    }
    let canon = fs::canonicalize(&joined).map_err(|_| {
        AppError::invalid(format!("referenced file cannot be resolved: {normalized}"))
    })?;
    if !canon.starts_with(&root) {
        return Err(AppError::invalid(format!(
            "referenced file escapes data directory: {normalized}"
        )));
    }
    Ok(canon)
}

/// Validates export destination path to avoid overwriting the live DB file, silently
/// replacing an existing file, or using unsafe paths.
pub fn validate_export_destination(
    destination: &Path,
    data_dir: &Path,
    allow_overwrite: bool,
) -> AppResult<()> {
    if destination.as_os_str().is_empty() {
        return Err(AppError::invalid("请选择备份保存路径"));
    }
    if let Some(raw) = destination.to_str() {
        if raw.contains('\0') {
            return Err(AppError::invalid("备份保存路径包含非法字符"));
        }
    }
    if destination
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(AppError::invalid("备份保存路径不允许包含 .."));
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AppError::invalid("请选择包含目录的完整保存路径"))?;
    if let Ok(meta) = fs::symlink_metadata(destination) {
        if meta.file_type().is_symlink() {
            return Err(AppError::invalid("备份保存路径不能是符号链接"));
        }
        if meta.is_dir() {
            return Err(AppError::invalid("备份保存路径不能是文件夹"));
        }
        if !allow_overwrite {
            return Err(AppError::invalid(
                "目标文件已存在，请确认覆盖或更改文件名",
            ));
        }
    }
    if parent.exists() {
        let canon_parent = fs::canonicalize(parent).ok();
        let canon_data = fs::canonicalize(data_dir).ok();
        if let (Some(cp), Some(cd)) = (canon_parent, canon_data) {
            if cp == cd {
                if let Some(name) = destination.file_name().and_then(|n| n.to_str()) {
                    if name.eq_ignore_ascii_case("musecanvas.db")
                        || name.eq_ignore_ascii_case("musecanvas.db-wal")
                        || name.eq_ignore_ascii_case("musecanvas.db-shm")
                    {
                        return Err(AppError::invalid(
                            "备份不能覆盖正在使用的数据库文件",
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Exports a consistent, scrubbed backup archive containing the SQLite snapshot, referenced
/// artifact files, confirmed referenced asset files, and a verified `manifest.json`.
/// Refuses to overwrite an existing file silently.
pub fn export_backup(
    live_conn: &Connection,
    data_dir: &Path,
    destination: &Path,
    now_ms: i64,
    app_version: &str,
    limits: ArchiveLimits,
) -> AppResult<BackupExportResult> {
    export_backup_with_overwrite(live_conn, data_dir, destination, now_ms, app_version, limits, false)
}

/// Variant of `export_backup` that allows overwriting an existing file only when the user
/// has explicitly confirmed replacement.
pub fn export_backup_with_overwrite(
    live_conn: &Connection,
    data_dir: &Path,
    destination: &Path,
    now_ms: i64,
    app_version: &str,
    limits: ArchiveLimits,
    allow_overwrite: bool,
) -> AppResult<BackupExportResult> {
    validate_export_destination(destination, data_dir, allow_overwrite)?;

    let stage = create_isolated_staging_dir("mc-backup-export")?;
    let snap_db_path = stage.path().join("musecanvas.db");
    let snap_db_str = snap_db_path
        .to_str()
        .ok_or_else(|| AppError::invalid("temp snapshot path is not valid UTF-8"))?;

    // Consistent WAL-safe snapshot without copying live `-wal`/`-shm` directly.
    live_conn
        .execute("VACUUM INTO ?1", [snap_db_str])
        .map_err(|e| AppError::internal(format!("failed to create consistent DB snapshot: {e}")))?;

    let snap_conn = Connection::open(&snap_db_path)
        .map_err(|e| AppError::internal(format!("failed to open snapshot DB: {e}")))?;
    scrub_snapshot_db(&snap_conn)?;
    check_sqlite_integrity(&snap_conn)?;
    let schema_version: i64 = snap_conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let counts = collect_counts(&snap_conn)?;

    let mut entries: BTreeMap<String, ArchiveSource> = BTreeMap::new();
    let mut manifest_files: Vec<BackupFileEntry> = Vec::new();

    // Referenced artifact files (verify stored SHA-256).
    if table_exists(&snap_conn, "artifact_versions")? {
        let mut stmt = snap_conn.prepare(
            "SELECT DISTINCT file_path, sha256 FROM artifact_versions
             WHERE file_path IS NOT NULL AND trim(file_path) <> ''
             ORDER BY file_path ASC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        for (rel, expected_hash) in rows {
            let full = resolve_data_rel_file(data_dir, "artifacts/", &rel)?;
            let (actual_hash, size_bytes) = sha256_file(&full)?;
            if let Some(expected) = expected_hash.as_deref().filter(|s| !s.is_empty()) {
                if !actual_hash.eq_ignore_ascii_case(expected) {
                    return Err(AppError::invalid(format!(
                        "artifact file hash mismatch during backup export: {rel}"
                    )));
                }
            }
            if !entries.contains_key(&rel) {
                manifest_files.push(BackupFileEntry {
                    relative_path: rel.clone(),
                    sha256: actual_hash,
                    size_bytes,
                });
                entries.insert(rel, ArchiveSource::File(full));
            }
        }
    }

    // Confirmed referenced asset files (verify stored SHA-256).
    if table_exists(&snap_conn, "assets")? {
        let mut stmt = snap_conn.prepare(
            "SELECT DISTINCT relative_path, sha256 FROM assets
             WHERE relative_path IS NOT NULL AND trim(relative_path) <> '' AND confirmed = 1
             ORDER BY relative_path ASC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        for (rel, expected_hash) in rows {
            let full = resolve_data_rel_file(data_dir, "assets/", &rel)?;
            let (actual_hash, size_bytes) = sha256_file(&full)?;
            if let Some(expected) = expected_hash.as_deref().filter(|s| !s.is_empty()) {
                if !actual_hash.eq_ignore_ascii_case(expected) {
                    return Err(AppError::invalid(format!(
                        "asset file hash mismatch during backup export: {rel}"
                    )));
                }
            }
            if !entries.contains_key(&rel) {
                manifest_files.push(BackupFileEntry {
                    relative_path: rel.clone(),
                    sha256: actual_hash,
                    size_bytes,
                });
                entries.insert(rel, ArchiveSource::File(full));
            }
        }
    }

    drop(snap_conn);
    let (db_sha256, db_size) = sha256_file(&snap_db_path)?;
    manifest_files.push(BackupFileEntry {
        relative_path: DB_ENTRY_PATH.to_owned(),
        sha256: db_sha256,
        size_bytes: db_size,
    });
    manifest_files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    entries.insert(DB_ENTRY_PATH.to_owned(), ArchiveSource::File(snap_db_path));

    let manifest = BackupManifest {
        format_version: BACKUP_FORMAT_VERSION,
        app_version: app_version.to_owned(),
        schema_version,
        created_at: now_ms,
        includes_private_history: true,
        file_protection_note: file_protection_note(),
        excluded_categories: EXCLUDED_CATEGORIES
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        counts,
        files: manifest_files,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    if manifest_bytes.len() as u64 > limits.max_manifest_bytes {
        return Err(AppError::invalid("backup manifest exceeds size limit"));
    }
    entries.insert(
        MANIFEST_ENTRY_PATH.to_owned(),
        ArchiveSource::Bytes(manifest_bytes),
    );

    write_zip_archive_with_overwrite(destination, &entries, limits, allow_overwrite)?;
    let (archive_sha256, archive_size_bytes) = sha256_file(destination)?;

    Ok(BackupExportResult {
        path: destination.display().to_string(),
        size_bytes: archive_size_bytes,
        sha256: archive_sha256,
        manifest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        AssetKind, AssetParseStatus, FetchProviderCreateInput, FetchProviderKind,
        FetchTestStatus, SearchProviderKind, SearchTestStatus,
    };
    use crate::repo;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-snapshot-{label}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn counts_metadata_integrity_and_scrub_cover_all_branches() {
        let conn = repo::test_conn();
        assert!(table_exists(&conn, "conversations").unwrap());
        assert!(!table_exists(&conn, "no_such_table").unwrap());
        assert!(column_exists(&conn, "providers", "base_url").unwrap());
        assert!(!column_exists(&conn, "providers", "no_such_col").unwrap());
        assert_eq!(count_table(&conn, "no_such_table").unwrap(), 0);
        let counts = collect_counts(&conn).unwrap();
        assert_eq!(counts.conversations, 0);
        check_sqlite_integrity(&conn).unwrap();

        // Foreign key violation triggers an integrity error.
        let bad_fk = repo::test_conn();
        bad_fk
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 CREATE TABLE fk_child (id TEXT PRIMARY KEY, parent_id TEXT REFERENCES conversations(id));
                 INSERT INTO fk_child VALUES ('x', 'missing-parent');
                 PRAGMA foreign_keys = ON;",
            )
            .unwrap();
        let err = check_sqlite_integrity(&bad_fk).unwrap_err();
        assert!(err.message.contains("foreign key check failed"));

        // Scrub covers provider/search/fetch metadata, excluded settings, MCP cleanup, and assets.
        let provider = repo::provider::create(&conn, &repo::provider::sample("P")).unwrap();
        let _ = repo::provider::set_account_meta(
            &conn,
            &provider.id,
            Some(&crate::contract::AccountMeta {
                email: Some("a@b.com".into()),
                plan_type: None,
                account_id: Some("acct".into()),
                expires_at: None,
            }),
        )
        .unwrap();
        let search = repo::search::create(&conn, SearchProviderKind::Tavily, "S").unwrap();
        repo::search::record_test_result(&conn, &search.id, SearchTestStatus::Error, Some("x"))
            .unwrap();
        let fetch = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "F".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        repo::fetch::record_test_result(&conn, &fetch.id, FetchTestStatus::Error, Some("x"))
            .unwrap();
        repo::settings::set(&conn, "secret.api", "do-not-copy").unwrap();
        repo::settings::set(
            &conn,
            "mcp.servers.v1",
            &serde_json::json!([
                {
                    "statusMessage": "running",
                    "config": {
                        "id": "s1",
                        "name": "S1",
                        "environmentVariables": ["OK", "BAD=SECRET", ""]
                    }
                },
                {"config": {"id": "s2", "name": "S2"}},
                "not-an-object"
            ])
            .to_string(),
        )
        .unwrap();
        repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: &"c".repeat(64),
                original_name: "orphan.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 1,
                relative_path: "assets/orphan.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .unwrap();
        repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: &"d".repeat(64),
                original_name: "kept.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 1,
                relative_path: "assets/kept.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();

        scrub_snapshot_db(&conn).unwrap();
        assert_eq!(
            repo::settings::get(&conn, "secret.api").unwrap(),
            None
        );
        let mcp_raw = repo::settings::get(&conn, "mcp.servers.v1")
            .unwrap()
            .unwrap();
        let mcp: serde_json::Value = serde_json::from_str(&mcp_raw).unwrap();
        assert!(mcp[0]["statusMessage"].is_null());
        assert_eq!(mcp[0]["config"]["environmentVariables"], serde_json::json!(["OK"]));
        assert_eq!(
            repo::provider::get(&conn, &provider.id).unwrap().account_meta,
            None
        );
        let after_search = repo::search::get(&conn, &search.id).unwrap();
        assert_eq!(after_search.last_test_at, None);
        let after_fetch = repo::fetch::get(&conn, &fetch.id).unwrap();
        assert_eq!(after_fetch.last_test_at, None);
        let remaining_assets: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining_assets, 1);

        // Second scrub with cleaned MCP JSON and no changes leaves data intact.
        scrub_snapshot_db(&conn).unwrap();
        // Malformed MCP JSON is left untouched without error.
        repo::settings::set(&conn, "mcp.servers.v1", "not-json").unwrap();
        scrub_snapshot_db(&conn).unwrap();
        assert_eq!(
            repo::settings::get(&conn, "mcp.servers.v1").unwrap().as_deref(),
            Some("not-json")
        );
    }

    #[test]
    fn resolve_data_rel_file_and_export_destination_validate_safely() {
        let root = temp_dir("paths");
        let data_dir = root.join("data");
        let artifacts = data_dir.join("artifacts");
        let assets = data_dir.join("assets");
        fs::create_dir_all(&artifacts).unwrap();
        fs::create_dir_all(&assets).unwrap();
        fs::write(artifacts.join("a.txt"), b"hello").unwrap();
        fs::create_dir_all(artifacts.join("dir")).unwrap();

        let resolved = resolve_data_rel_file(&data_dir, "artifacts/", "artifacts/a.txt").unwrap();
        assert!(resolved.ends_with("a.txt"));
        assert!(resolve_data_rel_file(&data_dir, "artifacts/", "assets/x.txt").is_err());
        assert!(resolve_data_rel_file(&root.join("missing-dir"), "artifacts/", "artifacts/a.txt").is_err());
        assert!(resolve_data_rel_file(&data_dir, "artifacts/", "artifacts/missing.txt").is_err());
        assert!(resolve_data_rel_file(&data_dir, "artifacts/", "artifacts/dir").is_err());

        // validate_export_destination branches.
        assert!(validate_export_destination(Path::new(""), &data_dir, false).is_err());
        assert!(validate_export_destination(Path::new("a\0b.zip"), &data_dir, false).is_err());
        assert!(validate_export_destination(Path::new("dir/../b.zip"), &data_dir, false).is_err());
        assert!(validate_export_destination(Path::new("file.zip"), &data_dir, false).is_err());
        let dir_target = root.join("existing-dir");
        fs::create_dir_all(&dir_target).unwrap();
        assert!(validate_export_destination(&dir_target, &data_dir, false).is_err());

        let existing = root.join("existing.zip");
        fs::write(&existing, b"x").unwrap();
        assert!(validate_export_destination(&existing, &data_dir, false).is_err());
        assert!(validate_export_destination(&existing, &data_dir, true).is_ok());

        for name in ["musecanvas.db", "MuseCanvas.db-wal", "musecanvas.db-shm"] {
            let db_dest = data_dir.join(name);
            assert!(
                validate_export_destination(&db_dest, &data_dir, true).is_err(),
                "should reject {name}"
            );
        }
        let sibling = data_dir.join("backup.zip");
        validate_export_destination(&sibling, &data_dir, false).unwrap();
        validate_export_destination(&root.join("outside.zip"), &data_dir, false).unwrap();
        let _ = fs::remove_dir_all(&root);
    }
}
