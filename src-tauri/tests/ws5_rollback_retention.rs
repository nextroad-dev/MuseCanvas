//! WS-5: `.rollback` safety-snapshot retention policy verification.
//!
//! Strictly uses temporary directories. Never touches the real user database, OS Credential
//! Manager, or external APIs.
//!
//! Covers:
//! - A confirmed successful restore retains only the 3 newest snapshots (newest kept).
//! - Non-directory / foreign entries under `.rollback/` are skipped, not deleted.
//! - Active DB / restored content survives a prune.
//! - A failed restore never prunes existing snapshots.

use musecanvas_lib::backup::archive::ArchiveLimits;
use musecanvas_lib::backup::{export_backup, inspect_backup, restore_backup_confirmed};
use musecanvas_lib::db;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_root(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mc-ws5-rb-{label}-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn latest_version() -> i64 {
    let mig_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    fs::read_dir(&mig_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("sql"))
        .count() as i64
}

/// Seed a minimal source DB (conversations + messages only) and return its path.
fn seed_source_db(data_dir: &Path) -> PathBuf {
    let db_path = data_dir.join("musecanvas.db");
    let conn = db::open(&db_path).unwrap();
    conn.execute(
        "INSERT INTO conversations (id, title, created_at, updated_at)
         VALUES ('conv-source', '备份源会话', 100, 100)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, created_at)
         VALUES ('msg-source', 'conv-source', 'user', '备份源消息', 101)",
        [],
    )
    .unwrap();
    drop(conn);
    db_path
}

fn rollback_dirs(data_dir: &Path) -> Vec<PathBuf> {
    let root = data_dir.join(".rollback");
    match fs::read_dir(&root) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(_) => Vec::new(),
    }
}

fn build_archive(src_dir: &Path, archive_path: &Path) -> String {
    let src_db = seed_source_db(src_dir);
    let conn = db::open(&src_db).unwrap();
    let _exported = export_backup(
        &conn,
        src_dir,
        archive_path,
        2000,
        "0.1.0",
        ArchiveLimits::default(),
    )
    .unwrap();
    drop(conn);
    let preview = inspect_backup(archive_path, latest_version(), ArchiveLimits::default()).unwrap();
    preview.archive_sha256
}

#[test]
fn successful_restores_keep_only_three_newest_snapshots_and_preserve_content() {
    let root = temp_root("retention");
    let src_dir = root.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let archive = root.join("源备份.zip");
    let sha = build_archive(&src_dir, &archive);

    let live_dir = root.join("live");
    fs::create_dir_all(&live_dir).unwrap();
    let mut live_conn = db::open(&live_dir.join("musecanvas.db")).unwrap();
    live_conn
        .execute(
            "INSERT INTO conversations (id, title, created_at, updated_at)
             VALUES ('conv-live', '原始会话', 1, 1)",
            [],
        )
        .unwrap();

    // Four confirmed successful restores; each captures a pre-restore safety snapshot.
    for i in 0..4 {
        restore_backup_confirmed(
            &mut live_conn,
            &live_dir,
            "musecanvas.db",
            &archive,
            &sha,
            latest_version(),
            3000 + i as i64,
            ArchiveLimits::default(),
        )
        .unwrap();
    }

    let retained = rollback_dirs(&live_dir);
    assert_eq!(retained.len(), 3, "only the 3 newest snapshots may remain");

    // The just-captured (newest) snapshot must still be retained.
    let newest = retained
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(|s| s.to_owned()))
        .max()
        .expect("at least one snapshot name");
    assert!(newest.starts_with("3003-"), "newest snapshot is the last restore's");

    // Restored content survives the prune.
    let title: String = live_conn
        .query_row(
            "SELECT title FROM conversations WHERE id = 'conv-source'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title, "备份源会话");
    let msg: String = live_conn
        .query_row(
            "SELECT content FROM messages WHERE id = 'msg-source'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(msg, "备份源消息");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn non_directory_entries_under_rollback_are_not_deleted() {
    let root = temp_root("foreign-entries");
    let src_dir = root.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let archive = root.join("源备份.zip");
    let sha = build_archive(&src_dir, &archive);

    let live_dir = root.join("live");
    fs::create_dir_all(&live_dir).unwrap();
    let rollback_root = live_dir.join(".rollback");
    fs::create_dir_all(&rollback_root).unwrap();

    // A regular foreign file must be skipped (ignored), not removed.
    fs::write(rollback_root.join("notes.txt"), b"do-not-delete").unwrap();

    let mut live_conn = db::open(&live_dir.join("musecanvas.db")).unwrap();
    restore_backup_confirmed(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &archive,
        &sha,
        latest_version(),
        4000,
        ArchiveLimits::default(),
    )
    .unwrap();

    assert!(
        rollback_root.join("notes.txt").is_file(),
        "non-directory entry must be preserved"
    );
    let retained = rollback_dirs(&live_dir);
    assert!(retained.len() <= 3, "prune keeps at most the newest 3 snapshots");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn failed_restore_does_not_prune_existing_snapshots() {
    let root = temp_root("no-prune-on-failure");
    let live_dir = root.join("live");
    fs::create_dir_all(&live_dir).unwrap();
    let rollback_root = live_dir.join(".rollback");
    fs::create_dir_all(&rollback_root).unwrap();

    // Pre-populate five stale snapshot-looking directories with old timestamps.
    for i in 0..5 {
        let dir = rollback_root.join(format!("{}-{}", 1_700_000_000 + i, uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
    }
    let before = rollback_dirs(&live_dir);
    assert_eq!(before.len(), 5);

    let mut live_conn = db::open(&live_dir.join("musecanvas.db")).unwrap();

    // Tampered/unknown archive digest -> restore must fail before capturing or pruning anything.
    let bad_sha = "0".repeat(64);
    let archive = root.join("不存在.zip");
    let result = restore_backup_confirmed(
        &mut live_conn,
        &live_dir,
        "musecanvas.db",
        &archive,
        &bad_sha,
        latest_version(),
        5000,
        ArchiveLimits::default(),
    );
    assert!(result.is_err());

    let after = rollback_dirs(&live_dir);
    assert_eq!(after.len(), 5, "failed restore must not prune any snapshot");

    let _ = fs::remove_dir_all(&root);
}
