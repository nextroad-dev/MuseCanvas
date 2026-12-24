//! Isolated backup inspection, validation, forward-migration rehearsal, and atomic restore
//! with guaranteed rollback on failure.

use crate::backup::archive::{atomic_replace_file, extract_zip_archive, ArchiveLimits};
use crate::backup::manifest::{
    is_valid_sha256_hex, sha256_file, validate_manifest, DB_ENTRY_PATH, MANIFEST_ENTRY_PATH,
};
use crate::backup::rollback::{
    apply_rollback_snapshot, capture_rollback_snapshot, create_isolated_staging_dir,
    clear_restore_journal, prune_snapshots, remove_sqlite_sidecars, replace_subdir_from,
    write_restore_journal, TempDirGuard,
};
use crate::backup::snapshot::{
    asset_file_prefix, check_sqlite_integrity, collect_counts, column_exists,
    normalize_artifact_file_paths, scrub_snapshot_db, table_exists,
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

    // Do not infer blob references from arbitrary JSON strings. Only explicitly
    // typed webapp manifests are traversed, including file-backed history.
    for version in crate::webapp::store::collect_version_manifests(conn, staging_root)? {
        crate::webapp::store::read_all(staging_root, &version.manifest)?;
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
            asset_file_prefix(&rel)?;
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
    normalize_artifact_file_paths(&migrated_conn)?;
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
    // Snapshot even an in-memory/fresh connection: crash recovery must always
    // have a durable previous state before replacing a multi-resource dataset.
    let rollback_dir = Some(capture_rollback_snapshot(conn_slot, data_dir, db_file_name, now_ms)?);
    write_restore_journal(data_dir, db_file_name, rollback_dir.as_ref().unwrap())?;

    // Step 3: Release OS file handles on the live SQLite file before atomic swap.
    let placeholder = Connection::open_in_memory()
        .map_err(|e| AppError::internal(format!("failed to create swap placeholder: {e}")))?;
    *conn_slot = placeholder;

    let swap_result: AppResult<Connection> = (|| {
        let tmp_db = data_dir.join(format!(".{db_file_name}.restore-tmp"));
        fs::copy(&staged.staged_db, &tmp_db)
            .map_err(|e| AppError::internal(format!("failed to stage restored DB: {e}")))?;
        fs::OpenOptions::new().write(true).open(&tmp_db).and_then(|f| f.sync_all())
            .map_err(|e| AppError::internal(format!("failed to sync restored DB: {e}")))?;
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
        replace_subdir_from(&staged_root.join("attachments/objects"), &data_dir.join("attachments/objects"))?;

        let reopened = db::open_without_recovery(&live_db_path)
            .map_err(|e| AppError::internal(format!("failed to reopen restored DB: {e}")))?;
        check_sqlite_integrity(&reopened)?;
        clear_restore_journal(data_dir)?;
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
                        let connection = db::open_without_recovery(&live_db_path).map_err(|e| {
                            AppError::internal(format!("failed to reopen rolled-back DB: {e}"))
                        })?;
                        clear_restore_journal(data_dir)?;
                        Ok(connection)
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

    use crate::backup::archive::{write_zip_archive, ArchiveSource};
    use crate::backup::manifest::{
        file_protection_note, sha256_bytes, BACKUP_FORMAT_VERSION, EXCLUDED_CATEGORIES,
    };
    use crate::contract::{BackupFileEntry, BackupManifest, AuthMode, NewProvider, Protocol};
    use serde_json::json;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-restore-{label}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest_bytes(schema_version: i64, files: Vec<BackupFileEntry>) -> Vec<u8> {
        serde_json::to_vec(&BackupManifest {
            format_version: BACKUP_FORMAT_VERSION,
            app_version: "0.0.2".into(),
            schema_version,
            created_at: 1,
            includes_private_history: true,
            file_protection_note: file_protection_note(),
            excluded_categories: EXCLUDED_CATEGORIES.iter().map(|s| (*s).to_owned()).collect(),
            counts: Default::default(),
            files,
        })
        .unwrap()
    }

    fn file_entry(rel: &str, bytes: &[u8]) -> BackupFileEntry {
        BackupFileEntry {
            relative_path: rel.into(),
            sha256: sha256_bytes(bytes),
            size_bytes: bytes.len() as u64,
        }
    }

    fn zip_with(dir: &std::path::Path, label: &str, entries: Vec<(&str, Vec<u8>)>) -> std::path::PathBuf {
        let path = dir.join(format!("{label}-{}.zip", uuid::Uuid::now_v7()));
        let mut map = std::collections::BTreeMap::new();
        for (name, bytes) in entries {
            map.insert(name.to_owned(), ArchiveSource::Bytes(bytes));
        }
        write_zip_archive(&path, &map, ArchiveLimits::default()).unwrap();
        path
    }

    fn valid_db_bytes(dir: &std::path::Path) -> Vec<u8> {
        let path = dir.join(format!("db-{}.sqlite", uuid::Uuid::now_v7()));
        let conn = db::open(&path).unwrap();
        drop(conn);
        fs::read(&path).unwrap()
    }

    #[test]
    fn sqlite_header_and_reconfigure_notices_cover_all_provider_kinds() {
        let root = temp_dir("header");
        let missing = root.join("missing");
        assert!(check_sqlite_header(&missing).is_err());
        let short = root.join("short");
        fs::write(&short, b"SQLite").unwrap();
        assert!(check_sqlite_header(&short).is_err());
        let wrong = root.join("wrong");
        fs::write(&wrong, [0u8; 16]).unwrap();
        assert!(check_sqlite_header(&wrong).is_err());
        let ok = root.join("ok");
        fs::write(&ok, SQLITE_MAGIC).unwrap();
        check_sqlite_header(&ok).unwrap();

        let conn = repo::test_conn();
        let api = repo::provider::create(&conn, &repo::provider::sample("API")).unwrap();
        let oauth = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OAuth".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://chatgpt.com/backend-api/codex".into(),
                preset_id: Some("openai-codex".into()),
                api_key: None,
                auth_mode: Some(AuthMode::CodexOAuth),
            },
        )
        .unwrap();
        let _ = api;
        let _ = oauth;
        let _ = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "TV")
            .unwrap();
        let _ = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Firecrawl,
                name: "FC".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: false,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        let _ = repo::fetch::create(
            &conn,
            &FetchProviderCreateInput {
                kind: FetchProviderKind::Jina,
                name: "Jina".into(),
                api_key: None,
                base_url: None,
                account_id: None,
                auth_optional: true,
                add_to_pipeline: false,
            },
        )
        .unwrap();
        repo::settings::set(
            &conn,
            "mcp.servers.v1",
            &json!([
                {"config": {"id": "s1", "name": "S1"}},
                {"config": {}},
                {"unexpected": true}
            ])
            .to_string(),
        )
        .unwrap();
        let notices = collect_reconfigure_notices(&conn).unwrap();
        assert_eq!(
            notices
                .iter()
                .filter(|n| n.kind == BackupReconfigureKind::ModelProvider)
                .count(),
            2
        );
        assert!(notices
            .iter()
            .any(|n| n.kind == BackupReconfigureKind::ModelProvider
                && n.message.contains("OAuth")));
        assert!(notices
            .iter()
            .any(|n| n.kind == BackupReconfigureKind::SearchProvider));
        assert_eq!(
            notices
                .iter()
                .filter(|n| n.kind == BackupReconfigureKind::FetchProvider)
                .count(),
            1
        );
        let mcp_notices: Vec<_> = notices
            .iter()
            .filter(|n| n.kind == BackupReconfigureKind::McpServer)
            .collect();
        assert_eq!(mcp_notices.len(), 3);
        assert!(mcp_notices.iter().any(|n| n.name == "MCP 服务" && n.id.is_empty()));

        // Malformed MCP JSON is ignored without dropping provider notices.
        repo::settings::set(&conn, "mcp.servers.v1", "not-json").unwrap();
        let without_mcp: Vec<_> = collect_reconfigure_notices(&conn)
            .unwrap()
            .into_iter()
            .filter(|n| n.kind == BackupReconfigureKind::McpServer)
            .collect();
        assert!(without_mcp.is_empty());

        // Legacy schema with providers lacking auth_mode falls back to api-key.
        let legacy = Connection::open_in_memory().unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE providers (id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER);
                 INSERT INTO providers VALUES ('old', 'Legacy', 1);",
            )
            .unwrap();
        let legacy_notices = collect_reconfigure_notices(&legacy).unwrap();
        assert_eq!(legacy_notices.len(), 1);
        assert!(legacy_notices[0].message.contains("API Key"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_referenced_files_covers_artifacts_assets_and_legacy_schema() {
        let root = temp_dir("verify");
        let stage = root.join("stage");
        fs::create_dir_all(stage.join("artifacts")).unwrap();
        fs::create_dir_all(stage.join("assets")).unwrap();
        fs::write(stage.join("artifacts/ok.md"), b"artifact-ok").unwrap();
        fs::write(stage.join("artifacts/bad.md"), b"artifact-bad").unwrap();
        fs::write(stage.join("assets/ok.txt"), b"asset-ok").unwrap();
        fs::write(stage.join("assets/bad.txt"), b"asset-bad").unwrap();

        let conn_with_artifact = || {
            let conn = repo::test_conn();
            let conv = repo::conversation::create(&conn, "c").unwrap();
            let doc = repo::artifact::create(
                &conn,
                &stage,
                &conv.id,
                crate::contract::ArtifactType::Markdown,
                "t",
                "inline",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (conn, doc.version_id)
        };
        let set_artifact = |conn: &Connection, version: &str, rel: &str, sha: &str| {
            conn.execute(
                "UPDATE artifact_versions SET content = NULL, file_path = ?1, sha256 = ?2 WHERE id = ?3",
                rusqlite::params![rel, sha, version],
            )
            .unwrap();
        };

        let (conn, version) = conn_with_artifact();
        set_artifact(&conn, &version, "artifacts/ok.md", &sha256_bytes(b"artifact-ok"));
        assert!(verify_referenced_files(&conn, &stage).unwrap().is_empty());

        let cases = [
            ("elsewhere/a.md", "outside artifacts", Some("artifact-ok")),
            ("artifacts/missing.md", "missing referenced artifact", None),
            ("artifacts/bad.md", "hash mismatch", Some("artifact-ok")),
        ];
        for (rel, needle, _) in cases {
            let (conn, version) = conn_with_artifact();
            set_artifact(&conn, &version, rel, &sha256_bytes(b"artifact-ok"));
            let err = verify_referenced_files(&conn, &stage).unwrap_err();
            assert!(err.message.contains(needle), "rel {rel} err {}", err.message);
        }
        // Hash matches empty expected => skipped hash check; valid file still accepted.
        let (conn, version) = conn_with_artifact();
        set_artifact(&conn, &version, "artifacts/ok.md", "");
        assert!(verify_referenced_files(&conn, &stage).unwrap().is_empty());

        let (conn, version) = conn_with_artifact();
        set_artifact(&conn, &version, "artifacts/ok.md", &sha256_bytes(b"artifact-ok"));
        let insert_asset = |conn: &Connection, id: &str, rel: &str, sha: &str, confirmed: i64| {
            conn.execute(
                "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, confirmed, created_at, updated_at)
                 VALUES (?1, ?2, 'n', 'text', 'text/plain', 1, ?3, 'parsed', ?4, 1, 1)",
                rusqlite::params![id, sha, rel, confirmed],
            )
            .unwrap();
        };
        insert_asset(&conn, "a1", "elsewhere/a.txt", "x1", 1);
        assert!(verify_referenced_files(&conn, &stage).unwrap_err().message.contains("outside assets"));
        conn.execute("DELETE FROM assets WHERE id = 'a1'", []).unwrap();
        insert_asset(&conn, "a2", "assets/missing.txt", "x2", 1);
        assert!(verify_referenced_files(&conn, &stage).unwrap_err().message.contains("missing referenced asset"));
        conn.execute("DELETE FROM assets WHERE id = 'a2'", []).unwrap();
        insert_asset(&conn, "a3", "assets/missing.txt", "x3", 0);
        let warnings = verify_referenced_files(&conn, &stage).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("已跳过"));
        conn.execute("DELETE FROM assets WHERE id = 'a3'", []).unwrap();
        insert_asset(&conn, "a4", "assets/bad.txt", &sha256_bytes(b"asset-ok"), 1);
        assert!(verify_referenced_files(&conn, &stage).unwrap_err().message.contains("hash mismatch"));
        conn.execute("DELETE FROM assets WHERE id = 'a4'", []).unwrap();
        insert_asset(&conn, "a5", "assets/ok.txt", &sha256_bytes(b"asset-ok"), 1);
        assert!(verify_referenced_files(&conn, &stage).unwrap().is_empty());

        // Legacy assets table without `confirmed` column uses literal 1.
        let legacy = Connection::open_in_memory().unwrap();
        legacy
            .execute_batch(&format!(
                "CREATE TABLE assets (relative_path TEXT, sha256 TEXT);
                 INSERT INTO assets VALUES ('assets/ok.txt', '{}');",
                sha256_bytes(b"asset-ok")
            ))
            .unwrap();
        assert!(verify_referenced_files(&legacy, &stage).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_validation_rejects_manifest_listing_and_schema_mismatch() {
        let root = temp_dir("stage");
        let db_bytes = valid_db_bytes(&root);

        // Missing manifest.
        let no_manifest = zip_with(&root, "no-manifest", vec![(DB_ENTRY_PATH, db_bytes.clone())]);
        assert!(inspect_backup(&no_manifest, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("missing manifest.json"));

        // Invalid manifest JSON.
        let bad_json = zip_with(
            &root,
            "bad-json",
            vec![
                (MANIFEST_ENTRY_PATH, b"{not json".to_vec()),
                (DB_ENTRY_PATH, db_bytes.clone()),
            ],
        );
        assert!(inspect_backup(&bad_json, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("invalid backup manifest JSON"));

        // Missing listed file.
        let manifest = manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &db_bytes), file_entry("artifacts/missing.md", b"x")]);
        let missing_listed = zip_with(
            &root,
            "missing-listed",
            vec![
                (MANIFEST_ENTRY_PATH, manifest),
                (DB_ENTRY_PATH, db_bytes.clone()),
            ],
        );
        assert!(inspect_backup(&missing_listed, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("missing listed file"));

        // Size mismatch and hash mismatch.
        let mut wrong_size = file_entry(DB_ENTRY_PATH, &db_bytes);
        wrong_size.size_bytes += 1;
        let size_zip = zip_with(
            &root,
            "size",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![wrong_size])),
                (DB_ENTRY_PATH, db_bytes.clone()),
            ],
        );
        assert!(inspect_backup(&size_zip, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("size mismatch"));
        let mut wrong_hash = file_entry(DB_ENTRY_PATH, &db_bytes);
        wrong_hash.sha256 = "a".repeat(64);
        let hash_zip = zip_with(
            &root,
            "hash",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![wrong_hash])),
                (DB_ENTRY_PATH, db_bytes.clone()),
            ],
        );
        assert!(inspect_backup(&hash_zip, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("SHA-256 mismatch"));

        // Unlisted extra file.
        let extra_zip = zip_with(
            &root,
            "extra",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &db_bytes)])),
                (DB_ENTRY_PATH, db_bytes.clone()),
                ("artifacts/extra.md", b"extra".to_vec()),
            ],
        );
        assert!(inspect_backup(&extra_zip, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("unlisted file"));

        // Invalid SQLite header inside listed db file.
        let fake_db = b"not a sqlite file at all".to_vec();
        let bad_db_zip = zip_with(
            &root,
            "bad-db",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &fake_db)])),
                (DB_ENTRY_PATH, fake_db),
            ],
        );
        assert!(inspect_backup(&bad_db_zip, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("not valid SQLite"));

        // Schema version mismatch between manifest and DB.
        let db_path = root.join("zero-version.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE t (x);").unwrap();
        }
        let zero_db = fs::read(&db_path).unwrap();
        let schema_zip = zip_with(
            &root,
            "schema",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &zero_db)])),
                (DB_ENTRY_PATH, zero_db),
            ],
        );
        assert!(inspect_backup(&schema_zip, 100, ArchiveLimits::default())
            .unwrap_err()
            .message
            .contains("schema version mismatch"));

        // Older schema (v1) passes validation and rehearses forward migrations with warning.
        let legacy_path = root.join("legacy-v1.sqlite");
        {
            let conn = Connection::open(&legacy_path).unwrap();
            conn.execute_batch(include_str!("../../migrations/0001_init.sql")).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        let legacy_db = fs::read(&legacy_path).unwrap();
        let legacy_zip = zip_with(
            &root,
            "legacy",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &legacy_db)])),
                (DB_ENTRY_PATH, legacy_db),
            ],
        );
        let preview = inspect_backup(&legacy_zip, crate::db::schema_version(&repo::test_conn()).unwrap(), ArchiveLimits::default()).unwrap();
        assert!(preview.migrations_needed);
        assert!(preview.warnings.iter().any(|w| w.contains("升级")));
        assert_eq!(preview.archive_path, legacy_zip.display().to_string());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_failure_branches_invalid_sha_fault_and_rollback() {
        let root = temp_dir("restore-fault");
        let db_bytes = valid_db_bytes(&root);
        let schema = crate::db::schema_version(&repo::test_conn()).unwrap();
        let archive = zip_with(
            &root,
            "valid",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(schema, vec![file_entry(DB_ENTRY_PATH, &db_bytes)])),
                (DB_ENTRY_PATH, db_bytes),
            ],
        );
        let (sha, _) = sha256_file(&archive).unwrap();

        let mut conn = Connection::open_in_memory().unwrap();
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        assert!(restore_backup_with_fault(
            &mut conn,
            &data_dir,
            "musecanvas.db",
            &archive,
            "not-a-sha",
            schema,
            1,
            ArchiveLimits::default(),
            SwapFaultInjection::None,
        )
        .unwrap_err()
        .message
        .contains("SHA-256 is invalid"));
        assert!(restore_backup_with_fault(
            &mut conn,
            &data_dir,
            "musecanvas.db",
            &archive,
            &"a".repeat(64),
            schema,
            1,
            ArchiveLimits::default(),
            SwapFaultInjection::None,
        )
        .unwrap_err()
        .message
        .contains("changed after preview"));

        // Data directory path is an existing file.
        let blocking = root.join("blocking");
        fs::write(&blocking, b"x").unwrap();
        assert!(restore_backup_confirmed(
            &mut conn,
            &blocking,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            1,
            ArchiveLimits::default(),
        )
        .is_err());

        // Fresh restores also preserve the previous connection for crash recovery.
        let fresh_dir = root.join("fresh");
        let fresh = restore_backup_confirmed(
            &mut conn,
            &fresh_dir,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            1,
            ArchiveLimits::default(),
        )
        .unwrap();
        assert!(Path::new(fresh.safety_backup_path.as_ref().unwrap()).join("musecanvas.db").is_file());

        // Restore with existing live DB + injected post-swap failure rolls back cleanly.
        let live_dir = root.join("live");
        fs::create_dir_all(&live_dir).unwrap();
        let live_db = live_dir.join("musecanvas.db");
        let mut live_conn = db::open(&live_db).unwrap();
        live_conn
            .execute(
                "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('keep', 'Keep', 1, 1)",
                [],
            )
            .unwrap();
        let err = restore_backup_with_fault(
            &mut live_conn,
            &live_dir,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            2,
            ArchiveLimits::default(),
            SwapFaultInjection::FailAfterStagingDb,
        )
        .unwrap_err();
        assert!(err.message.contains("rolled back cleanly"), "{}", err.message);
        let kept: i64 = live_conn
            .query_row("SELECT COUNT(*) FROM conversations WHERE id = 'keep'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);

        // A fresh destination rolls back to the captured empty connection.
        let fresh_fault_dir = root.join("fresh-fault");
        fs::create_dir_all(&fresh_fault_dir).unwrap();
        let mut empty_conn = Connection::open_in_memory().unwrap();
        let err = restore_backup_with_fault(
            &mut empty_conn,
            &fresh_fault_dir,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            3,
            ArchiveLimits::default(),
            SwapFaultInjection::FailAfterStagingDb,
        )
        .unwrap_err();
        assert!(err.message.contains("simulated swap failure"));
        assert!(fresh_fault_dir.join("musecanvas.db").exists());
        assert_eq!(empty_conn.query_row("SELECT count(*) FROM conversations", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reconfigure_and_referenced_file_queries_surface_malformed_rows_and_empty_schemas() {
        // Empty schema: all table_exists branches are false.
        let empty = Connection::open_in_memory().unwrap();
        assert!(collect_reconfigure_notices(&empty).unwrap().is_empty());
        let stage = temp_dir("verify-empty");
        assert!(verify_referenced_files(&empty, &stage).unwrap().is_empty());

        // Malformed provider tables surface row conversion errors instead of panicking.
        let bad_providers = Connection::open_in_memory().unwrap();
        bad_providers
            .execute_batch(
                "CREATE TABLE providers (id TEXT, name TEXT, auth_mode TEXT, created_at INTEGER);
                 INSERT INTO providers VALUES (NULL, 'p', 'api-key', 1);",
            )
            .unwrap();
        assert!(collect_reconfigure_notices(&bad_providers).is_err());

        let bad_search = Connection::open_in_memory().unwrap();
        bad_search
            .execute_batch(
                "CREATE TABLE search_providers (id TEXT, name TEXT, kind TEXT, created_at INTEGER);
                 INSERT INTO search_providers VALUES ('s', NULL, 'tavily', 1);",
            )
            .unwrap();
        assert!(collect_reconfigure_notices(&bad_search).is_err());

        let bad_fetch = Connection::open_in_memory().unwrap();
        bad_fetch
            .execute_batch(
                "CREATE TABLE fetch_providers (id TEXT, name TEXT, kind TEXT, auth_optional TEXT, created_at INTEGER);
                 INSERT INTO fetch_providers VALUES ('f', 'F', 'jina', 'not-int', 1);",
            )
            .unwrap();
        assert!(collect_reconfigure_notices(&bad_fetch).is_err());

        // Malformed artifact_versions/assets rows fail during collection.
        let bad_artifact = Connection::open_in_memory().unwrap();
        bad_artifact
            .execute_batch(
                "CREATE TABLE artifact_versions (file_path TEXT, sha256 BLOB);
                 INSERT INTO artifact_versions VALUES ('artifacts/a.md', x'ff');",
            )
            .unwrap();
        assert!(verify_referenced_files(&bad_artifact, &stage).is_err());

        let bad_assets = Connection::open_in_memory().unwrap();
        bad_assets
            .execute_batch(
                "CREATE TABLE assets (relative_path TEXT, sha256 BLOB, confirmed INTEGER);
                 INSERT INTO assets VALUES ('assets/a.txt', x'ff', 1);",
            )
            .unwrap();
        assert!(verify_referenced_files(&bad_assets, &stage).is_err());

        // Asset with a valid file but no expected hash exercises the skipped hash-check branch.
        let ok_asset = Connection::open_in_memory().unwrap();
        ok_asset
            .execute_batch(
                "CREATE TABLE assets (relative_path TEXT, sha256 TEXT, confirmed INTEGER);
                 INSERT INTO assets VALUES ('assets/ok.txt', NULL, 1);",
            )
            .unwrap();
        let stage_ok = temp_dir("verify-no-hash");
        fs::create_dir_all(stage_ok.join("assets")).unwrap();
        fs::write(stage_ok.join("assets/ok.txt"), b"ok").unwrap();
        assert!(verify_referenced_files(&ok_asset, &stage_ok).unwrap().is_empty());
        let _ = fs::remove_dir_all(&stage_ok);
        let _ = fs::remove_dir_all(&stage);
    }

    #[test]
    fn migration_failure_and_restore_stage_and_rollback_error_branches() {
        let root = temp_dir("errors");
        // A schema_version=1 database with no tables passes header/integrity checks but fails migration.
        let db_path = root.join("broken-v1.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        let db_bytes = fs::read(&db_path).unwrap();
        let broken_zip = zip_with(
            &root,
            "broken-v1",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(1, vec![file_entry(DB_ENTRY_PATH, &db_bytes)])),
                (DB_ENTRY_PATH, db_bytes.clone()),
            ],
        );
        let err = inspect_backup(&broken_zip, 100, ArchiveLimits::default()).unwrap_err();
        assert!(err.message.contains("failed forward migration"), "{}", err.message);

        // Valid archive for restore-stage failure tests.
        let valid_db = valid_db_bytes(&root);
        let schema = crate::db::schema_version(&repo::test_conn()).unwrap();
        let archive = zip_with(
            &root,
            "valid",
            vec![
                (MANIFEST_ENTRY_PATH, manifest_bytes(schema, vec![file_entry(DB_ENTRY_PATH, &valid_db)])),
                (DB_ENTRY_PATH, valid_db),
            ],
        );
        let (sha, _) = sha256_file(&archive).unwrap();

        // Pre-create the restore tmp DB path as a directory so copying the staged DB fails.
        let stage_fail_dir = root.join("stage-fail");
        fs::create_dir_all(stage_fail_dir.join(".musecanvas.db.restore-tmp")).unwrap();
        let mut conn = Connection::open_in_memory().unwrap();
        let err = restore_backup_confirmed(
            &mut conn,
            &stage_fail_dir,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            10,
            ArchiveLimits::default(),
        )
        .unwrap_err();
        assert!(err.message.contains("failed to stage restored DB"), "{}", err.message);

        // Rollback copy failure: pre-create rollback tmp path as a directory and inject swap fault.
        let rollback_fail_dir = root.join("rollback-fail");
        fs::create_dir_all(&rollback_fail_dir).unwrap();
        let live_db = rollback_fail_dir.join("musecanvas.db");
        let mut live_conn = db::open(&live_db).unwrap();
        live_conn
            .execute(
                "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('keep', 'Keep', 1, 1)",
                [],
            )
            .unwrap();
        fs::create_dir_all(rollback_fail_dir.join(".musecanvas.db.rollback-tmp")).unwrap();
        let err = restore_backup_with_fault(
            &mut live_conn,
            &rollback_fail_dir,
            "musecanvas.db",
            &archive,
            &sha,
            schema,
            11,
            ArchiveLimits::default(),
            SwapFaultInjection::FailAfterStagingDb,
        )
        .unwrap_err();
        assert!(err.message.contains("AND rollback encountered an error"), "{}", err.message);
        assert!(err.message.contains("rollback files retained at"));
        let _ = fs::remove_dir_all(&root);
    }
}
