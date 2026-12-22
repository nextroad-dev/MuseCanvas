//! Content-addressed private local attachment storage.
//!
//! Layout under `<app_data_dir>/attachments/`:
//! - `objects/<aa>/<bb>/<sha256>.<safe_ext>` — immutable, deduplicated content blobs.
//! - `tmp/<uuid>.part` — staging area swept on failure, cancel, or startup maintenance.
//!
//! Security guarantees:
//! - Same filename with different content -> different SHA-256 -> never overwrites.
//! - Local imports check `symlink_metadata` before reading (rejects symlinks, dirs,
//!   devices, and oversized files). Never touches sibling files.
//! - Every read/delete re-checks path containment and SHA-256 integrity.

use crate::attachments::limits::{
    resolve_contained_path, to_hex, MAX_ITEM_BYTES,
};
use crate::attachments::sniff::AssetKind;
use crate::contract::{AppError, AppResult};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const OBJECTS_DIR: &str = "attachments/objects";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub sha256: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub deduplicated: bool,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    to_hex(&digest)
}

fn objects_root(data_dir: &Path) -> PathBuf {
    data_dir.join("attachments").join("objects")
}

fn tmp_root(data_dir: &Path) -> PathBuf {
    data_dir.join("attachments").join("tmp")
}

/// Computes canonical content-addressed relative path (`attachments/objects/aa/bb/<sha256>.<ext>`).
pub fn object_relative_path(sha256: &str, kind: AssetKind) -> AppResult<String> {
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::invalid("无效的 SHA-256 内容哈希"));
    }
    let lower = sha256.to_ascii_lowercase();
    Ok(format!(
        "{OBJECTS_DIR}/{}/{}/{}.{}",
        &lower[0..2],
        &lower[2..4],
        lower,
        kind.safe_extension()
    ))
}

/// Reads a user-selected local file safely without following symlinks or touching sibling files.
pub fn read_local_file_safely(path: &Path) -> AppResult<Vec<u8>> {
    let meta = fs::symlink_metadata(path).map_err(|e| {
        AppError::invalid(format!("无法访问所选文件（{}）：{e}", path.display()))
    })?;
    if meta.file_type().is_symlink() {
        return Err(AppError::invalid("出于安全考虑，拒绝导入符号链接文件"));
    }
    if !meta.is_file() {
        return Err(AppError::invalid("仅支持导入普通文件（拒绝目录或特殊设备）"));
    }
    let len = meta.len();
    if len == 0 {
        return Err(AppError::invalid("所选文件为空文件，已拒绝导入"));
    }
    if len > MAX_ITEM_BYTES {
        return Err(AppError::invalid(format!(
            "文件超过单文件大小上限（最大 {} MiB，当前 {:.1} MiB）",
            MAX_ITEM_BYTES / (1024 * 1024),
            len as f64 / (1024.0 * 1024.0)
        )));
    }
    let file = File::open(path).map_err(|e| {
        AppError::invalid(format!("打开文件失败（{}）：{e}", path.display()))
    })?;
    let mut out = Vec::with_capacity(len.min(1024 * 1024) as usize);
    let read_n = file
        .take(MAX_ITEM_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|e| AppError::invalid(format!("读取文件失败：{e}")))?;
    if read_n as u64 > MAX_ITEM_BYTES {
        return Err(AppError::invalid("文件在读取过程中超出单文件大小上限"));
    }
    Ok(out)
}

