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
            && !entry.relative_path.starts_with("attachments/objects/")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{BackupCounts, BackupFileEntry, BackupManifest};

    fn manifest(files: Vec<BackupFileEntry>) -> BackupManifest {
        BackupManifest {
            format_version: BACKUP_FORMAT_VERSION,
            app_version: "0.0.2".into(),
            schema_version: 1,
            created_at: 1,
            includes_private_history: true,
            file_protection_note: file_protection_note(),
            excluded_categories: EXCLUDED_CATEGORIES.iter().map(|s| (*s).to_owned()).collect(),
            counts: BackupCounts::default(),
            files,
        }
    }

    fn entry(rel: &str, sha: &str) -> BackupFileEntry {
        BackupFileEntry {
            relative_path: rel.into(),
            sha256: sha.into(),
            size_bytes: 1,
        }
    }

    #[test]
    fn hashing_helpers_cover_files_directories_and_invalid_digests() {
        let root = std::env::temp_dir().join(format!("mc-manifest-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("payload.bin");
        std::fs::write(&file, b"abc").unwrap();

        assert_eq!(sha256_bytes(b"abc"), sha256_bytes(b"abc"));
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let (hash, size) = sha256_file(&file).unwrap();
        assert_eq!(hash, sha256_bytes(b"abc"));
        assert_eq!(size, 3);
        assert!(sha256_file(&root.join("missing.bin")).is_err());
        // Opening a directory succeeds on Unix, reading it surfaces the read error path.
        assert!(sha256_file(&root).is_err());

        assert!(is_valid_sha256_hex(&"a".repeat(64)));
        assert!(!is_valid_sha256_hex(&"a".repeat(63)));
        assert!(!is_valid_sha256_hex(&"g".repeat(64)));
        assert!(is_excluded_settings_key(" Token.openai "));
        assert!(is_excluded_settings_key("oauth"));
        assert!(!is_excluded_settings_key("general.theme"));
        assert!(!file_protection_note().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn validate_manifest_covers_version_schema_entries_and_missing_db() {
        let good_sha = "a".repeat(64);
        let valid = manifest(vec![
            entry(DB_ENTRY_PATH, &good_sha),
            entry("artifacts/doc.md", &good_sha),
            entry("assets/blob.bin", &good_sha),
        ]);
        validate_manifest(&valid, 5).unwrap();

        let mut bad_format = manifest(vec![entry(DB_ENTRY_PATH, &good_sha)]);
        bad_format.format_version = BACKUP_FORMAT_VERSION + 1;
        assert!(validate_manifest(&bad_format, 5)
            .unwrap_err()
            .message
            .contains("unsupported backup format version"));

        let mut low_schema = manifest(vec![entry(DB_ENTRY_PATH, &good_sha)]);
        low_schema.schema_version = 0;
        assert!(validate_manifest(&low_schema, 5)
            .unwrap_err()
            .message
            .contains("incompatible backup schema version"));
        let mut high_schema = manifest(vec![entry(DB_ENTRY_PATH, &good_sha)]);
        high_schema.schema_version = 6;
        assert!(validate_manifest(&high_schema, 5).is_err());

        let invalid_path = manifest(vec![entry("../escape", &good_sha)]);
        assert!(validate_manifest(&invalid_path, 5).is_err());

        let self_entry = manifest(vec![entry(DB_ENTRY_PATH, &good_sha), entry(MANIFEST_ENTRY_PATH, &good_sha)]);
        assert!(validate_manifest(&self_entry, 5)
            .unwrap_err()
            .message
            .contains("must not list itself"));

        let duplicate = manifest(vec![
            entry(DB_ENTRY_PATH, &good_sha),
            entry("artifacts/A.md", &good_sha),
            entry("ARTIFACTS/a.md", &good_sha),
        ]);
        assert!(validate_manifest(&duplicate, 5)
            .unwrap_err()
            .message
            .contains("duplicate manifest file entry"));

        let bad_digest = manifest(vec![entry(DB_ENTRY_PATH, "xyz")]);
        assert!(validate_manifest(&bad_digest, 5)
            .unwrap_err()
            .message
            .contains("invalid SHA-256 digest"));

        let unexpected = manifest(vec![entry(DB_ENTRY_PATH, &good_sha), entry("notes/a.txt", &good_sha)]);
        assert!(validate_manifest(&unexpected, 5)
            .unwrap_err()
            .message
            .contains("unexpected file location"));

        let missing_db = manifest(vec![entry("artifacts/doc.md", &good_sha)]);
        assert!(validate_manifest(&missing_db, 5)
            .unwrap_err()
            .message
            .contains("missing database entry"));
    }
}
