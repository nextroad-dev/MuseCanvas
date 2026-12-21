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
        let conn = crate::repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f04-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p_id = crate::repo::new_id();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, '品牌项目', '', 'folder', 0, 1, 1)",
            [&p_id],
        ).unwrap();
        // Brand-referenced asset with ref_count=0 must be protected from cleanup (B04/F04)
        let brand_asset = crate::repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: "f04_brand_protected",
                original_name: "brand-logo.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 4096,
                relative_path: "objects/brand.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        ).unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at) VALUES (?1, '{}', '[]', ?2, 1)",
            rusqlite::params![&p_id, serde_json::to_string(&vec![&brand_asset.id]).unwrap()],
        ).unwrap();
        // Truly unreferenced asset must appear in quarantine preview & be reclaimed on commit
        let orphan = crate::repo::asset::upsert_by_sha256(
            &conn,
            crate::repo::asset::UpsertAssetInput {
                sha256: "f04_orphan_blob",
                original_name: "orphan.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 2048,
                relative_path: "objects/orphan.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        ).unwrap();
        let preview = super::storage::preview_storage_cleanup(&conn).unwrap();
        assert!(!preview.quarantined_hashes.contains(&brand_asset.sha256));
        assert!(preview.quarantined_hashes.contains(&orphan.sha256));
        assert_eq!(preview.reclaimable_bytes, 2048);
        let committed = super::storage::commit_storage_cleanup(&conn, &dir, &preview.preview_id).unwrap();
        assert!(committed.committed);
        let _ = std::fs::remove_dir_all(&dir);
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
        let conn = crate::repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f05-unit-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = crate::repo::new_id();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, '导出项目', 'desc', 'folder', 0, 1, 1)",
            [&pid],
        ).unwrap();
        let out_zip = dir.join("proj.museproject.zip");
        let manifest = super::project_transfer::export_project_transfer_with_data_dir(&conn, &dir, &pid, out_zip.to_str().unwrap(), true).unwrap();
        assert_eq!(manifest.project_id, pid);
        assert!(manifest.checksums.contains_key("project.json"));
        // Same-DB collision import remaps ID cleanly
        let imp = super::project_transfer::import_project_transfer_with_data_dir(&conn, &dir, &out_zip).unwrap();
        assert!(imp.remapped_for_collision);
        assert_ne!(imp.imported_project_id, pid);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
