//! User-authorized save path validation and atomic file writing for Artifact exports.
//!
//! Security invariants:
//! - Rejects relative paths, `..` traversal components, null bytes, and Windows reserved device names.
//! - Rejects symlinks at the target path or directory escape outside the canonical parent directory.
//! - Refuses to silently overwrite an existing file unless `allow_overwrite` is explicitly true.
//! - Writes via same-directory temporary file + `sync_all` + `rename`, cleaning up temp files on error.
//! - Never automatically opens or executes exported files.

use crate::contract::{AppError, AppResult};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedExportPath {
    pub canonical_parent: PathBuf,
    pub file_name: String,
    pub target_path: PathBuf,
}

/// Validates a user-selected directory for multi-file exports (batch conversation export).
/// Rejects relative paths, `..` traversal, symlinks and missing/non-directory targets.
pub fn validate_export_directory(raw_dir: &str) -> AppResult<PathBuf> {
    let trimmed = raw_dir.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("export directory cannot be empty"));
    }
    if trimmed.contains('\0') {
        return Err(AppError::invalid("export directory contains a null byte"));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(AppError::invalid("export directory must be an absolute path"));
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(AppError::invalid("export directory must not contain '..' traversal"));
        }
    }
    let meta = fs::symlink_metadata(path).map_err(|_| {
        AppError::invalid("export target directory does not exist or is inaccessible")
    })?;
    if meta.file_type().is_symlink() {
        return Err(AppError::invalid("export directory must not be a symbolic link"));
    }
    if !meta.is_dir() {
        return Err(AppError::invalid("export target parent path is not a directory"));
    }
    let canonical = fs::canonicalize(path)
        .map_err(|_| AppError::invalid("export target directory could not be resolved"))?;
    if !canonical.is_dir() {
        return Err(AppError::invalid("export target parent path is not a directory"));
    }
    Ok(canonical)
}

/// Validates a user-selected target path returned by the native save dialog (or test harness).
pub fn validate_export_path(raw_path: &str, allow_overwrite: bool) -> AppResult<ValidatedExportPath> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("export target path cannot be empty"));
    }
    if trimmed.contains('\0') {
        return Err(AppError::invalid("export target path contains a null byte"));
    }

    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(AppError::invalid("export target path must be an absolute path"));
    }

    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(AppError::invalid("export target path must not contain '..' traversal"));
        }
    }

    let parent = path
        .parent()
        .ok_or_else(|| AppError::invalid("export target path must have a parent directory"))?;
    let file_name_os = path
        .file_name()
        .ok_or_else(|| AppError::invalid("export target path must specify a file name"))?;
    let file_name = file_name_os
        .to_str()
        .ok_or_else(|| AppError::invalid("export file name must be valid UTF-8"))?;

    validate_file_name(file_name)?;

    // Reject symlink parent mismatch / ensure parent directory exists and is a directory.
    let parent_meta = fs::symlink_metadata(parent)
        .map_err(|_| AppError::invalid("export target directory does not exist or is inaccessible"))?;
    if !parent_meta.is_dir() && !parent_meta.file_type().is_symlink() {
        return Err(AppError::invalid("export target parent path is not a directory"));
    }
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|_| AppError::invalid("export target directory could not be resolved"))?;
    if !canonical_parent.is_dir() {
        return Err(AppError::invalid("export target parent path is not a directory"));
    }

    let target_path = canonical_parent.join(file_name);

    match fs::symlink_metadata(&target_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AppError::invalid("export target path must not be a symbolic link"));
            }
            if meta.is_dir() {
                return Err(AppError::invalid("export target path points to a directory"));
            }
            if !allow_overwrite {
                return Err(AppError::invalid(
                    "export target file already exists; confirm overwrite before saving",
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(AppError::internal(
                "export target file status could not be inspected",
            ));
        }
    }

    // Sanity check that composed target remains a direct child of canonical_parent.
    if target_path.parent() != Some(canonical_parent.as_path()) {
        return Err(AppError::invalid("export target path escapes selected directory"));
    }

    Ok(ValidatedExportPath {
        canonical_parent,
        file_name: file_name.to_owned(),
        target_path,
    })
}

