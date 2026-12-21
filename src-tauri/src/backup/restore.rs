//! Isolated backup inspection, validation, forward-migration rehearsal, and atomic restore
//! with guaranteed rollback on failure.

use crate::backup::archive::{atomic_replace_file, extract_zip_archive, ArchiveLimits};
use crate::backup::manifest::{
    is_valid_sha256_hex, sha256_file, validate_manifest, DB_ENTRY_PATH, MANIFEST_ENTRY_PATH,
};
use crate::backup::rollback::{
    apply_rollback_snapshot, capture_rollback_snapshot, create_isolated_staging_dir,
    prune_snapshots, remove_sqlite_sidecars, replace_subdir_from, TempDirGuard,
};
use crate::backup::snapshot::{
    check_sqlite_integrity, collect_counts, column_exists, scrub_snapshot_db, table_exists,
};
use crate::contract::{
    AppError, AppResult, BackupCounts, BackupManifest, BackupPreview, BackupReconfigureKind,
    BackupReconfigureNotice, BackupRestoreResult,
};
use crate::db;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Number of pre-restore safety snapshots retained after a successful restore.
const ROLLBACK_SNAPSHOT_KEEP: usize = 3;

struct StagedBackup {
    _guard: TempDirGuard,
    staged_db: std::path::PathBuf,
    archive_sha256: String,
    manifest: BackupManifest,
    upgraded_schema_version: i64,
    counts: BackupCounts,
    reconfigure_notices: Vec<BackupReconfigureNotice>,
    warnings: Vec<String>,
}

fn check_sqlite_header(path: &Path) -> AppResult<()> {
    let mut f = fs::File::open(path)
        .map_err(|_| AppError::invalid("staged database file cannot be opened"))?;
    let mut header = [0u8; 16];
    f.read_exact(&mut header)
        .map_err(|_| AppError::invalid("staged database file is truncated"))?;
    if &header != SQLITE_MAGIC {
        return Err(AppError::invalid("staged database file is not valid SQLite"));
    }
    Ok(())
}

fn collect_reconfigure_notices(conn: &Connection) -> AppResult<Vec<BackupReconfigureNotice>> {
    let mut notices = Vec::new();

    if table_exists(conn, "providers")? {
        let has_auth_mode = column_exists(conn, "providers", "auth_mode")?;
        let sql = if has_auth_mode {
            "SELECT id, name, auth_mode FROM providers ORDER BY created_at ASC, id ASC"
        } else {
            "SELECT id, name, 'api-key' FROM providers ORDER BY created_at ASC, id ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, name, auth_mode) in rows {
            let message = if auth_mode == "codex-oauth" {
                "备份不包含 OAuth 令牌，恢复后需重新登录 ChatGPT / Codex 账号。".to_owned()
            } else {
                "备份不包含 API Key，恢复后请重新填写该厂商密钥。".to_owned()
            };
            notices.push(BackupReconfigureNotice {
                kind: BackupReconfigureKind::ModelProvider,
                id,
                name,
                message,
            });
        }
    }

    if table_exists(conn, "search_providers")? {
        let mut stmt = conn.prepare(
            "SELECT id, name, kind FROM search_providers ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, name, kind) in rows {
            notices.push(BackupReconfigureNotice {
                kind: BackupReconfigureKind::SearchProvider,
                id,
                name: format!("{name} ({kind})"),
                message: "备份不包含联网搜索 API Key；恢复后不会自动联网，请重新配置密钥。"
                    .to_owned(),
            });
        }
    }

    if table_exists(conn, "fetch_providers")? {
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, auth_optional FROM fetch_providers ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)? != 0,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, name, kind, auth_optional) in rows {
            if !auth_optional {
                notices.push(BackupReconfigureNotice {
                    kind: BackupReconfigureKind::FetchProvider,
                    id,
                    name: format!("{name} ({kind})"),
                    message: "备份不包含网页抓取 API Key / Token；恢复后请前往「工具与连接 → 网页抓取」重新配置密钥。"
                        .to_owned(),
                });
            }
        }
    }

    if table_exists(conn, "settings")? {
        if let Ok(raw) = conn.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key = 'mcp.servers.v1'",
            [],
            |r| r.get(0),
        ) {
            if let Ok(servers) = serde_json::from_str::<Vec<Value>>(&raw) {
                for srv in servers {
                    let cfg = srv.get("config");
                    let id = cfg
                        .and_then(|c| c.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let name = cfg
                        .and_then(|c| c.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("MCP 服务")
                        .to_owned();
                    notices.push(BackupReconfigureNotice {
                        kind: BackupReconfigureKind::McpServer,
                        id,
                        name,
                        message:
                            "恢复后不会自动启动 MCP 服务；如需使用请检查配置、补充凭据并手动连接。"
                                .to_owned(),
                    });
                }
            }
        }
    }

    Ok(notices)
}

