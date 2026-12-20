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