/// Stores validated bytes atomically under `data_dir/attachments/objects/`.
/// Cleans up temp staging file on any failure.
pub fn store_bytes(data_dir: &Path, bytes: &[u8], kind: AssetKind) -> AppResult<StoredObject> {
    if bytes.is_empty() {
        return Err(AppError::invalid("无法写入空附件"));
    }
    if bytes.len() as u64 > MAX_ITEM_BYTES {
        return Err(AppError::invalid("附件超过单文件大小上限"));
    }
    let sha256 = sha256_hex(bytes);
    let rel_path = object_relative_path(&sha256, kind)?;
    let target = resolve_contained_path(data_dir, &rel_path)?;

    if target.exists() {
        // Verify existing content-addressed blob integrity before reusing.
        let existing = read_object_bytes(data_dir, &rel_path, &sha256)?;
        return Ok(StoredObject {
            sha256,
            relative_path: rel_path,
            size_bytes: existing.len() as u64,
            deduplicated: true,
        });
    }

    let parent = target
        .parent()
        .ok_or_else(|| AppError::internal("附件目标路径缺少父目录"))?;
    fs::create_dir_all(parent)
        .map_err(|e| AppError::internal(format!("创建附件存储目录失败：{e}")))?;
    let tmp_dir = tmp_root(data_dir);
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| AppError::internal(format!("创建附件临时目录失败：{e}")))?;

    let tmp_path = tmp_dir.join(format!("{}.part", uuid::Uuid::now_v7()));
    let write_res = (|| -> AppResult<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| AppError::internal(format!("创建附件临时文件失败：{e}")))?;
        file.write_all(bytes)
            .map_err(|e| AppError::internal(format!("写入附件临时文件失败：{e}")))?;
        file.sync_all()
            .map_err(|e| AppError::internal(format!("同步附件临时文件失败：{e}")))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Handle rare race where another writer committed the identical hash concurrently.
    match fs::rename(&tmp_path, &target) {
        Ok(()) => Ok(StoredObject {
            sha256,
            relative_path: rel_path,
            size_bytes: bytes.len() as u64,
            deduplicated: false,
        }),
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            if target.exists() {
                let existing = read_object_bytes(data_dir, &rel_path, &sha256)?;
                Ok(StoredObject {
                    sha256,
                    relative_path: rel_path,
                    size_bytes: existing.len() as u64,
                    deduplicated: true,
                })
            } else {
                Err(AppError::internal(format!("原子提交附件文件失败：{e}")))
            }
        }
    }
}

/// Reads an object strictly within `attachments/objects/` and verifies its SHA-256 hash.
pub fn read_object_bytes(
    data_dir: &Path,
    relative_path: &str,
    expected_sha256: &str,
) -> AppResult<Vec<u8>> {
    if !relative_path.starts_with(&format!("{OBJECTS_DIR}/")) {
        return Err(AppError::invalid(format!(
            "附件路径不在私有对象目录内：{relative_path}"
        )));
    }
    let full = resolve_contained_path(data_dir, relative_path)?;
    let meta = fs::symlink_metadata(&full)
        .map_err(|_| AppError::not_found(format!("附件文件不存在：{relative_path}")))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AppError::invalid("附件存储对象异常（非普通文件）"));
    }
    if meta.len() > MAX_ITEM_BYTES {
        return Err(AppError::invalid("附件存储对象超出大小上限"));
    }
    let mut out = Vec::with_capacity(meta.len().min(1024 * 1024) as usize);
    File::open(&full)
        .map_err(|e| AppError::internal(format!("打开附件文件失败：{e}")))?
        .take(MAX_ITEM_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|e| AppError::internal(format!("读取附件文件失败：{e}")))?;
    let actual_sha = sha256_hex(&out);
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(AppError::internal(format!(
            "附件完整性校验失败（SHA-256 不匹配）：{relative_path}"
        )));
    }
    Ok(out)
}

/// Removes an unreferenced blob inside `attachments/objects/`. Missing file is a no-op.
pub fn delete_object_if_present(data_dir: &Path, relative_path: &str) -> AppResult<bool> {
    if !relative_path.starts_with(&format!("{OBJECTS_DIR}/")) {
        return Err(AppError::invalid(format!(
            "拒绝删除私有对象目录外的路径：{relative_path}"
        )));
    }
    let full = resolve_contained_path(data_dir, relative_path)?;
    match fs::symlink_metadata(&full) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AppError::invalid("拒绝通过符号链接删除文件"));
            }
            fs::remove_file(&full)
                .map_err(|e| AppError::internal(format!("删除未引用附件失败：{e}")))?;
            // Clean empty parent shard dirs best-effort without leaving objects_root.
            let obj_root = objects_root(data_dir);
            if let Some(p1) = full.parent() {
                if p1 != obj_root {
                    let _ = fs::remove_dir(p1);
                    if let Some(p2) = p1.parent() {
                        if p2 != obj_root {
                            let _ = fs::remove_dir(p2);
                        }
                    }
                }
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(AppError::internal(format!("检查附件文件失败：{e}"))),
    }
}