fn verify_referenced_files(conn: &Connection, staging_root: &Path) -> AppResult<Vec<String>> {
    let mut warnings = Vec::new();

    if table_exists(conn, "artifact_versions")? {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT file_path, sha256 FROM artifact_versions
             WHERE file_path IS NOT NULL AND trim(file_path) <> ''",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (rel, expected_hash) in rows {
            if !rel.starts_with("artifacts/") {
                return Err(AppError::invalid(format!(
                    "backup database references artifact outside artifacts/: {rel}"
                )));
            }
            let path = staging_root.join(&rel);
            if !path.is_file() {
                return Err(AppError::invalid(format!(
                    "backup is missing referenced artifact file: {rel}"
                )));
            }
            if let Some(expected) = expected_hash.as_deref().filter(|s| !s.is_empty()) {
                let (actual, _) = sha256_file(&path)?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(AppError::invalid(format!(
                        "referenced artifact hash mismatch in backup: {rel}"
                    )));
                }
            }
        }
    }

    if table_exists(conn, "assets")? {
        let has_confirmed = column_exists(conn, "assets", "confirmed")?;
        let sql = if has_confirmed {
            "SELECT DISTINCT relative_path, sha256, confirmed FROM assets
             WHERE relative_path IS NOT NULL AND trim(relative_path) <> ''"
        } else {
            "SELECT DISTINCT relative_path, sha256, 1 FROM assets
             WHERE relative_path IS NOT NULL AND trim(relative_path) <> ''"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (rel, expected_hash, confirmed) in rows {
            if !rel.starts_with("assets/") {
                return Err(AppError::invalid(format!(
                    "backup database references asset outside assets/: {rel}"
                )));
            }
            let path = staging_root.join(&rel);
            if !path.is_file() {
                if confirmed != 0 {
                    return Err(AppError::invalid(format!(
                        "backup is missing referenced asset file: {rel}"
                    )));
                }
                warnings.push(format!("已跳过未确认临时资料：{rel}"));
                continue;
            }
            if let Some(expected) = expected_hash.as_deref().filter(|s| !s.is_empty()) {
                let (actual, _) = sha256_file(&path)?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(AppError::invalid(format!(
                        "referenced asset hash mismatch in backup: {rel}"
                    )));
                }
            }
        }
    }

    Ok(warnings)
}

fn stage_and_validate(
    archive_path: &Path,
    max_supported_schema: i64,
    limits: ArchiveLimits,
) -> AppResult<StagedBackup> {
    let (archive_sha256, _) = sha256_file(archive_path)?;
    let guard = create_isolated_staging_dir("mc-backup-stage")?;
    let extracted = extract_zip_archive(archive_path, guard.path(), limits)?;

    let extracted_set: HashSet<String> = extracted.iter().map(|e| e.path.clone()).collect();
    if !extracted_set.contains(MANIFEST_ENTRY_PATH) {
        return Err(AppError::invalid("backup archive is missing manifest.json"));
    }

    let manifest_path = guard.path().join(MANIFEST_ENTRY_PATH);
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|e| AppError::invalid(format!("failed to read backup manifest: {e}")))?;
    let manifest: BackupManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| AppError::invalid(format!("invalid backup manifest JSON: {e}")))?;
    validate_manifest(&manifest, max_supported_schema)?;

    // Reject unlisted extra entries or missing/mismatched listed entries.
    let mut expected_paths: HashSet<String> = HashSet::new();
    expected_paths.insert(MANIFEST_ENTRY_PATH.to_owned());
    for entry in &manifest.files {
        expected_paths.insert(entry.relative_path.clone());
        let file_path = guard.path().join(&entry.relative_path);
        if !file_path.is_file() {
            return Err(AppError::invalid(format!(
                "backup archive is missing listed file: {}",
                entry.relative_path
            )));
        }
        let (actual_hash, actual_size) = sha256_file(&file_path)?;
        if actual_size != entry.size_bytes {
            return Err(AppError::invalid(format!(
                "backup file size mismatch for {}",
                entry.relative_path
            )));
        }
        if !actual_hash.eq_ignore_ascii_case(&entry.sha256) {
            return Err(AppError::invalid(format!(
                "backup file SHA-256 mismatch for {}",
                entry.relative_path
            )));
        }
    }
    for path in &extracted_set {
        if !expected_paths.contains(path) {
            return Err(AppError::invalid(format!(
                "backup archive contains unlisted file: {path}"
            )));
        }
    }

    let staged_db = guard.path().join(DB_ENTRY_PATH);
    check_sqlite_header(&staged_db)?;

    // Pre-migration validation on the staged copy.
    {
        let pre_conn = Connection::open(&staged_db)
            .map_err(|e| AppError::invalid(format!("failed to open staged backup DB: {e}")))?;
        pre_conn.pragma_update(None, "foreign_keys", "ON")?;
        check_sqlite_integrity(&pre_conn)?;
        let actual_schema: i64 = pre_conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if actual_schema != manifest.schema_version {
            return Err(AppError::invalid(format!(
                "backup schema version mismatch: manifest says {}, database is {actual_schema}",
                manifest.schema_version
            )));
        }
        // Defensively scrub any verification evidence/caches smuggled into an imported archive.
        scrub_snapshot_db(&pre_conn)?;
    }

    // Rehearse forward migrations on the isolated staged copy.
    let migrated_conn = db::open(&staged_db)
        .map_err(|e| AppError::invalid(format!("backup database failed forward migration: {e}")))?;
    check_sqlite_integrity(&migrated_conn)?;
    let upgraded_schema_version = db::schema_version(&migrated_conn)
        .map_err(|e| AppError::internal(format!("failed to read upgraded schema version: {e}")))?;
    let mut warnings = verify_referenced_files(&migrated_conn, guard.path())?;
    if manifest.schema_version < upgraded_schema_version {
        warnings.push(format!(
            "备份架构将从 v{} 升级至 v{}（已在隔离目录预演通过）。",
            manifest.schema_version, upgraded_schema_version
        ));
    }
    let counts = collect_counts(&migrated_conn)?;
    let reconfigure_notices = collect_reconfigure_notices(&migrated_conn)?;
    migrated_conn.execute_batch("PRAGMA journal_mode = DELETE;")?;
    drop(migrated_conn);

    Ok(StagedBackup {
        _guard: guard,
        staged_db,
        archive_sha256,
        manifest,
        upgraded_schema_version,
        counts,
        reconfigure_notices,
        warnings,
    })
}