/// Validates a standalone file name against traversal characters, reserved Windows names,
/// trailing dots/spaces, and empty stems.
pub fn validate_file_name(file_name: &str) -> AppResult<()> {
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return Err(AppError::invalid("export file name is invalid"));
    }
    if file_name.len() > 240 {
        return Err(AppError::invalid("export file name is too long"));
    }
    if file_name.ends_with('.') || file_name.ends_with(' ') {
        return Err(AppError::invalid(
            "export file name must not end with a dot or space",
        ));
    }
    if file_name
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err(AppError::invalid(
            "export file name contains disallowed characters",
        ));
    }

    let stem = file_name
        .split('.')
        .next()
        .unwrap_or(file_name)
        .trim_end()
        .to_ascii_uppercase();
    if WINDOWS_RESERVED_NAMES.contains(&stem.as_str()) {
        return Err(AppError::invalid(
            "export file name uses a reserved system device name",
        ));
    }
    Ok(())
}

/// Derives a safe default filename stem from an artifact title (for save dialogs and sidecars).
pub fn sanitize_file_stem(title: &str) -> String {
    let mut out = String::with_capacity(title.len().min(80));
    for ch in title.chars() {
        let disallowed = ch.is_control()
            || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        if disallowed {
            out.push('-');
        } else {
            out.push(ch);
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    let trimmed = out.trim().trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        return "artifact".to_owned();
    }
    let stem_upper = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    if WINDOWS_RESERVED_NAMES.contains(&stem_upper.as_str()) {
        format!("artifact-{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Builds and fully validates a sidecar path (including overwrite, symlink, and directory checks)
/// in the exact same directory as `validated` so callers can reject conflicts before committing main file.
pub fn sidecar_path_for(
    validated: &ValidatedExportPath,
    suffix: &str,
    allow_overwrite: bool,
) -> AppResult<ValidatedExportPath> {
    let stem = Path::new(&validated.file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("artifact");
    let sidecar_name = format!("{stem}{suffix}");
    validate_file_name(&sidecar_name)?;
    let raw_sidecar = validated.canonical_parent.join(&sidecar_name);
    let sidecar_str = raw_sidecar
        .to_str()
        .ok_or_else(|| AppError::invalid("sidecar export path must be valid UTF-8"))?;
    let checked = validate_export_path(sidecar_str, allow_overwrite)?;
    if checked.canonical_parent != validated.canonical_parent {
        return Err(AppError::invalid("sidecar export path escapes selected directory"));
    }
    Ok(checked)
}

/// Atomically writes `bytes` to `validated.target_path` using a same-directory temp file,
/// `sync_all`, and `rename`. Removes temp file on any error.
pub fn atomic_write_bytes(
    validated: &ValidatedExportPath,
    bytes: &[u8],
    allow_overwrite: bool,
) -> AppResult<()> {
    atomic_write_bytes_with_hook(validated, bytes, allow_overwrite, |_written, _total| Ok(()))
}

/// Variant exposing a test fault-injection hook between `write_all` and `sync_all`/`rename`.
pub fn atomic_write_bytes_with_hook<F>(
    validated: &ValidatedExportPath,
    bytes: &[u8],
    allow_overwrite: bool,
    after_write: F,
) -> AppResult<()>
where
    F: FnOnce(usize, usize) -> AppResult<()>,
{
    if !allow_overwrite && validated.target_path.exists() {
        return Err(AppError::invalid(
            "export target file already exists; confirm overwrite before saving",
        ));
    }
    let tmp_name = format!(".musecanvas-export-{}.tmp", uuid::Uuid::now_v7());
    let tmp_path = validated.canonical_parent.join(tmp_name);
    let result = (|| -> AppResult<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|_| AppError::internal("export temporary file could not be created"))?;
        file.write_all(bytes)
            .map_err(|_| AppError::internal("export content could not be written"))?;
        after_write(bytes.len(), bytes.len())?;
        file.sync_all()
            .map_err(|_| AppError::internal("export content could not be synced to disk"))?;
        drop(file);

        // Re-check symlink & overwrite safety right before commit.
        if let Ok(meta) = fs::symlink_metadata(&validated.target_path) {
            if meta.file_type().is_symlink() || meta.is_dir() {
                return Err(AppError::invalid("export target path is no longer a regular file"));
            }
            if !allow_overwrite {
                return Err(AppError::invalid(
                    "export target file already exists; confirm overwrite before saving",
                ));
            }
        }
        fs::rename(&tmp_path, &validated.target_path).map_err(|_| {
            AppError::internal("export file could not be atomically committed")
        })?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}
