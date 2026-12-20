//! Isolated upgrade, backup, restore, corruption-rejection, and rollback verification tests.
//!
//! Strictly uses temporary directories (including CJK/space paths). Never touches the real user
//! database, OS Credential Manager, or external APIs.

use musecanvas_lib::backup::archive::{
    extract_zip_archive, write_zip_archive, ArchiveLimits, ArchiveSource,
};
use musecanvas_lib::backup::manifest::sha256_bytes;
use musecanvas_lib::backup::{
    export_backup, export_backup_with_overwrite, inspect_backup, restore_backup_confirmed,
    restore_backup_with_fault, SwapFaultInjection, DB_ENTRY_PATH, MANIFEST_ENTRY_PATH,
};
use musecanvas_lib::contract::BackupReconfigureKind;
use musecanvas_lib::db;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_root(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mc-ubr-{label}-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn load_migration_sqls() -> Vec<String> {
    let mig_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&mig_dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("sql"))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
        .into_iter()
        .map(|(_, path)| fs::read_to_string(path).unwrap())
        .collect()
}

fn apply_migrations_up_to(db_path: &Path, target_version: usize) -> Connection {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut conn = Connection::open(db_path).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .unwrap();
    let migrations = load_migration_sqls();
    assert!(target_version <= migrations.len());
    for (i, sql) in migrations.iter().enumerate().take(target_version) {
        let toggle_fk = sql.contains("-- requires-foreign-keys-off");
        if toggle_fk {
            conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        }
        let tx = conn.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        tx.pragma_update(None, "user_version", (i + 1) as i64)
            .unwrap();
        tx.commit().unwrap();
        if toggle_fk {
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        }
    }
    conn
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    let exists: i64 = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [name],
            |r| r.get(0),
        )
        .unwrap();
    exists != 0
}

fn latest_version() -> i64 {
    load_migration_sqls().len() as i64
}

fn seed_legacy_v4(data_dir: &Path) -> PathBuf {
    let db_path = data_dir.join("musecanvas.db");
    let conn = apply_migrations_up_to(&db_path, 4);
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('conv-v4', 'V4 独立会话', 10, 10)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES ('msg-v4', 'conv-v4', 'user', 'Legacy v4 hello', 11)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES ('art-v4', 'conv-v4', 'markdown', 'V4 Notes', 'ver-v4-1', 12, 12)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, created_at)
         VALUES ('ver-v4-1', 'art-v4', 'user', '# V4', ?1, 12)",
        [sha256_bytes(b"# V4")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('tools.allowed', '[\"artifact.read\"]')",
        [],
    )
    .unwrap();
    drop(conn);
    db_path
}

fn seed_legacy_v6(data_dir: &Path) -> PathBuf {
    let db_path = data_dir.join("musecanvas.db");
    let conn = apply_migrations_up_to(&db_path, 6);
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('conv-v6', 'V6 独立会话', 20, 20)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES ('art-v6', 'conv-v6', 'code', 'V6 Code', 'ver-v6-1', 21, 21)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, language, content, sha256, created_at)
         VALUES ('ver-v6-1', 'art-v6', 'agent', 'rust', 'fn main() {}', ?1, 21)",
        [sha256_bytes(b"fn main() {}")],
    )
    .unwrap();
    drop(conn);
    db_path
}

fn seed_legacy_v7(data_dir: &Path) -> PathBuf {
    let db_path = data_dir.join("musecanvas.db");
    let conn = apply_migrations_up_to(&db_path, 7);
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('conv-v7', 'V7 组合页会话', 30, 30)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES ('art-v7', 'conv-v7', 'composition', 'V7 Report', 'ver-v7-1', 31, 31)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, title, created_at)
         VALUES ('ver-v7-1', 'art-v7', 'agent', '{}', ?1, 'V7 Report', 31)",
        [sha256_bytes(b"{}")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('web.search.enabled', 'false')",
        [],
    )
    .unwrap();
    drop(conn);
    db_path
}

