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
