//! Rollback snapshot capture, directory swap, and RAII temp-directory cleanup.

use crate::backup::archive::atomic_replace_file;
use crate::contract::{AppError, AppResult};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
            copied += 1;
        }
    }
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
    atomic_replace_file(&tmp_db, &live_db)?;

    replace_subdir_from(&rollback_dir.join("artifacts"), &data_dir.join("artifacts"))?;
    replace_subdir_from(&rollback_dir.join("assets"), &data_dir.join("assets"))?;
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo;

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
}
