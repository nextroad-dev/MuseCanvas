//! Rollback snapshot capture, directory swap, and RAII temp-directory cleanup.

use crate::backup::archive::atomic_replace_file;
use crate::contract::{AppError, AppResult};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const RESTORE_JOURNAL: &str = ".musecanvas-restore-journal.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreJournal {
    version: u32,
    db_file_name: String,
    rollback_name: String,
}

fn sync_directory(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    fs::File::open(path).and_then(|f| f.sync_all())
        .map_err(|e| AppError::internal(format!("failed to sync directory: {e}")))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Persists rollback intent before the first live resource is changed. The
/// snapshot is kept until the whole restored database/fileset has been checked.
pub(crate) fn write_restore_journal(data_dir: &Path, db_file_name: &str, rollback_dir: &Path) -> AppResult<()> {
    let rollback_name = rollback_dir.file_name().and_then(|n| n.to_str())
        .ok_or_else(|| AppError::invalid("invalid rollback directory name"))?;
    let journal = RestoreJournal { version: 1, db_file_name: db_file_name.to_owned(), rollback_name: rollback_name.to_owned() };
    let journal_path = data_dir.join(RESTORE_JOURNAL);
    if journal_path.exists() {
        return Err(AppError::invalid("an interrupted restore must be recovered before starting another restore"));
    }
    let temporary = data_dir.join(format!("{RESTORE_JOURNAL}.tmp-{}", uuid::Uuid::now_v7()));
    let result = (|| -> AppResult<()> {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
            .map_err(|e| AppError::internal(format!("failed to create restore journal: {e}")))?;
        file.write_all(&serde_json::to_vec(&journal)?)
            .and_then(|()| file.sync_all())
            .map_err(|e| AppError::internal(format!("failed to persist restore journal: {e}")))?;
        drop(file);
        fs::rename(&temporary, &journal_path)
            .map_err(|e| AppError::internal(format!("failed to commit restore journal: {e}")))?;
        sync_directory(data_dir)
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result
}

pub(crate) fn clear_restore_journal(data_dir: &Path) -> AppResult<()> {
    fs::remove_file(data_dir.join(RESTORE_JOURNAL))
        .map_err(|e| AppError::internal(format!("failed to clear restore journal: {e}")))?;
    sync_directory(data_dir)
}

/// Called before SQLite opens the live file. Recovery is idempotent: a crash
/// during rollback keeps the same journal and immutable snapshot for next start.
pub(crate) fn recover_interrupted_restore(data_dir: &Path, db_file_name: &str) -> AppResult<bool> {
    let path = data_dir.join(RESTORE_JOURNAL);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(AppError::internal(format!("failed to read restore journal: {e}"))),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 4096 {
        return Err(AppError::invalid("invalid restore journal file"));
    }
    let journal: RestoreJournal = serde_json::from_slice(&fs::read(&path)
        .map_err(|e| AppError::internal(format!("failed to read restore journal: {e}")))?)?;
    if journal.version != 1 || journal.db_file_name != db_file_name
        || journal.rollback_name.is_empty()
        || journal.rollback_name.contains(['/', '\\'])
        || journal.rollback_name == "." || journal.rollback_name == ".." {
        return Err(AppError::invalid("invalid restore journal contents"));
    }
    let root = fs::canonicalize(data_dir.join(".rollback"))
        .map_err(|e| AppError::internal(format!("rollback snapshot unavailable: {e}")))?;
    let snapshot = root.join(&journal.rollback_name);
    let meta = fs::symlink_metadata(&snapshot)
        .map_err(|e| AppError::internal(format!("rollback snapshot unavailable: {e}")))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(AppError::invalid("invalid rollback snapshot directory"));
    }
    {
        let snapshot_db = Connection::open_with_flags(snapshot.join(db_file_name), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        crate::backup::snapshot::check_sqlite_integrity(&snapshot_db)?;
    }
    apply_rollback_snapshot(&snapshot, data_dir, db_file_name)?;
    clear_restore_journal(data_dir)?;
    Ok(true)
}

/// Removes a temporary staging directory when dropped unless disarmed.
pub struct TempDirGuard {
    path: PathBuf,
    cleanup: bool,
}

impl TempDirGuard {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            cleanup: true,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    #[allow(dead_code)]
    pub fn disarm(mut self) -> PathBuf {
        self.cleanup = false;
        self.path.clone()
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub fn create_isolated_staging_dir(prefix: &str) -> AppResult<TempDirGuard> {
    let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&dir)
        .map_err(|e| AppError::internal(format!("failed to create staging dir: {e}")))?;
    Ok(TempDirGuard::new(dir))
}

/// Copies regular files recursively from `src` to `dst`, rejecting symlinks.
pub fn copy_dir_regular(src: &Path, dst: &Path) -> AppResult<u64> {
    if !src.exists() {
        return Ok(0);
    }
    if fs::symlink_metadata(src)
        .map_err(|e| AppError::internal(format!("failed to inspect copy source: {e}")))?
        .file_type().is_symlink() {
        return Err(AppError::invalid("symlinks inside data directory are forbidden during backup/rollback"));
    }
    fs::create_dir_all(dst)
        .map_err(|e| AppError::internal(format!("failed to create dir {}: {e}", dst.display())))?;
    let mut copied = 0u64;
    for entry in fs::read_dir(src)
        .map_err(|e| AppError::internal(format!("failed to read dir {}: {e}", src.display())))?
    {
        let entry = entry.map_err(|e| AppError::internal(format!("dir entry error: {e}")))?;
        let name = entry.file_name();
        if let Some(s) = name.to_str() {
            if s.ends_with(".tmp") || s == ".rollback" {
                continue;
            }
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| AppError::internal(format!("stat failed: {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::invalid(
                "symlinks inside data directory are forbidden during backup/rollback",
            ));
        }
        let target = dst.join(name);
        if meta.is_dir() {
            copied += copy_dir_regular(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)
                .map_err(|e| AppError::internal(format!("failed to copy file: {e}")))?;
            fs::OpenOptions::new().write(true).open(&target).and_then(|f| f.sync_all())
                .map_err(|e| AppError::internal(format!("failed to sync copied file: {e}")))?;
            copied += 1;
        }
    }
    sync_directory(dst)?;
    if let Some(parent) = dst.parent() { sync_directory(parent)?; }
    Ok(copied)
}

/// Captures a rollback safety snapshot of the live database (via `VACUUM INTO`) plus
/// `artifacts/` and `assets/` under `<data_dir>/.rollback/<timestamp>-<uuid>/`.
pub fn capture_rollback_snapshot(
    live_conn: &Connection,
    data_dir: &Path,
    db_file_name: &str,
    now_ms: i64,
) -> AppResult<PathBuf> {
    let rollback_dir = data_dir
        .join(".rollback")
        .join(format!("{now_ms}-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&rollback_dir)
        .map_err(|e| AppError::internal(format!("failed to create rollback dir: {e}")))?;

    let db_target = rollback_dir.join(db_file_name);
    let db_target_str = db_target
        .to_str()
        .ok_or_else(|| AppError::invalid("rollback DB path is not valid UTF-8"))?;
    live_conn
        .execute("VACUUM INTO ?1", [db_target_str])
        .map_err(|e| AppError::internal(format!("failed to snapshot DB for rollback: {e}")))?;

    copy_dir_regular(&data_dir.join("artifacts"), &rollback_dir.join("artifacts"))?;
    copy_dir_regular(&data_dir.join("assets"), &rollback_dir.join("assets"))?;
    copy_dir_regular(&data_dir.join("attachments/objects"), &rollback_dir.join("attachments/objects"))?;
    fs::OpenOptions::new().write(true).open(&db_target).and_then(|f| f.sync_all())
        .map_err(|e| AppError::internal(format!("failed to sync rollback database: {e}")))?;
    sync_directory(&rollback_dir)?;
    sync_directory(&data_dir.join(".rollback"))?;
    sync_directory(data_dir)?;
    Ok(rollback_dir)
}

/// Retains only the `keep` newest rollback snapshot directories under `<data_dir>/.rollback/`.
///
/// Safety:
/// - Only direct children of `.rollback/` are considered; traversal outside is impossible.
/// - Symlinks and non-directory entries are skipped (counted as ignored), never followed.
/// - A single removal failure is swallowed so a prune issue cannot fail an otherwise successful
///   restore; `(removed, ignored)` counts are returned for diagnostics.
/// - Snapshots are ordered newest-first by modification time, tie-broken by directory name
///   (the `<timestamp>-<uuid>` name sorts lexicographically, matching chronological order).
pub fn prune_snapshots(data_dir: &Path, keep: usize) -> (usize, usize) {
    let rollback_root = data_dir.join(".rollback");
    let mut removed = 0usize;
    let mut ignored = 0usize;

    let entries = match fs::read_dir(&rollback_root) {
        Ok(rd) => rd,
        Err(_) => return (0, 0),
    };

    let mut snapshots: Vec<(PathBuf, SystemTime, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                ignored += 1;
                continue;
            }
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            ignored += 1;
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let name = entry.file_name().to_string_lossy().into_owned();
        snapshots.push((path, mtime, name));
    }

    snapshots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));

    for (path, _, _) in snapshots.into_iter().skip(keep) {
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    (removed, ignored)
}

/// Restores `db_file_name`, `artifacts/`, and `assets/` from a rollback directory.
pub fn apply_rollback_snapshot(
    rollback_dir: &Path,
    data_dir: &Path,
    db_file_name: &str,
) -> AppResult<()> {
    let live_db = data_dir.join(db_file_name);
    let rollback_db = rollback_dir.join(db_file_name);
    remove_sqlite_sidecars(&live_db);

    let tmp_db = data_dir.join(format!(".{db_file_name}.rollback-tmp"));
    fs::copy(&rollback_db, &tmp_db)
        .map_err(|e| AppError::internal(format!("failed to copy rollback DB: {e}")))?;
    fs::OpenOptions::new().write(true).open(&tmp_db).and_then(|f| f.sync_all())
        .map_err(|e| AppError::internal(format!("failed to sync rollback DB: {e}")))?;
    atomic_replace_file(&tmp_db, &live_db)?;

    replace_subdir_from(&rollback_dir.join("artifacts"), &data_dir.join("artifacts"))?;
    replace_subdir_from(&rollback_dir.join("assets"), &data_dir.join("assets"))?;
    replace_subdir_from(&rollback_dir.join("attachments/objects"), &data_dir.join("attachments/objects"))?;
    sync_directory(data_dir)?;
    Ok(())
}

pub fn remove_sqlite_sidecars(db_path: &Path) {
    let base = db_path.as_os_str();
    let mut wal = base.to_os_string();
    wal.push("-wal");
    let _ = fs::remove_file(Path::new(&wal));
    let mut shm = base.to_os_string();
    shm.push("-shm");
    let _ = fs::remove_file(Path::new(&shm));
}

/// Replaces `target_dir` with a fresh copy of `source_dir` (removing `target_dir` if `source_dir`
/// does not exist). Uses sibling rename staging to minimize partial states.
pub fn replace_subdir_from(source_dir: &Path, target_dir: &Path) -> AppResult<()> {
    let parent = target_dir
        .parent()
        .ok_or_else(|| AppError::invalid("target subdir missing parent"))?;
    fs::create_dir_all(parent)
        .map_err(|e| AppError::internal(format!("failed to create swap parent: {e}")))?;
    let name = target_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError::invalid("target subdir name invalid"))?;
    let staging = parent.join(format!(".{name}.swap-new-{}", uuid::Uuid::now_v7()));
    let old_backup = parent.join(format!(".{name}.swap-old-{}", uuid::Uuid::now_v7()));

    if source_dir.exists() {
        copy_dir_regular(source_dir, &staging)?;
    }

    let had_existing = target_dir.exists();
    if had_existing {
        fs::rename(target_dir, &old_backup).map_err(|e| {
            let _ = fs::remove_dir_all(&staging);
            AppError::internal(format!("failed to move existing {name} aside: {e}"))
        })?;
    }

    if source_dir.exists() {
        if let Err(e) = fs::rename(&staging, target_dir) {
            if had_existing {
                let _ = fs::rename(&old_backup, target_dir);
            }
            let _ = fs::remove_dir_all(&staging);
            return Err(AppError::internal(format!(
                "failed to swap {name} directory (reverted): {e}"
            )));
        }
    }

    if had_existing {
        let _ = fs::remove_dir_all(&old_backup);
    }
    sync_directory(parent)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo;

    #[test]
    fn startup_recovers_an_interrupted_multi_resource_restore_before_opening_db() {
        let root = temp_dir("crash-recovery");
        let path = root.join("musecanvas.db");
        let conn = crate::db::open(&path).unwrap();
        conn.execute("INSERT INTO conversations(id,title,created_at,updated_at) VALUES('keep','original',1,1)", []).unwrap();
        fs::create_dir_all(root.join("artifacts")).unwrap();
        fs::create_dir_all(root.join("attachments/objects")).unwrap();
        fs::write(root.join("artifacts/original.txt"), b"original artifact").unwrap();
        fs::write(root.join("attachments/objects/original.bin"), b"original object").unwrap();
        let snapshot = capture_rollback_snapshot(&conn, &root, "musecanvas.db", 1).unwrap();
        write_restore_journal(&root, "musecanvas.db", &snapshot).unwrap();
        // Simulate abrupt process death between independent resource replacements.
        conn.execute("DELETE FROM conversations", []).unwrap();
        drop(conn);
        fs::remove_file(root.join("artifacts/original.txt")).unwrap();
        fs::write(root.join("artifacts/partial.txt"), b"incomplete new state").unwrap();
        fs::write(root.join("attachments/objects/original.bin"), b"replaced object").unwrap();
        let recovered = crate::db::open(&path).unwrap();
        assert_eq!(recovered.query_row("SELECT title FROM conversations WHERE id='keep'", [], |r| r.get::<_, String>(0)).unwrap(), "original");
        assert_eq!(fs::read(root.join("artifacts/original.txt")).unwrap(), b"original artifact");
        assert_eq!(fs::read(root.join("attachments/objects/original.bin")).unwrap(), b"original object");
        assert!(!root.join("artifacts/partial.txt").exists());
        assert!(!root.join(RESTORE_JOURNAL).exists());
        assert!(!recover_interrupted_restore(&root, "musecanvas.db").unwrap());
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_rejects_tampered_journal_without_touching_live_data() {
        let root = temp_dir("bad-journal");
        fs::write(root.join("musecanvas.db"), b"untouched").unwrap();
        fs::write(root.join(RESTORE_JOURNAL), br#"{"version":1,"db_file_name":"musecanvas.db","rollback_name":"../outside"}"#).unwrap();
        assert!(crate::db::open(&root.join("musecanvas.db")).is_err());
        assert_eq!(fs::read(root.join("musecanvas.db")).unwrap(), b"untouched");
        assert!(root.join(RESTORE_JOURNAL).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_rollback_retains_journal_and_retries_before_next_open() {
        let root = temp_dir("retry-recovery");
        let path = root.join("musecanvas.db");
        let conn = crate::db::open(&path).unwrap();
        conn.execute("INSERT INTO conversations(id,title,created_at,updated_at) VALUES('keep','original',1,1)", []).unwrap();
        fs::create_dir_all(root.join("attachments/objects")).unwrap();
        fs::write(root.join("attachments/objects/original.txt"), b"original bytes").unwrap();
        let snapshot = capture_rollback_snapshot(&conn, &root, "musecanvas.db", 1).unwrap();
        write_restore_journal(&root, "musecanvas.db", &snapshot).unwrap();
        conn.execute("DELETE FROM conversations", []).unwrap();
        drop(conn);
        // The DB can be rolled back, but a later directory replacement fails.
        fs::remove_dir_all(root.join("attachments")).unwrap();
        fs::write(root.join("attachments"), b"blocking file").unwrap();
        assert!(crate::db::open(&path).is_err());
        assert!(root.join(RESTORE_JOURNAL).is_file());
        assert!(snapshot.join("musecanvas.db").is_file());
        fs::remove_file(root.join("attachments")).unwrap();
        // Retry replays the same immutable snapshot, including already-restored DB.
        let recovered = crate::db::open(&path).unwrap();
        assert_eq!(recovered.query_row("SELECT title FROM conversations WHERE id='keep'", [], |r| r.get::<_, String>(0)).unwrap(), "original");
        assert_eq!(fs::read(root.join("attachments/objects/original.txt")).unwrap(), b"original bytes");
        assert!(!root.join(RESTORE_JOURNAL).exists());
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-rollback-{label}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn temp_dir_guard_cleanup_and_disarm() {
        let guard = create_isolated_staging_dir("mc-test-guard").unwrap();
        let path = guard.path().to_path_buf();
        assert!(path.exists());
        drop(guard);
        assert!(!path.exists());

        let dir = temp_dir("disarm");
        let guard = TempDirGuard::new(dir.clone());
        let retained = guard.disarm();
        assert_eq!(retained, dir);
        assert!(dir.exists());
        drop(TempDirGuard::new(dir.clone()));
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_dir_regular_supports_missing_nested_and_skips_temp_entries() {
        let root = temp_dir("copy");
        let src = root.join("src");
        let dst = root.join("dst");
        assert_eq!(copy_dir_regular(&src, &dst).unwrap(), 0);

        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("a.txt"), b"a").unwrap();
        fs::write(src.join("b.tmp"), b"tmp").unwrap();
        fs::write(src.join("nested/c.txt"), b"c").unwrap();
        fs::create_dir_all(src.join(".rollback")).unwrap();
        fs::write(src.join(".rollback/old"), b"x").unwrap();

        let copied = copy_dir_regular(&src, &dst).unwrap();
        assert_eq!(copied, 2);
        assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"a");
        assert_eq!(fs::read(dst.join("nested/c.txt")).unwrap(), b"c");
        assert!(!dst.join("b.tmp").exists());
        assert!(!dst.join(".rollback").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn capture_prune_apply_and_replace_subdir_roundtrip() {
        let root = temp_dir("snapshot");
        let data_dir = root.join("data");
        fs::create_dir_all(data_dir.join("artifacts")).unwrap();
        fs::create_dir_all(data_dir.join("assets")).unwrap();
        fs::write(data_dir.join("artifacts/a.txt"), b"artifact").unwrap();
        fs::write(data_dir.join("assets/b.txt"), b"asset").unwrap();
        let conn = repo::test_conn();
        let rollback_dir = capture_rollback_snapshot(&conn, &data_dir, "musecanvas.db", 123).unwrap();
        assert!(rollback_dir.join("musecanvas.db").is_file());
        assert_eq!(fs::read(rollback_dir.join("artifacts/a.txt")).unwrap(), b"artifact");
        assert_eq!(fs::read(rollback_dir.join("assets/b.txt")).unwrap(), b"asset");

        // prune_snapshots handles missing root, ignores files, keeps newest N.
        let empty = root.join("empty-data");
        assert_eq!(prune_snapshots(&empty, 1), (0, 0));
        let rb_root = data_dir.join(".rollback");
        fs::write(rb_root.join("foreign-file"), b"x").unwrap();
        for i in 0..4 {
            fs::create_dir_all(rb_root.join(format!("1000-{i}"))).unwrap();
        }
        let (removed, ignored) = prune_snapshots(&data_dir, 2);
        assert_eq!(removed, 3);
        assert_eq!(ignored, 1);
        let remaining = fs::read_dir(&rb_root).unwrap().count();
        assert_eq!(remaining, 3); // 1 foreign file + 2 kept dirs

        // apply_rollback_snapshot restores db and subdirs, removing sidecars.
        let rollback = root.join("rb");
        fs::create_dir_all(rollback.join("artifacts")).unwrap();
        fs::create_dir_all(rollback.join("assets")).unwrap();
        fs::write(rollback.join("musecanvas.db"), b"restored-db").unwrap();
        fs::write(rollback.join("artifacts/new.txt"), b"new-art").unwrap();
        fs::write(rollback.join("assets/new.bin"), b"new-asset").unwrap();
        let live_db = data_dir.join("musecanvas.db");
        fs::write(&live_db, b"old-db").unwrap();
        fs::write(data_dir.join("musecanvas.db-wal"), b"wal").unwrap();
        fs::write(data_dir.join("musecanvas.db-shm"), b"shm").unwrap();
        apply_rollback_snapshot(&rollback, &data_dir, "musecanvas.db").unwrap();
        assert_eq!(fs::read(&live_db).unwrap(), b"restored-db");
        assert!(!data_dir.join("musecanvas.db-wal").exists());
        assert!(!data_dir.join("musecanvas.db-shm").exists());
        assert_eq!(fs::read(data_dir.join("artifacts/new.txt")).unwrap(), b"new-art");
        assert!(!data_dir.join("artifacts/a.txt").exists());
        assert_eq!(fs::read(data_dir.join("assets/new.bin")).unwrap(), b"new-asset");

        // replace_subdir_from with missing source removes target; invalid names rejected.
        replace_subdir_from(&root.join("missing-src"), &data_dir.join("assets")).unwrap();
        assert!(!data_dir.join("assets").exists());
        assert!(replace_subdir_from(&root.join("s"), Path::new("")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_and_snapshot_error_paths_cover_symlinks_non_regular_and_invalid_paths() {
        let root = temp_dir("copy-errors");
        // Invalid prefix with NUL makes staging dir creation fail without touching the filesystem.
        assert!(create_isolated_staging_dir("bad\0prefix").is_err());

        // dst parent is a regular file -> create_dir_all fails.
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"a").unwrap();
        let blocking = root.join("blocking");
        fs::write(&blocking, b"x").unwrap();
        assert!(copy_dir_regular(&src, &blocking.join("child")).is_err());

        // src itself is a regular file -> read_dir fails after dst creation.
        let dst = root.join("dst-file-src");
        assert!(copy_dir_regular(&blocking, &dst).is_err());
        assert!(dst.is_dir());

        // Copying a file onto an existing directory target fails.
        let dst_conflict = root.join("dst-conflict");
        fs::create_dir_all(dst_conflict.join("a.txt")).unwrap();
        assert!(copy_dir_regular(&src, &dst_conflict).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            #[cfg(target_os = "linux")]
            {
                use std::os::unix::ffi::OsStringExt;

                // Non-UTF8 filename is skipped by the name filter branch (Linux/EXT4 allows raw bytes; macOS APFS rejects them).
                let non_utf8 = root.join("non-utf8-src");
                fs::create_dir_all(&non_utf8).unwrap();
                let weird = std::ffi::OsString::from_vec(vec![b'x', 0xff]);
                fs::write(non_utf8.join(&weird), b"z").unwrap();
                let non_utf8_dst = root.join("non-utf8-dst");
                assert_eq!(copy_dir_regular(&non_utf8, &non_utf8_dst).unwrap(), 1);

                // Invalid UTF-8 data dir prevents forming a UTF-8 rollback DB path.
                let bad_data = root.join(std::ffi::OsString::from_vec(vec![b'd', 0xff]));
                fs::create_dir_all(&bad_data).unwrap();
                let conn = repo::test_conn();
                let err = capture_rollback_snapshot(&conn, &bad_data, "musecanvas.db", 1).unwrap_err();
                assert!(err.message.contains("UTF-8"));
            }

            // Symlink rejection.
            let sym_src = root.join("sym-src");
            fs::create_dir_all(&sym_src).unwrap();
            symlink(root.join("target"), sym_src.join("link")).unwrap();
            let err = copy_dir_regular(&sym_src, &root.join("sym-dst")).unwrap_err();
            assert!(err.message.contains("symlinks"));

            // Non-file/non-directory entries (Unix socket) are ignored; keep path short for macOS SUN_LEN.
            let sock_root = PathBuf::from(format!("/tmp/mc-rb-{}", &repo::new_id()[..8]));
            let sock_src = sock_root.join("s");
            let sock_dst = sock_root.join("d");
            fs::create_dir_all(&sock_src).unwrap();
            let listener = std::os::unix::net::UnixListener::bind(sock_src.join("k")).unwrap();
            assert_eq!(copy_dir_regular(&sock_src, &sock_dst).unwrap(), 0);
            drop(listener);
            let _ = fs::remove_dir_all(&sock_root);

            // Symlink entries in .rollback are ignored by prune_snapshots.
            let prune_data = root.join("prune-sym");
            fs::create_dir_all(prune_data.join(".rollback/keep")).unwrap();
            symlink(
                prune_data.join("keep"),
                prune_data.join(".rollback/link"),
            )
            .unwrap();
            assert_eq!(prune_snapshots(&prune_data, 1), (0, 1));
        }

        // Rollback dir creation fails when .rollback is a file.
        let file_data = root.join("rb-file");
        fs::create_dir_all(&file_data).unwrap();
        fs::write(file_data.join(".rollback"), b"x").unwrap();
        let conn = repo::test_conn();
        assert!(capture_rollback_snapshot(&conn, &file_data, "musecanvas.db", 2).is_err());

        // VACUUM INTO fails inside an open transaction.
        let tx_data = root.join("tx-data");
        fs::create_dir_all(&tx_data).unwrap();
        let tx_conn = repo::test_conn();
        tx_conn.execute_batch("BEGIN").unwrap();
        assert!(capture_rollback_snapshot(&tx_conn, &tx_data, "musecanvas.db", 3).is_err());
        let _ = tx_conn.execute_batch("ROLLBACK");

        // Missing rollback DB fails copy cleanly.
        let restore_root = root.join("restore");
        fs::create_dir_all(restore_root.join("data")).unwrap();
        let err = apply_rollback_snapshot(&restore_root.join("missing"), &restore_root.join("data"), "musecanvas.db")
            .unwrap_err();
        assert!(err.message.contains("failed to copy rollback DB"));

        // Invalid target subdir name (..) has no file name.
        assert!(replace_subdir_from(&root.join("missing"), Path::new("..")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn replace_subdir_reports_move_aside_failure() {
        // /proc/self/status exists but cannot be renamed, exercising the move-aside error closure.
        let result = replace_subdir_from(Path::new("/nonexistent-mc-source"), Path::new("/proc/self/status"));
        assert!(result.is_err());
    }
}