fn seed_legacy_v8(data_dir: &Path) -> PathBuf {
    let db_path = data_dir.join("musecanvas.db");
    let conn = apply_migrations_up_to(&db_path, 8);
    let art_dir = data_dir.join("artifacts");
    fs::create_dir_all(&art_dir).unwrap();
    let v2_bytes = "Large v2 中文报告内容\n".repeat(40);
    let v2_hash = sha256_bytes(v2_bytes.as_bytes());
    fs::write(art_dir.join("ver-v8-2.md"), v2_bytes.as_bytes()).unwrap();
    // Stray temp file MUST NOT enter backup archive
    fs::write(art_dir.join(".stray.tmp"), b"temp-junk").unwrap();

    conn.execute(
        "INSERT INTO providers (id, preset_id, name, protocol, base_url, enabled, auth_mode, account_meta, created_at)
         VALUES
           ('prov-openai', 'openai', 'OpenAI API', 'openai-responses', 'https://api.openai.com/v1', 1, 'api-key', NULL, 100),
           ('prov-codex', 'openai-codex', 'ChatGPT Codex', 'openai-responses', 'https://chatgpt.com/backend-api/codex', 1, 'codex-oauth', '{\"email\":\"secret@example.com\",\"accountId\":\"acct_private_123\"}', 101)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO search_providers (id, kind, name, revision, credential_ref, last_test_at, last_test_status, last_test_error, created_at, updated_at)
         VALUES
           ('sp-exa', 'exa', 'Exa Primary', 2, 'musecanvas:search:exa:sp-exa', 500, 'ok', NULL, 100, 100),
           ('sp-tavily-legacy', 'tavily', 'Legacy Tavily', 1, 'musecanvas:search:tavily:legacy', 400, 'authFailed', 'old err', 90, 90)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('conv-v8', 'V8 季度复盘', 100, 200)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, sources, created_at)
         VALUES ('msg-v8-1', 'conv-v8', 'assistant', '季度总结 [A1]', '[{\"id\":\"A1\",\"title\":\"旧 Tavily 来源\",\"url\":\"https://example.org/r\",\"snippet\":\"摘要\",\"publishedAt\":null,\"retrievedAt\":150,\"providerId\":\"sp-tavily-legacy\",\"providerName\":\"Legacy Tavily\",\"query\":\"q\"}]', 150)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES ('art-v8', 'conv-v8', 'markdown', '经营复盘', 'ver-v8-2', 120, 160)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, parent_id, source, content, file_path, sha256, title, change_summary, created_at)
         VALUES
           ('ver-v8-1', 'art-v8', NULL, 'agent', '# v1', NULL, ?1, '经营复盘 v1', 'initial', 120),
           ('ver-v8-2', 'art-v8', 'ver-v8-1', 'user', NULL, 'artifacts/ver-v8-2.md', ?2, '经营复盘 v2', 'expanded', 160)",
        rusqlite::params![sha256_bytes(b"# v1"), v2_hash],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO model_capability_cache (provider_id, endpoint, protocol, auth_mode, account_id, remote_model_id, display_name, fetched_at, source, rule_version)
         VALUES ('prov-codex', 'https://chatgpt.com/backend-api/codex', 'openai-responses', 'codex-oauth', 'acct_private_123', 'gpt-5.4', 'GPT-5.4', 100, 'remote', 'test')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO settings (key, value) VALUES
           ('tools.allowed', '[\"artifact.list\"]'),
           ('web.search.mode', 'manual'),
           ('web.search.defaultProviderId', 'sp-exa'),
           ('token.secret', 'SHOULD_NEVER_EXPORT_TOKEN'),
           ('env.OPENAI_API_KEY', 'sk-SHOULD_NEVER_EXPORT'),
           ('approval.last', '{\"decision\":\"allowOnce\"}'),
           ('cache.ui', 'rebuildable'),
           ('mcp.servers.v1', '[{\"config\":{\"id\":\"mcp-1\",\"name\":\"Local MCP\",\"transport\":\"stdio\",\"enabled\":true,\"command\":\"echo\",\"args\":[],\"environmentVariables\":[\"SAFE_NAME\",\"LEAK=VALUE\"]},\"tools\":[],\"protocolVersion\":null,\"statusMessage\":\"connected-runtime-note\"}]');",
    )
    .unwrap();
    drop(conn);
    db_path
}

