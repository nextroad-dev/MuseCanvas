//! Backup manifest validation, SHA-256 hashing, and privacy/exclusion constants.
//!
//! Uses the shared `contract.rs` DTOs directly so frontend and backend stay 1:1.
//! Backups explicitly exclude credentials, OAuth tokens, tool approvals, capability verification
//! evidence, environment variables, rebuildable caches, and temporary files.

use crate::backup::archive::validate_archive_rel_path;
use crate::contract::{AppError, AppResult, BackupManifest};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const BACKUP_FORMAT_VERSION: u32 = 1;
pub const MANIFEST_ENTRY_PATH: &str = "manifest.json";
pub const DB_ENTRY_PATH: &str = "db/musecanvas.db";

pub const EXCLUDED_CATEGORIES: &[&str] = &[
    "credentials",
    "oauthTokens",
    "toolApprovals",
    "capabilityEvidence",
    "environmentVariables",
    "rebuildableCaches",
    "tempFiles",
    "userMemories",
];

pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn sha256_file(path: &Path) -> AppResult<(String, u64)> {
    let mut file = File::open(path)
        .map_err(|e| AppError::internal(format!("failed to hash file: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| AppError::internal(format!("failed to read file for hashing: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn validate_manifest(manifest: &BackupManifest, max_supported_schema: i64) -> AppResult<()> {
    if manifest.format_version != BACKUP_FORMAT_VERSION {
        return Err(AppError::invalid(format!(
            "unsupported backup format version {} (supported: {BACKUP_FORMAT_VERSION})",
            manifest.format_version
        )));
    }
    if manifest.schema_version < 1 || manifest.schema_version > max_supported_schema {
        return Err(AppError::invalid(format!(
            "incompatible backup schema version {} (app supports 1..={max_supported_schema})",
            manifest.schema_version
        )));
    }
    let mut seen = HashSet::new();
    let mut has_db = false;
    for entry in &manifest.files {
        validate_archive_rel_path(&entry.relative_path)?;
        if entry.relative_path == MANIFEST_ENTRY_PATH {
            return Err(AppError::invalid("backup manifest must not list itself"));
        }
        if !seen.insert(entry.relative_path.to_ascii_lowercase()) {
            return Err(AppError::invalid(format!(
                "duplicate manifest file entry: {}",
                entry.relative_path
            )));
        }
        if !is_valid_sha256_hex(&entry.sha256) {
            return Err(AppError::invalid(format!(
                "invalid SHA-256 digest in manifest for {}",
                entry.relative_path
            )));
        }
        if entry.relative_path == DB_ENTRY_PATH {
            has_db = true;
        } else if !entry.relative_path.starts_with("artifacts/")
            && !entry.relative_path.starts_with("assets/")
        {
            return Err(AppError::invalid(format!(
                "unexpected file location in backup manifest: {}",
                entry.relative_path
            )));
        }
    }
    if !has_db {
        return Err(AppError::invalid("backup manifest is missing database entry"));
    }
    Ok(())
}

/// Checks whether a `settings` key must be excluded from backups (tokens, secrets, env vars,
/// approvals, verification evidence, or rebuildable caches).
pub fn is_excluded_settings_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    [
        "token.",
        "secret.",
        "credential.",
        "cred.",
        "apikey.",
        "api_key.",
        "oauth.",
        "auth.",
        "env.",
        "approval.",
        "approvals.",
        "probe.",
        "evidence.",
        "cache.",
        "tmp.",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || matches!(
            lower.as_str(),
            "token" | "secret" | "credential" | "apikey" | "api_key" | "oauth" | "approvals"
        )
}

pub fn file_protection_note() -> String {
    "此备份包含您的私人对话记录、作品与已导入资料，采用未加密的本地归档文件（依赖操作系统文件权限保护）。备份不包含 API Key、OAuth 令牌、工具批准记录、能力验证证据、环境变量、长期记忆（个人偏好）及可重建缓存。请妥善保管备份文件。".to_owned()
}
