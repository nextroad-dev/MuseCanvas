//! Regression of the production content-addressed attachment path and legacy
//! Windows artifact references across complete archive/inspect/restore.
use musecanvas_lib::{attachments, backup, contract, db, repo};
use std::fs;

#[test]
fn imported_attachment_and_windows_artifact_paths_roundtrip_through_backup() {
    let root = std::env::temp_dir().join(format!("mc-real-backup-{}", uuid::Uuid::now_v7()));
    let source = root.join("source");
    let target = root.join("target");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&target).unwrap();
    let source_conn = db::open(&source.join("musecanvas.db")).unwrap();
    let bytes = "实际导入的普通附件，包含中文与换行。\nsecond line".as_bytes();
    let object = attachments::store::store_bytes(&source, bytes, attachments::sniff::AssetKind::Text).unwrap();
    let asset = repo::asset::upsert_by_sha256(&source_conn, repo::asset::UpsertAssetInput {
        sha256: &object.sha256, original_name: "资料.txt", kind: contract::AssetKind::Text,
        mime: "text/plain", size_bytes: object.size_bytes, relative_path: &object.relative_path,
        parse_status: contract::AssetParseStatus::Parsed, parse_error: None, meta: None, confirmed: true,
    }).unwrap();
    let conversation = repo::conversation::create(&source_conn, "backup").unwrap();
    let content = "large cross-platform content\n".repeat(50_000);
    let artifact = repo::artifact::create(&source_conn, &source, &conversation.id, contract::ArtifactType::Markdown,
        "large", &content, None, "user", None, None, None, None).unwrap();
    let original_path: String = source_conn.query_row("SELECT file_path FROM artifact_versions WHERE id=?1", [&artifact.version_id], |r| r.get(0)).unwrap();
    assert!(original_path.starts_with("artifacts/"));
    assert!(!original_path.contains('\\'));
    let windows_path = original_path.replace('/', "\\");
    source_conn.execute("UPDATE artifact_versions SET file_path=?1 WHERE id=?2", [&windows_path, &artifact.version_id]).unwrap();
    assert_eq!(repo::artifact::read(&source_conn, &source, &artifact.id, Some(&artifact.version_id)).unwrap().content, content);
    let archive = root.join("backup.zip");
    let exported = backup::export_backup(&source_conn, &source, &archive, 1, "test", backup::ArchiveLimits::default()).unwrap();
    assert!(exported.manifest.files.iter().any(|f| f.relative_path == object.relative_path));
    assert!(exported.manifest.files.iter().any(|f| f.relative_path == original_path));
    let source_still_legacy: String = source_conn.query_row("SELECT file_path FROM artifact_versions WHERE id=?1", [&artifact.version_id], |r| r.get(0)).unwrap();
    assert_eq!(source_still_legacy, windows_path, "backup only normalizes its isolated database copy");
    let preview = backup::inspect_backup(&archive, db::latest_schema_version(), backup::ArchiveLimits::default()).unwrap();
    let mut target_conn = db::open(&target.join("musecanvas.db")).unwrap();
    backup::restore_backup_confirmed(&mut target_conn, &target, "musecanvas.db", &archive, &preview.archive_sha256,
        db::latest_schema_version(), 2, backup::ArchiveLimits::default()).unwrap();
    let restored_path: String = target_conn.query_row("SELECT relative_path FROM assets WHERE id=?1", [&asset.id], |r| r.get(0)).unwrap();
    assert_eq!(restored_path, object.relative_path);
    assert_eq!(attachments::store::read_object_bytes(&target, &restored_path, &object.sha256).unwrap(), bytes);
    let restored_artifact_path: String = target_conn.query_row("SELECT file_path FROM artifact_versions WHERE id=?1", [&artifact.version_id], |r| r.get(0)).unwrap();
    assert_eq!(restored_artifact_path, original_path);
    assert_eq!(repo::artifact::read(&target_conn, &target, &artifact.id, Some(&artifact.version_id)).unwrap().content, content);
    assert!(!target.join(".musecanvas-restore-journal.json").exists());
    drop(target_conn); drop(source_conn);
    fs::remove_dir_all(root).unwrap();
}
