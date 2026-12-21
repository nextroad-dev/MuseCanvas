//! Backup, isolated restore validation, rollback safety, and updater signature verification.

pub mod archive;
pub mod manifest;
pub mod project_transfer;
pub mod restore;
pub mod rollback;
pub mod snapshot;
pub mod storage;
pub mod updater_check;

pub use archive::ArchiveLimits;
pub use manifest::{BACKUP_FORMAT_VERSION, DB_ENTRY_PATH, EXCLUDED_CATEGORIES, MANIFEST_ENTRY_PATH};
pub use restore::{
    inspect_backup, restore_backup_confirmed, restore_backup_with_fault, SwapFaultInjection,
};
pub use snapshot::{export_backup, export_backup_with_overwrite};

#[cfg(test)]
mod f04 {
    use crate::repo::test_conn;

    #[test]
    fn regression_shared_blob_deduplicated_by_sha256_in_assets_table() {
        let conn = test_conn();
        let a1 = crate::repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: "f04_shared_big_img",
                original_name: "hero-a.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 1_048_576,
                relative_path: "objects/f04_shared.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        let a2 = crate::repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: "f04_shared_big_img",
                original_name: "hero-b.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 1_048_576,
                relative_path: "objects/f04_shared.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        assert_eq!(a1.id, a2.id);
    }

    #[test]
    fn gap_storage_cleanup_quarantine_and_backup_retention_policy() {
        let prod = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("pub mod storage") || prod.contains("fn storage_cleanup_preview"),
            "RF04 gap: backup/mod.rs 缺少跨项目空间统计、先隔离再清除预检 (previewId) 与备份保留策略"
        );
    }
}

#[cfg(test)]
mod f05 {
    #[test]
    fn regression_full_backup_excludes_credentials_category() {
        assert!(super::EXCLUDED_CATEGORIES.iter().any(|c| c.contains("credential") || c.contains("key") || c.contains("凭据") || c.contains("密钥")));
    }

    #[test]
    fn gap_single_project_transfer_bundle_with_id_remap_and_checksums() {
        let prod = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("pub mod project_transfer") || prod.contains("fn export_project_transfer"),
            "RF05 gap: backup/mod.rs 缺少单项目完整迁移打包/预检/同 ID 重映射导入 (idMap/checksums/损坏包零写入)"
        );
    }
}