/// Validates a backup archive inside an isolated temporary directory and returns a preview
/// summary for explicit user confirmation. Never modifies the live database or credentials.
pub fn inspect_backup(
    archive_path: &Path,
    max_supported_schema: i64,
    limits: ArchiveLimits,
) -> AppResult<BackupPreview> {
    let staged = stage_and_validate(archive_path, max_supported_schema, limits)?;
    Ok(BackupPreview {
        archive_path: archive_path.display().to_string(),
        archive_sha256: staged.archive_sha256,
        migrations_needed: staged.manifest.schema_version < staged.upgraded_schema_version,
        manifest: staged.manifest,
        integrity_ok: true,
        foreign_keys_ok: true,
        warnings: staged.warnings,
        reconfigure_notices: staged.reconfigure_notices,
    })
}

/// Optional test hook allowing rollback tests to simulate a failure after rollback snapshot capture
/// and DB swap staging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapFaultInjection {
    None,
    FailAfterStagingDb,
}

/// Restores a validated backup archive into `data_dir`/`db_file_name`, replacing `conn_slot`
/// in-place so callers keep using the same `Arc<Mutex<Connection>>`.
///
/// Re-validates the archive and checks `expected_archive_sha256` against the previewed digest
/// to prevent TOCTOU tampering. Captures a rollback snapshot first and restores the original
/// files automatically if any swap or reopen step fails.
pub fn restore_backup_confirmed(
    conn_slot: &mut Connection,
    data_dir: &Path,
    db_file_name: &str,
    archive_path: &Path,
    expected_archive_sha256: &str,
    max_supported_schema: i64,
    now_ms: i64,
    limits: ArchiveLimits,
) -> AppResult<BackupRestoreResult> {
    restore_backup_with_fault(
        conn_slot,
        data_dir,
        db_file_name,
        archive_path,
        expected_archive_sha256,
        max_supported_schema,
        now_ms,
        limits,
        SwapFaultInjection::None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn restore_backup_with_fault(
    conn_slot: &mut Connection,
    data_dir: &Path,
    db_file_name: &str,
    archive_path: &Path,
    expected_archive_sha256: &str,
    max_supported_schema: i64,
    now_ms: i64,
    limits: ArchiveLimits,
    fault: SwapFaultInjection,
) -> AppResult<BackupRestoreResult> {
    if !is_valid_sha256_hex(expected_archive_sha256) {
        return Err(AppError::invalid("expected archive SHA-256 is invalid"));
    }

    // Step 1: Isolate, validate, verify hashes, and rehearse forward migrations BEFORE touching live DB.
    let staged = stage_and_validate(archive_path, max_supported_schema, limits)?;
    if !staged
        .archive_sha256
        .eq_ignore_ascii_case(expected_archive_sha256)
    {
        return Err(AppError::invalid(
            "backup archive changed after preview; please re-inspect before confirming restore",
        ));
    }

    // Step 2: Capture consistent rollback backup of current live state.
    fs::create_dir_all(data_dir)
        .map_err(|e| AppError::internal(format!("failed to ensure data dir: {e}")))?;
    let live_db_path = data_dir.join(db_file_name);
    let rollback_dir = if live_db_path.exists() {
        Some(capture_rollback_snapshot(conn_slot, data_dir, db_file_name, now_ms)?)
    } else {
        None
    };

    // Step 3: Release OS file handles on the live SQLite file before atomic swap.
    let placeholder = Connection::open_in_memory()
        .map_err(|e| AppError::internal(format!("failed to create swap placeholder: {e}")))?;
    *conn_slot = placeholder;

    let swap_result: AppResult<Connection> = (|| {
        let tmp_db = data_dir.join(format!(".{db_file_name}.restore-tmp"));
        fs::copy(&staged.staged_db, &tmp_db)
            .map_err(|e| AppError::internal(format!("failed to stage restored DB: {e}")))?;
        remove_sqlite_sidecars(&live_db_path);
        atomic_replace_file(&tmp_db, &live_db_path)?;

        if fault == SwapFaultInjection::FailAfterStagingDb {
            return Err(AppError::internal(
                "simulated swap failure after DB replacement",
            ));
        }

        let staged_root = staged._guard.path();
        replace_subdir_from(&staged_root.join("artifacts"), &data_dir.join("artifacts"))?;
        replace_subdir_from(&staged_root.join("assets"), &data_dir.join("assets"))?;

        let reopened = db::open(&live_db_path)
            .map_err(|e| AppError::internal(format!("failed to reopen restored DB: {e}")))?;
        check_sqlite_integrity(&reopened)?;
        Ok(reopened)
    })();

    match swap_result {
        Ok(reopened) => {
            // Only a confirmed successful restore prunes old safety snapshots; the just-captured
            // snapshot is among the newest retained ones and remains available via `safety_backup_path`.
            prune_snapshots(data_dir, ROLLBACK_SNAPSHOT_KEEP);
            *conn_slot = reopened;
            Ok(BackupRestoreResult {
                restored_from_path: archive_path.display().to_string(),
                safety_backup_path: rollback_dir.map(|p| p.display().to_string()),
                counts: staged.counts,
                schema_version: staged.upgraded_schema_version,
                reconfigure_notices: staged.reconfigure_notices,
                warnings: staged.warnings,
            })
        }
        Err(swap_err) => {
            if let Some(ref rb_dir) = rollback_dir {
                let rollback_ok = apply_rollback_snapshot(rb_dir, data_dir, db_file_name).and_then(
                    |()| {
                        db::open(&live_db_path).map_err(|e| {
                            AppError::internal(format!("failed to reopen rolled-back DB: {e}"))
                        })
                    },
                );
                match rollback_ok {
                    Ok(restored_old) => {
                        *conn_slot = restored_old;
                        Err(AppError::internal(format!(
                            "restore failed and rolled back cleanly to previous database: {}",
                            swap_err.message
                        )))
                    }
                    Err(rb_err) => Err(AppError::internal(format!(
                        "restore failed ({}) AND rollback encountered an error ({}); rollback files retained at {}",
                        swap_err.message,
                        rb_err.message,
                        rb_dir.display()
                    ))),
                }
            } else {
                let _ = fs::remove_file(&live_db_path);
                Err(swap_err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::snapshot::scrub_snapshot_db;
    use crate::contract::{FetchProviderCreateInput, FetchProviderKind, FetchTestStatus};
    use crate::repo;

    #[test]
    fn scrub_and_reconfigure_notices_cover_fetch_providers_safely() {
        let conn = repo::test_conn();
        let paid = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "Firecrawl Work".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: true,
            },
        )
        .unwrap();
        let _ = repo::fetch::record_test_result(&conn, &paid.id, FetchTestStatus::Error, Some("boom"))
            .unwrap();

        let _keyless = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Jina,
                name: "Jina Free".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: true,
            },
        )
        .unwrap();

        scrub_snapshot_db(&conn).unwrap();
        let after = repo::fetch::get(&conn, &paid.id).unwrap();
        assert_eq!(after.last_test_at, None);
        assert_eq!(after.last_test_status, None);
        assert_eq!(after.last_test_error, None);

        let notices = collect_reconfigure_notices(&conn).unwrap();
        let fetch_notices: Vec<_> = notices
            .iter()
            .filter(|n| n.kind == BackupReconfigureKind::FetchProvider)
            .collect();
        assert_eq!(fetch_notices.len(), 1);
        assert_eq!(fetch_notices[0].id, paid.id);
        assert!(fetch_notices[0].name.contains("Firecrawl Work"));
    }
}