/// Sweeps abandoned temporary `.part` files left by cancelled or crashed imports.
pub fn sweep_orphan_temps(data_dir: &Path) -> AppResult<usize> {
    let dir = tmp_root(data_dir);
    if !dir.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in fs::read_dir(&dir)
        .map_err(|e| AppError::internal(format!("扫描附件临时目录失败：{e}")))?
    {
        let entry = entry.map_err(|e| AppError::internal(e.to_string()))?;
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_file() && !meta.file_type().is_symlink() {
            if path.extension().and_then(|s| s.to_str()) == Some("part")
                && fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::limits::MAX_ITEM_BYTES;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("tmp")
                .join(format!("musecanvas-store-{label}-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sparse_oversized(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let file = File::create(path).unwrap();
        file.set_len(MAX_ITEM_BYTES + 1).unwrap();
    }

    #[test]
    fn object_path_validation_and_local_file_safety_checks() {
        assert!(object_relative_path("bad", AssetKind::Text).is_err());
        assert!(object_relative_path(&"g".repeat(64), AssetKind::Text).is_err());
        let hash = "A".repeat(64);
        let rel = object_relative_path(&hash, AssetKind::Png).unwrap();
        assert_eq!(
            rel,
            format!("attachments/objects/aa/aa/{}.png", hash.to_ascii_lowercase())
        );

        let tmp = TempDir::new("local-read");
        let missing = tmp.path().join("missing.txt");
        assert!(read_local_file_safely(&missing)
            .unwrap_err()
            .message
            .contains("无法访问所选文件"));

        let dir = tmp.path().join("folder");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_local_file_safely(&dir)
            .unwrap_err()
            .message
            .contains("仅支持导入普通文件"));

        let empty = tmp.path().join("empty.txt");
        std::fs::write(&empty, b"").unwrap();
        assert!(read_local_file_safely(&empty)
            .unwrap_err()
            .message
            .contains("空文件"));

        let huge = tmp.path().join("huge.bin");
        sparse_oversized(&huge);
        assert!(read_local_file_safely(&huge)
            .unwrap_err()
            .message
            .contains("超过单文件大小上限"));

        let ok = tmp.path().join("ok.txt");
        std::fs::write(&ok, b"hello").unwrap();
        assert_eq!(read_local_file_safely(&ok).unwrap(), b"hello");

        // Symlink rejection when the platform permits creating symlinks.
        let link = tmp.path().join("link.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ok, &link).unwrap();
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(&ok, &link);
        if link.exists() || fs::symlink_metadata(&link).is_ok() {
            let err = read_local_file_safely(&link).unwrap_err();
            assert!(err.message.contains("符号链接"));
        }
    }

    #[test]
    fn store_bytes_rejects_empty_oversized_and_bad_layouts_and_cleans_shards() {
        let tmp = TempDir::new("store");

        assert!(store_bytes(tmp.path(), b"", AssetKind::Text).is_err());
        let oversized = vec![b'a'; MAX_ITEM_BYTES as usize + 1];
        assert!(store_bytes(tmp.path(), &oversized, AssetKind::Text)
            .unwrap_err()
            .message
            .contains("超过单文件大小上限"));

        // Make tmp path a regular file so temp directory creation fails.
        let bad_tmp_root = TempDir::new("store-bad-tmp");
        std::fs::create_dir_all(bad_tmp_root.path().join("attachments")).unwrap();
        std::fs::write(bad_tmp_root.path().join("attachments").join("tmp"), b"block").unwrap();
        let err = store_bytes(bad_tmp_root.path(), b"payload", AssetKind::Text).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Internal);

        // Store and delete isolated object; empty shard directories are cleaned up.
        let stored = store_bytes(tmp.path(), b"content", AssetKind::Csv).unwrap();
        assert!(!stored.deduplicated);
        assert_eq!(
            read_object_bytes(tmp.path(), &stored.relative_path, &stored.sha256).unwrap(),
            b"content"
        );
        let upper = stored.sha256.to_ascii_uppercase();
        assert_eq!(
            read_object_bytes(tmp.path(), &stored.relative_path, &upper).unwrap(),
            b"content"
        );
        assert!(delete_object_if_present(tmp.path(), &stored.relative_path).unwrap());
        assert!(!delete_object_if_present(tmp.path(), &stored.relative_path).unwrap());
        let obj_root = tmp.path().join("attachments").join("objects");
        assert!(!obj_root.join(&stored.sha256[0..2]).exists());
    }

    #[test]
    fn read_object_and_delete_validate_prefix_type_size_and_hash() {
        let tmp = TempDir::new("read-object");

        assert!(read_object_bytes(tmp.path(), "outside/object.txt", &"a".repeat(64))
            .unwrap_err()
            .message
            .contains("不在私有对象目录内"));

        let missing = "attachments/objects/aa/bb/missing.txt";
        assert!(read_object_bytes(tmp.path(), missing, &"a".repeat(64))
            .unwrap_err()
            .message
            .contains("附件文件不存在"));

        let dir_rel = "attachments/objects/aa/dir";
        std::fs::create_dir_all(tmp.path().join(dir_rel)).unwrap();
        assert!(read_object_bytes(tmp.path(), dir_rel, &"a".repeat(64))
            .unwrap_err()
            .message
            .contains("存储对象异常"));

        let huge_rel = "attachments/objects/aa/bb/huge.bin";
        sparse_oversized(&tmp.path().join(huge_rel));
        assert!(read_object_bytes(tmp.path(), huge_rel, &"a".repeat(64))
            .unwrap_err()
            .message
            .contains("超出大小上限"));

        assert!(delete_object_if_present(tmp.path(), "outside/object.txt")
            .unwrap_err()
            .message
            .contains("拒绝删除私有对象目录外的路径"));
        // Deleting a directory under objects fails during remove_file.
        assert_eq!(
            delete_object_if_present(tmp.path(), dir_rel).unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );

        // Symlink object deletion is rejected.
        let target = tmp.path().join("target.txt");
        std::fs::write(&target, b"target").unwrap();
        let link_rel = "attachments/objects/aa/bb/link.txt";
        let link_abs = tmp.path().join(link_rel);
        std::fs::create_dir_all(link_abs.parent().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link_abs).unwrap();
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(&target, &link_abs);
        if fs::symlink_metadata(&link_abs).is_ok() {
            assert!(delete_object_if_present(tmp.path(), link_rel).is_err());
        }
    }

    #[test]
    fn sweep_orphan_temps_handles_missing_directory_regular_files_and_errors() {
        let tmp = TempDir::new("sweep");
        assert_eq!(sweep_orphan_temps(tmp.path()).unwrap(), 0);

        let tmp_root = tmp.path().join("attachments").join("tmp");
        std::fs::create_dir_all(&tmp_root).unwrap();
        std::fs::write(tmp_root.join("a.part"), b"a").unwrap();
        std::fs::write(tmp_root.join("keep.txt"), b"keep").unwrap();
        std::fs::create_dir_all(tmp_root.join("nested.part")).unwrap();
        assert_eq!(sweep_orphan_temps(tmp.path()).unwrap(), 1);
        assert!(tmp_root.join("keep.txt").exists());
        assert!(tmp_root.join("nested.part").exists());

        // If tmp exists as a regular file, read_dir fails cleanly.
        let bad = TempDir::new("sweep-bad");
        std::fs::create_dir_all(bad.path().join("attachments")).unwrap();
        std::fs::write(bad.path().join("attachments").join("tmp"), b"file").unwrap();
        assert!(sweep_orphan_temps(bad.path()).is_err());
    }
}