#[test]
fn legacy_v4_v6_v7_v8_upgrade_twice_idempotently_without_permission_widening() {
    let root = temp_root("upgrades");
    let expected = latest_version();

    for (label, seeder) in [
        ("v4", seed_legacy_v4 as fn(&Path) -> PathBuf),
        ("v6", seed_legacy_v6 as fn(&Path) -> PathBuf),
        ("v7", seed_legacy_v7 as fn(&Path) -> PathBuf),
        ("v8", seed_legacy_v8 as fn(&Path) -> PathBuf),
    ] {
        let dir = root.join(label);
        let db_path = seeder(&dir);

        let conn1 = db::open(&db_path).unwrap();
        assert_eq!(db::schema_version(&conn1).unwrap(), expected, "{label} pass 1");
        drop(conn1);

        let conn2 = db::open(&db_path).unwrap();
        assert_eq!(db::schema_version(&conn2).unwrap(), expected, "{label} pass 2");

        let fk_count: i64 = conn2
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(1i64))
            .unwrap()
            .count() as i64;
        assert_eq!(fk_count, 0, "{label} fk violations");

        let tools_enabled: Option<String> = conn2
            .query_row(
                "SELECT value FROM settings WHERE key = 'agent.tools.enabled'",
                [],
                |r| r.get(0),
            )
            .ok();
        assert_ne!(tools_enabled.as_deref(), Some("true"), "{label} must not auto-enable tools");
        let artifact_enabled: Option<String> = conn2
            .query_row(
                "SELECT value FROM settings WHERE key = 'artifact.enabled'",
                [],
                |r| r.get(0),
            )
            .ok();
        assert_ne!(artifact_enabled.as_deref(), Some("true"), "{label} must not auto-enable artifact");
    }

    let v8_conn = db::open(&root.join("v8").join("musecanvas.db")).unwrap();
    let sp_count: i64 = v8_conn
        .query_row("SELECT COUNT(*) FROM search_providers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sp_count, 2);
    let legacy_src: String = v8_conn
        .query_row(
            "SELECT sources FROM messages WHERE id = 'msg-v8-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(legacy_src.contains("sp-tavily-legacy"));
    let ver_count: i64 = v8_conn
        .query_row(
            "SELECT COUNT(*) FROM artifact_versions WHERE artifact_id = 'art-v8'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ver_count, 2);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn backup_scrubs_secrets_and_restores_into_chinese_path_with_zero_auto_connect() {
    let root = temp_root("export-restore");
    let src_dir = root.join("src_data");
    let db_path = seed_legacy_v8(&src_dir);
    let live_conn = db::open(&db_path).unwrap();

    if table_exists(&live_conn, "model_capability_evidence") {
        live_conn
            .execute(
                "INSERT INTO model_capability_evidence
                 (provider_id, account_scope, endpoint, protocol, auth_mode, remote_model_id, capability, state, rule_version, verified_at, expires_at)
                 VALUES ('prov-codex', 'acct:acct_private_123', 'https://chatgpt.com/backend-api/codex', 'openai-responses', 'codex-oauth', 'gpt-5.4', 'toolCalling', 'supported', 'v1', 1000, 9999999)",
                [],
            )
            .unwrap();
    }

    // Write a new WAL-backed row immediately before export to prove VACUUM INTO captures WAL.
    live_conn
        .execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at)
             VALUES ('msg-wal-latest', 'conv-v8', 'user', 'WAL 未 checkpoint 最新消息', 999)",
            [],
        )
        .unwrap();

    // Export destination cannot overwrite live DB.
    assert!(export_backup(
        &live_conn,
        &src_dir,
        &db_path,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .is_err());

    let archive_path = root.join("备份 目录").join("季度复盘 备份.zip");
    let exported = export_backup(
        &live_conn,
        &src_dir,
        &archive_path,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .unwrap();
    assert!(archive_path.is_file());
    assert!(exported.manifest.file_protection_note.contains("未加密"));
    assert_eq!(exported.manifest.counts.conversations, 1);
    assert_eq!(exported.manifest.counts.messages, 2);
    assert_eq!(exported.manifest.counts.artifact_versions, 2);
    assert_eq!(exported.manifest.counts.search_providers, 2);

    // Inspect archive contents directly to confirm zero leaked secrets, evidence, cache, or .tmp.
    let inspect_dir = root.join("raw_inspect");
    let entries = extract_zip_archive(&archive_path, &inspect_dir, ArchiveLimits::default()).unwrap();
    assert!(!entries.iter().any(|e| e.path.contains(".tmp")));
    let raw_db_bytes = fs::read(inspect_dir.join(DB_ENTRY_PATH)).unwrap();
    let raw_db_lossy = String::from_utf8_lossy(&raw_db_bytes);
    for forbidden in [
        "SHOULD_NEVER_EXPORT_TOKEN",
        "sk-SHOULD_NEVER_EXPORT",
        "acct_private_123",
        "secret@example.com",
        "LEAK=VALUE",
        "connected-runtime-note",
    ] {
        assert!(
            !raw_db_lossy.contains(forbidden),
            "backup DB leaked forbidden value: {forbidden}"
        );
    }

    let preview = inspect_backup(&archive_path, latest_version(), ArchiveLimits::default()).unwrap();
    assert!(preview.integrity_ok);
    assert!(preview.foreign_keys_ok);
    assert_eq!(preview.archive_sha256, exported.sha256);
    assert!(preview
        .reconfigure_notices
        .iter()
        .any(|n| n.kind == BackupReconfigureKind::ModelProvider));
    assert!(preview
        .reconfigure_notices
        .iter()
        .any(|n| n.kind == BackupReconfigureKind::SearchProvider));
    assert!(preview
        .reconfigure_notices
        .iter()
        .any(|n| n.kind == BackupReconfigureKind::McpServer));

    // Restore into a brand-new Chinese/space target directory.
    let target_dir = root.join("全新 恢复目标");
    fs::create_dir_all(&target_dir).unwrap();
    let mut target_conn = Connection::open_in_memory().unwrap();
    let restored = restore_backup_confirmed(
        &mut target_conn,
        &target_dir,
        "musecanvas.db",
        &archive_path,
        &preview.archive_sha256,
        latest_version(),
        3000,
        ArchiveLimits::default(),
    )
    .unwrap();
    assert_eq!(restored.counts.messages, 2);

    let wal_msg: String = target_conn
        .query_row(
            "SELECT content FROM messages WHERE id = 'msg-wal-latest'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(wal_msg.contains("WAL 未 checkpoint 最新消息"));
    assert!(target_dir.join("artifacts/ver-v8-2.md").is_file());
    let src_json: String = target_conn
        .query_row(
            "SELECT sources FROM messages WHERE id = 'msg-v8-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(src_json.contains("sp-tavily-legacy"));

    if table_exists(&target_conn, "model_capability_evidence") {
        let ev_count: i64 = target_conn
            .query_row("SELECT COUNT(*) FROM model_capability_evidence", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ev_count, 0, "restored DB must not import capability evidence");
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn corrupt_tampered_missing_traversal_truncated_and_midswap_failures_preserve_original_db() {
    let root = temp_root("rollback");
    let src_dir = root.join("src");
    let src_db = seed_legacy_v8(&src_dir);
    let src_conn = db::open(&src_db).unwrap();
    let good_zip = root.join("good.zip");
    let exported = export_backup(
        &src_conn,
        &src_dir,
        &good_zip,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .unwrap();
    drop(src_conn);

    let live_dir = root.join("live");
    fs::create_dir_all(&live_dir).unwrap();
    let live_db = live_dir.join("musecanvas.db");
    let mut live_conn = db::open(&live_db).unwrap();
    live_conn
        .execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('keep-me', 'Original Untouched', 1, 1)",
            [],
        )
        .unwrap();

    let assert_live_intact = |conn: &Connection| {
        let title: String = conn
            .query_row(
                "SELECT title FROM conversations WHERE id = 'keep-me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Original Untouched");
        let conv_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM conversations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(conv_count, 1);
    };

    // 1. TOCTOU archive hash mismatch
    assert!(restore_backup_confirmed(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &good_zip,
        &"0".repeat(64),
        latest_version(),
        3000,
        ArchiveLimits::default(),
    )
    .is_err());
    assert_live_intact(&live_conn);

    // 2. Truncated archive
    let raw = fs::read(&good_zip).unwrap();
    let trunc_zip = root.join("trunc.zip");
    fs::write(&trunc_zip, &raw[..raw.len() - 12]).unwrap();
    assert!(inspect_backup(&trunc_zip, latest_version(), ArchiveLimits::default()).is_err());
    assert_live_intact(&live_conn);

    // 3. Corrupted payload byte
    let corrupt_zip = root.join("corrupt.zip");
    let mut corrupt = raw.clone();
    corrupt[45] ^= 0xff;
    fs::write(&corrupt_zip, &corrupt).unwrap();
    assert!(inspect_backup(&corrupt_zip, latest_version(), ArchiveLimits::default()).is_err());
    assert_live_intact(&live_conn);

    // 4. Missing referenced artifact file (removed from both archive and manifest)
    let unpacked = root.join("unpacked_missing");
    extract_zip_archive(&good_zip, &unpacked, ArchiveLimits::default()).unwrap();
    let mut manifest_val: Value =
        serde_json::from_slice(&fs::read(unpacked.join(MANIFEST_ENTRY_PATH)).unwrap()).unwrap();
    manifest_val["files"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["relativePath"].as_str() != Some("artifacts/ver-v8-2.md"));
    let mut missing_entries = BTreeMap::new();
    let new_manifest = serde_json::to_vec(&manifest_val).unwrap();
    missing_entries.insert(
        MANIFEST_ENTRY_PATH.to_owned(),
        ArchiveSource::Bytes(new_manifest),
    );
    missing_entries.insert(
        DB_ENTRY_PATH.to_owned(),
        ArchiveSource::File(unpacked.join(DB_ENTRY_PATH)),
    );
    let missing_zip = root.join("missing_art.zip");
    write_zip_archive(&missing_zip, &missing_entries, ArchiveLimits::default()).unwrap();
    let (missing_sha, _) = musecanvas_lib::backup::manifest::sha256_file(&missing_zip).unwrap();
    assert!(restore_backup_confirmed(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &missing_zip,
        &missing_sha,
        latest_version(),
        3000,
        ArchiveLimits::default(),
    )
    .is_err());
    assert_live_intact(&live_conn);

    // 5. Expansion limit exceeded (simulating tight quota / bomb guard)
    let tight_limits = ArchiveLimits {
        max_total_bytes: 128,
        ..ArchiveLimits::default()
    };
    assert!(restore_backup_confirmed(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &good_zip,
        &exported.sha256,
        latest_version(),
        3000,
        tight_limits,
    )
    .is_err());
    assert_live_intact(&live_conn);

    // 6. Simulated mid-swap failure MUST roll back cleanly leaving original DB completely untouched.
    let err = restore_backup_with_fault(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &good_zip,
        &exported.sha256,
        latest_version(),
        3000,
        ArchiveLimits::default(),
        SwapFaultInjection::FailAfterStagingDb,
    )
    .unwrap_err();
    assert!(err.message.contains("rolled back"));
    assert_live_intact(&live_conn);

    // 7. Reopen live DB from disk to verify rollback persisted durably.
    drop(live_conn);
    let reopened = db::open(&live_db).unwrap();
    assert_live_intact(&reopened);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn backup_export_refuses_silent_overwrite_and_rejects_traversal_or_directory() {
    let root = temp_root("overwrite-guard");
    let src_dir = root.join("src");
    let src_db = seed_legacy_v8(&src_dir);
    let conn = db::open(&src_db).unwrap();

    // Directory target rejected
    let dir_target = root.join("备份 文件夹");
    fs::create_dir_all(&dir_target).unwrap();
    assert!(export_backup(
        &conn,
        &src_dir,
        &dir_target,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .is_err());

    // Parent traversal rejected
    let traversal = dir_target.join("..").join("escape.zip");
    assert!(export_backup(
        &conn,
        &src_dir,
        &traversal,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .is_err());

    // Existing file MUST NOT be silently overwritten
    let existing = dir_target.join("已有 备份.zip");
    fs::write(&existing, b"keep-original-bytes").unwrap();
    let err = export_backup(
        &conn,
        &src_dir,
        &existing,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .unwrap_err();
    assert!(err.message.contains("已存在"));
    assert_eq!(fs::read(&existing).unwrap(), b"keep-original-bytes");

    // Explicit overwrite succeeds and writes a valid archive
    let overwritten = export_backup_with_overwrite(
        &conn,
        &src_dir,
        &existing,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
        true,
    )
    .unwrap();
    assert!(overwritten.size_bytes > 0);
    let preview = inspect_backup(&existing, latest_version(), ArchiveLimits::default()).unwrap();
    assert!(preview.integrity_ok);
    assert!(preview.foreign_keys_ok);

    let _ = fs::remove_dir_all(&root);
}
