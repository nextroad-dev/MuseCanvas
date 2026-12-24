//! Real filesystem/SQLite/ZIP tests. Confirmed import helpers, not generic writes,
//! create the versions; a >256 KiB manifest exercises real file-backed history.

use super::{parse_manifest, scan_directory, store, WebAppManifest};
use crate::backup::archive::{
    extract_zip_archive, write_zip_archive, ArchiveLimits, ArchiveSource,
};
use crate::backup::manifest::{sha256_bytes, DB_ENTRY_PATH};
use crate::backup::{project_transfer, restore, snapshot, storage};
use crate::contract::{
    ArtifactDocument, ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactTargetKind,
    ArtifactType, ErrorKind,
};
use crate::{db, repo};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new(label: &str) -> Self {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = parent.join(format!(
            "mc-webapp-persist-{label}-{}",
            uuid::Uuid::now_v7()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn site(&self, label: &str, large_manifest: bool) -> PathBuf {
        let directory = self.0.join(format!("source-{label}"));
        fs::create_dir_all(directory.join("assets/nested")).unwrap();
        fs::write(directory.join("index.html"), format!("<!doctype html><h1>{label}</h1><script type=\"module\" src=\"./assets/app.js\"></script>")).unwrap();
        fs::write(
            directory.join("assets/app.js"),
            "import('./nested/chunk.js');",
        )
        .unwrap();
        fs::write(
            directory.join("assets/nested/chunk.js"),
            "export const ok = true;",
        )
        .unwrap();
        fs::write(
            directory.join("assets/image.png"),
            [0, 255, if large_manifest { 1 } else { 2 }, 0, 128],
        )
        .unwrap();
        fs::write(
            directory.join("assets/font.woff2"),
            [119, 79, 70, 50, 255, 0],
        )
        .unwrap();
        fs::write(directory.join("empty.bin"), []).unwrap();
        if large_manifest {
            for index in 0..1_200 {
                fs::write(
                    directory.join(format!("assets/{}-{index:04}.bin", "a".repeat(130))),
                    [],
                )
                .unwrap();
            }
        }
        directory
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn import_version(
    conn: &Connection,
    data: &Path,
    conversation: &str,
    source: &Path,
    previous: Option<&ArtifactDocument>,
) -> (ArtifactDocument, WebAppManifest) {
    let prepared = scan_directory(source).unwrap();
    store::persist_prepared(data, &prepared).unwrap();
    let content = serde_json::to_string(&prepared.manifest).unwrap();
    let document = match previous {
        Some(previous) => repo::artifact::reimport_webapp(
            conn,
            data,
            &previous.id,
            &previous.version_id,
            "网页产物",
            &content,
        )
        .unwrap(),
        None => {
            repo::artifact::create_imported_webapp(conn, data, conversation, "网页产物", &content)
                .unwrap()
        }
    };
    assert_eq!(document.sha256, sha256_bytes(content.as_bytes()));
    assert_ne!(document.sha256, prepared.manifest.tree_hash);
    (document, prepared.manifest)
}

fn history(
    conn: &Connection,
    fixture: &Fixture,
    data: &Path,
) -> (
    String,
    ArtifactDocument,
    ArtifactDocument,
    WebAppManifest,
    WebAppManifest,
) {
    let project = repo::new_id();
    conn.execute("INSERT INTO projects(id,name,description,icon,archived,created_at,updated_at) VALUES(?1,'P','','folder',0,1,1)", [&project]).unwrap();
    let conversation = repo::conversation::create(conn, "webapp persistence").unwrap();
    conn.execute(
        "UPDATE conversations SET project_id=?1 WHERE id=?2",
        params![project, conversation.id],
    )
    .unwrap();
    let (first, first_manifest) = import_version(
        conn,
        data,
        &conversation.id,
        &fixture.site("v1", true),
        None,
    );
    let file_path: Option<String> = conn
        .query_row(
            "SELECT file_path FROM artifact_versions WHERE id=?1",
            [&first.version_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        file_path.is_some(),
        "fixture must exercise real file-backed manifest storage"
    );
    let (second, second_manifest) = import_version(
        conn,
        data,
        &conversation.id,
        &fixture.site("v2", false),
        Some(&first),
    );
    conn.execute("UPDATE artifact_versions SET label='历史产物',milestone=1,branch_id='history-branch' WHERE id=?1", [&first.version_id]).unwrap();
    conn.execute(
        "UPDATE conversations SET deleted_at=3,original_project_id=project_id WHERE id=?1",
        [&conversation.id],
    )
    .unwrap();
    (project, first, second, first_manifest, second_manifest)
}

fn archive_entries(path: &Path, root: &Path) -> BTreeMap<String, Vec<u8>> {
    let entries = extract_zip_archive(path, root, ArchiveLimits::default()).unwrap();
    entries
        .into_iter()
        .map(|entry| {
            let bytes = fs::read(root.join(&entry.path)).unwrap();
            (entry.path, bytes)
        })
        .collect()
}

fn write_entries(path: &Path, entries: BTreeMap<String, Vec<u8>>) {
    let sources = entries
        .into_iter()
        .map(|(path, bytes)| (path, ArchiveSource::Bytes(bytes)))
        .collect();
    write_zip_archive(path, &sources, ArchiveLimits::default()).unwrap();
}

fn with_transfer_asset(
    mut entries: BTreeMap<String, Vec<u8>>,
    relative: &str,
    bytes: &[u8],
) -> BTreeMap<String, Vec<u8>> {
    let mut outer: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let mut project: Value = serde_json::from_slice(&entries["project.json"]).unwrap();
    let digest = sha256_bytes(bytes);
    let key = format!("blobs/asset-{digest}.bin");
    project["assets"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "hostile-asset", "sha256": digest, "originalName": "asset.bin",
        "kind": "text", "mime": "text/plain", "sizeBytes": bytes.len(),
        "relativePath": relative, "parseStatus": "parsed", "confirmed": true,
        "blobKey": key, "createdAt": 1, "updatedAt": 1
    }));
    entries.insert(key.clone(), bytes.to_vec());
    outer["checksums"][&key] = sha256_bytes(bytes).into();
    let project_bytes = serde_json::to_vec(&project).unwrap();
    outer["checksums"]["project.json"] = sha256_bytes(&project_bytes).into();
    entries.insert("project.json".into(), project_bytes);
    entries.insert("manifest.json".into(), serde_json::to_vec(&outer).unwrap());
    entries
}

#[derive(Debug, PartialEq, Eq)]
struct WebAppEditState {
    version_rows: Vec<(String, Option<String>, Option<String>, Option<String>)>,
    artifact_row: (String, String, i64),
    proposal_rows: Vec<(String, String, Option<String>, Option<i64>)>,
    files: BTreeMap<PathBuf, Option<Vec<u8>>>,
}

fn webapp_edit_state(conn: &Connection, data: &Path, artifact: &str) -> WebAppEditState {
    fn collect_files(root: &Path, directory: &Path, files: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                files.insert(relative, None);
                collect_files(root, &path, files);
            } else {
                files.insert(relative, Some(fs::read(path).unwrap()));
            }
        }
    }
    let mut files = BTreeMap::new();
    collect_files(data, data, &mut files);
    let version_rows = conn.prepare(
        "SELECT id,content,file_path,sha256 FROM artifact_versions WHERE artifact_id=?1 ORDER BY id",
    ).unwrap().query_map([artifact], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap().collect::<rusqlite::Result<_>>().unwrap();
    let artifact_row = conn.query_row(
        "SELECT current_version_id,title,updated_at FROM artifacts WHERE id=?1", [artifact],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    let proposal_rows = conn.prepare(
        "SELECT id,status,result_version_id,resolved_at FROM artifact_edit_proposals WHERE artifact_id=?1 ORDER BY id",
    ).unwrap().query_map([artifact], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap().collect::<rusqlite::Result<_>>().unwrap();
    WebAppEditState { version_rows, artifact_row, proposal_rows, files }
}

fn webapp_missing_blob_manifest(manifest: &WebAppManifest) -> String {
    let mut next = manifest.clone();
    let index = next.files.iter_mut().find(|file| file.path == "index.html").unwrap();
    index.sha256 = sha256_bytes(b"<h1>not imported or persisted</h1>");
    index.size_bytes = b"<h1>not imported or persisted</h1>".len() as u64;
    next.tree_hash = super::manifest::compute_tree_hash(&next.entry_point, &next.files).unwrap();
    next.to_content().unwrap()
}

fn whole_document_proposal(document: &ArtifactDocument, proposed: &str) -> ArtifactEditProposalCreateInput {
    ArtifactEditProposalCreateInput {
        conversation_id: document.conversation_id.clone(),
        artifact_id: document.id.clone(),
        base_version_id: document.version_id.clone(),
        target: ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None, start_line: None, end_line: None, paragraph_index: None,
            occurrence: None, heading_path: Vec::new(), preview_text: None,
        },
        proposed_fragment: proposed.to_owned(),
        proposed_title: Some("must not change the title".into()),
        change_summary: Some("must not create a webapp edit".into()),
        request_id: None, call_id: None,
    }
}

#[test]
fn webapp_compute_targeted_patch_rejects_all_targets_including_noops_before_parsing() {
    use repo::artifact::{compute_targeted_patch, PatchTargetSpec};
    for target in [
        PatchTargetSpec::WholeArtifact,
        PatchTargetSpec::CodeLines { start_line: 1, end_line: 1 },
        PatchTargetSpec::MarkdownParagraph {
            start_line: 1, end_line: 1, occurrence_index: None, heading_path: None,
        },
        PatchTargetSpec::CompositionNode { node_id: "not-a-webapp-target".into() },
    ] {
        let error = compute_targeted_patch(ArtifactType::WebApp, "{}", &target, &sha256_bytes(b"{}"), "{}")
            .expect_err("imported dist must reject all generic patch computation, even no-ops");
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert!(error.message.contains("只读"), "expected read-only rejection, got {}", error.message);
    }
}

#[test]
fn webapp_direct_targeted_patch_cannot_publish_a_missing_blob_manifest_or_title_only_edit() {
    use repo::artifact::{apply_targeted_patch_with_hook, PatchTargetSpec};
    let fixture = Fixture::new("readonly-targeted");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "read-only targeted patch").unwrap();
    let (document, manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("readonly", true), None);
    let missing = webapp_missing_blob_manifest(&manifest);
    assert!(missing.len() > 256 * 1024, "fixture must detect file-backed writes as well as DB publication");
    assert!(store::read_all(&data, &parse_manifest(&missing).unwrap()).is_err());
    for proposed in [&missing, &document.content] {
        let before = webapp_edit_state(&conn, &data, &document.id);
        let hook_called = std::cell::Cell::new(false);
        let result = apply_targeted_patch_with_hook(
            &conn, &data, &conversation.id, &document.id, &document.version_id,
            &PatchTargetSpec::WholeArtifact, &document.sha256, proposed, Some("must not rename"),
            "agent", Some("generic target must not edit webapp"), None, None, None, None,
            |_, _, _, _, _| { hook_called.set(true); Ok(()) },
        );
        assert_eq!(webapp_edit_state(&conn, &data, &document.id), before, "rejected patches must not alter versions, current pointer, proposals or any managed file");
        assert!(!hook_called.get(), "read-only rejection must happen before the write hook");
        let error = result.expect_err("direct repository targeted write must reject webapp");
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert!(error.message.contains("只读"), "{}", error.message);
    }
}

#[test]
fn webapp_whole_document_proposal_creation_is_readonly_and_has_no_side_effects() {
    let fixture = Fixture::new("readonly-proposal-create");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "read-only proposal create").unwrap();
    let (document, manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("readonly", true), None);
    for proposed in [webapp_missing_blob_manifest(&manifest), document.content.clone()] {
        let before = webapp_edit_state(&conn, &data, &document.id);
        let result = repo::artifact::proposal_create(&conn, &data, &whole_document_proposal(&document, &proposed));
        assert_eq!(webapp_edit_state(&conn, &data, &document.id), before, "proposal creation must reject before inserting a pending proposal or storing files");
        let error = result.expect_err("wholeDocument proposals cannot edit imported dist");
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert!(error.message.contains("只读"), "{}", error.message);
    }
}

#[test]
fn webapp_preinserted_pending_proposals_cannot_bypass_readonly_or_mutate_status() {
    let fixture = Fixture::new("readonly-proposal-apply");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "read-only pending proposal").unwrap();
    let (document, manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("readonly", true), None);
    let (current, _) = import_version(&conn, &data, &conversation.id, &fixture.site("current", false), Some(&document));
    for (label, base_version, content, hash) in [
        ("current-malicious", &current.version_id, &current.content, &current.sha256),
        ("stale-malicious", &document.version_id, &document.content, &document.sha256),
    ] {
        let input = whole_document_proposal(&current, &webapp_missing_blob_manifest(&manifest));
        conn.execute(
            "INSERT INTO artifact_edit_proposals(id,conversation_id,artifact_id,base_version_id,target_json,original_hash,original_fragment,proposed_fragment,proposed_title,change_summary,status,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'injected pending proposal','pending',1)",
            params![label, conversation.id, document.id, base_version, serde_json::to_string(&input.target).unwrap(), hash, content, input.proposed_fragment, input.proposed_title],
        ).unwrap();
        let before = webapp_edit_state(&conn, &data, &document.id);
        let hook_called = std::cell::Cell::new(false);
        let result = repo::artifact::proposal_apply_with_hook(
            &conn, &data, &conversation.id, label,
            |_, _, _, _, _| { hook_called.set(true); Ok(()) },
        );
        assert_eq!(webapp_edit_state(&conn, &data, &document.id), before, "malicious pending apply must not create versions/files, change the pointer, or mark even a stale webapp proposal resolved");
        assert!(!hook_called.get());
        let error = result.expect_err("even a pre-existing pending proposal must reject imported-dist edits");
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert!(error.message.contains("只读"), "{}", error.message);
    }
}

#[test]
fn webapp_readonly_guard_preserves_markdown_targeted_and_proposal_edits() {
    let fixture = Fixture::new("readonly-other-types");
    let data = fixture.0.join("managed");
    fs::create_dir_all(&data).unwrap();
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "editable markdown").unwrap();
    let document = repo::artifact::create(&conn, &data, &conversation.id, ArtifactType::Markdown,
        "markdown", "before", None, "user", None, None, None, None).unwrap();
    let (changed, noop) = repo::artifact::apply_targeted_patch_with_hook(
        &conn, &data, &conversation.id, &document.id, &document.version_id,
        &repo::artifact::PatchTargetSpec::WholeArtifact, &document.sha256, "after targeted", None,
        "agent", None, None, None, None, None, |_, _, _, _, _| Ok(()),
    ).unwrap();
    assert!(!noop);
    assert_eq!(changed.content, "after targeted");
    let proposal = repo::artifact::proposal_create(&conn, &data, &whole_document_proposal(&changed, "after proposal")).unwrap();
    let (changed, applied, noop) = repo::artifact::proposal_apply_with_hook(
        &conn, &data, &conversation.id, &proposal.id, |_, _, _, _, _| Ok(()),
    ).unwrap();
    assert!(!noop);
    assert_eq!(changed.content, "after proposal");
    assert_eq!(applied.status, crate::contract::ArtifactProposalStatus::Applied);
    assert_eq!(repo::artifact::history(&conn, &document.id).unwrap().len(), 3);
}

#[test]
fn webapp_backup_restore_keeps_file_backed_history_after_all_sources_move() {
    let fixture = Fixture::new("backup");
    let data = fixture.0.join("managed");
    fs::create_dir_all(&data).unwrap();
    let conn = db::open(&data.join("musecanvas.db")).unwrap();
    let (_, first, second, first_manifest, second_manifest) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("backup.zip");
    let exported =
        snapshot::export_backup(&conn, &data, &zip, 7, "test", ArchiveLimits::default()).unwrap();
    let old_image = first_manifest
        .files
        .iter()
        .find(|file| file.path == "assets/image.png")
        .unwrap();
    assert!(exported
        .manifest
        .files
        .iter()
        .any(|file| file.relative_path == store::blob_relative_path(&old_image.sha256).unwrap()));
    drop(conn);
    fs::rename(&data, fixture.0.join("old-data-moved")).unwrap();
    for label in ["v1", "v2"] {
        fs::rename(
            fixture.0.join(format!("source-{label}")),
            fixture.0.join(format!("source-{label}-moved")),
        )
        .unwrap();
    }
    let restored_data = fixture.0.join("restored");
    let mut restored = Connection::open_in_memory().unwrap();
    restore::restore_backup_confirmed(
        &mut restored,
        &restored_data,
        "musecanvas.db",
        &zip,
        &exported.sha256,
        db::latest_schema_version(),
        8,
        ArchiveLimits::default(),
    )
    .unwrap();
    let manifests = store::collect_version_manifests(&restored, &restored_data).unwrap();
    assert_eq!(manifests.len(), 2);
    let old = repo::artifact::read(
        &restored,
        &restored_data,
        &first.id,
        Some(&first.version_id),
    )
    .unwrap();
    assert_eq!(parse_manifest(&old.content).unwrap(), first_manifest);
    assert_eq!(
        store::read_file(&restored_data, &first_manifest, "assets/image.png").unwrap(),
        [0, 255, 1, 0, 128]
    );
    assert_eq!(
        store::read_file(&restored_data, &second_manifest, "assets/image.png").unwrap(),
        [0, 255, 2, 0, 128]
    );
    assert!(
        store::read_file(&restored_data, &first_manifest, "empty.bin")
            .unwrap()
            .is_empty()
    );
    let current: String = restored
        .query_row(
            "SELECT current_version_id FROM artifacts WHERE id=?1",
            [&second.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(current, second.version_id);
}

#[test]
fn webapp_project_transfer_materializes_binary_and_remaps_ids_without_mutating_manifests() {
    let fixture = Fixture::new("transfer");
    let data = fixture.0.join("managed");
    fs::create_dir_all(&data).unwrap();
    let conn = db::open(&data.join("musecanvas.db")).unwrap();
    let (project, _, _, first, second) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("project.zip");
    project_transfer::export_project_transfer_with_data_dir(
        &conn,
        &data,
        &project,
        zip.to_str().unwrap(),
        false,
    )
    .unwrap();
    drop(conn);
    fs::rename(&data, fixture.0.join("old-data-moved")).unwrap();
    for label in ["v1", "v2"] {
        fs::rename(
            fixture.0.join(format!("source-{label}")),
            fixture.0.join(format!("source-{label}-moved")),
        )
        .unwrap();
    }
    let destination = fixture.0.join("destination");
    fs::create_dir_all(&destination).unwrap();
    let target = db::open(&destination.join("musecanvas.db")).unwrap();
    let first_import =
        project_transfer::import_project_transfer_with_data_dir(&target, &destination, &zip)
            .unwrap();
    let second_import =
        project_transfer::import_project_transfer_with_data_dir(&target, &destination, &zip)
            .unwrap();
    assert_ne!(
        first_import.imported_project_id,
        second_import.imported_project_id
    );
    let manifests = store::collect_version_manifests(&target, &destination).unwrap();
    assert_eq!(manifests.len(), 4);
    assert_eq!(
        manifests
            .iter()
            .filter(|version| version.manifest == first)
            .count(),
        2
    );
    assert_eq!(
        manifests
            .iter()
            .filter(|version| version.manifest == second)
            .count(),
        2
    );
    for version in manifests {
        let document = repo::artifact::read(
            &target,
            &destination,
            &version.artifact_id,
            Some(&version.version_id),
        )
        .expect("migrated file-backed history must be readable through the normal repository");
        assert_eq!(parse_manifest(&document.content).unwrap(), version.manifest);
        let binary = store::read_file(&destination, &version.manifest, "assets/image.png").unwrap();
        assert_eq!(
            binary,
            if version.manifest == first {
                vec![0, 255, 1, 0, 128]
            } else {
                vec![0, 255, 2, 0, 128]
            }
        );
        store::load_preview_files(&destination, &version.manifest).unwrap();
    }
}

#[test]
fn webapp_file_backed_manifests_are_not_owned_by_asset_cleanup() {
    let fixture = Fixture::new("manifest-cleanup");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "cleanup owner").unwrap();
    let (document, manifest) = import_version(
        &conn,
        &data,
        &conversation.id,
        &fixture.site("large", true),
        None,
    );
    let relative: String = conn
        .query_row(
            "SELECT file_path FROM artifact_versions WHERE id=?1",
            [&document.version_id],
            |row| row.get(0),
        )
        .unwrap();
    conn.execute("INSERT INTO assets(id,sha256,original_name,kind,mime,size_bytes,relative_path,parse_status,ref_count,confirmed,created_at,updated_at) VALUES('manifest-alias',?1,'manifest','text','text/plain',?2,?3,'parsed',0,1,1,1)", params![document.sha256, document.content.len() as i64, relative]).unwrap();
    let preview = storage::preview_storage_cleanup(&conn).unwrap();
    assert!(
        !preview.quarantined_hashes.contains(&document.sha256),
        "an asset row cannot claim ownership of an immutable version manifest"
    );
    conn.execute("INSERT INTO storage_cleanup_previews(preview_id,quarantined_hashes_json,reclaimable_bytes,committed,created_at) VALUES('stale-manifest',?1,1,0,1)", [serde_json::to_string(&vec![&document.sha256]).unwrap()]).unwrap();
    let committed = storage::commit_storage_cleanup(&conn, &data, "stale-manifest").unwrap();
    assert_eq!(committed.reclaimable_bytes, 0);
    let loaded = repo::artifact::read(&conn, &data, &document.id, None).unwrap();
    assert_eq!(parse_manifest(&loaded.content).unwrap(), manifest);
}

#[test]
fn webapp_project_asset_paths_cannot_overwrite_immutable_objects() {
    let fixture = Fixture::new("transfer-namespace");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project_id, _, _, manifest, _) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("project.zip");
    project_transfer::export_project_transfer_with_data_dir(
        &conn,
        &data,
        &project_id,
        zip.to_str().unwrap(),
        false,
    )
    .unwrap();
    let original = archive_entries(&zip, &fixture.0.join("unpacked"));
    let victim = store::blob_relative_path(&manifest.files[0].sha256).unwrap();
    for (label, relative) in [
        ("blob", victim.as_str()),
        ("manifest", "artifacts/not-an-asset.txt"),
        ("database", "musecanvas.db"),
    ] {
        let entries = with_transfer_asset(original.clone(), relative, b"must not replace an artifact object");
        let damaged = fixture.0.join(format!("{label}.zip"));
        write_entries(&damaged, entries);
        let target = fixture.0.join(format!("target-{label}"));
        let empty = repo::test_conn();
        assert!(
            project_transfer::import_project_transfer_with_data_dir(&empty, &target, &damaged)
                .is_err(),
            "accepted asset destination in reserved {label} namespace"
        );
        assert!(!target.exists(), "invalid namespace must fail before disk staging");
        assert_eq!(empty.query_row("SELECT COUNT(*) FROM projects", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }
}

#[cfg(unix)]
#[test]
fn webapp_project_asset_parent_symlinks_cannot_alias_existing_blob_storage() {
    let fixture = Fixture::new("transfer-parent-alias");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project_id, _, _, _, _) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("project.zip");
    project_transfer::export_project_transfer_with_data_dir(&conn, &data, &project_id, zip.to_str().unwrap(), false).unwrap();
    let original = archive_entries(&zip, &fixture.0.join("unpacked"));
    let target = fixture.0.join("target");
    let target_conn = repo::test_conn();
    let conversation = repo::conversation::create(&target_conn, "existing victim").unwrap();
    let (victim, manifest) = import_version(&target_conn, &target, &conversation.id, &fixture.site("victim", false), None);
    let image = manifest.files.iter().find(|file| file.path == "assets/image.png").unwrap();
    fs::create_dir_all(target.join("assets")).unwrap();
    std::os::unix::fs::symlink(target.join("artifacts/webapp/blobs"), target.join("assets/alias")).unwrap();
    let entries = with_transfer_asset(original, &format!("assets/alias/{}", image.sha256), b"not the original blob");
    let damaged = fixture.0.join("alias.zip");
    write_entries(&damaged, entries);
    assert!(project_transfer::import_project_transfer_with_data_dir(&target_conn, &target, &damaged).is_err());
    assert_eq!(target_conn.query_row("SELECT COUNT(*) FROM projects", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(repo::artifact::read(&target_conn, &target, &victim.id, None).unwrap().content, victim.content);
    assert_eq!(store::read_file(&target, &manifest, "assets/image.png").unwrap(), [0, 255, 2, 0, 128]);
}

#[test]
fn webapp_project_current_version_must_belong_to_the_declared_artifact() {
    let fixture = Fixture::new("transfer-current-owner");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project_id, _, _, _, _) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("project.zip");
    project_transfer::export_project_transfer_with_data_dir(&conn, &data, &project_id, zip.to_str().unwrap(), false).unwrap();
    let mut entries = archive_entries(&zip, &fixture.0.join("unpacked"));
    let mut outer: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let mut project: Value = serde_json::from_slice(&entries["project.json"]).unwrap();
    project["artifacts"][0]["currentVersionId"] = project["conversations"][0]["id"].clone();
    let bytes = serde_json::to_vec(&project).unwrap();
    outer["checksums"]["project.json"] = sha256_bytes(&bytes).into();
    entries.insert("project.json".into(), bytes);
    entries.insert("manifest.json".into(), serde_json::to_vec(&outer).unwrap());
    let damaged = fixture.0.join("wrong-current-owner.zip");
    write_entries(&damaged, entries);
    let empty = repo::test_conn();
    let target = fixture.0.join("target");
    assert!(project_transfer::import_project_transfer_with_data_dir(&empty, &target, &damaged).is_err());
    assert!(!target.exists(), "invalid version links must fail before disk staging");
    assert_eq!(empty.query_row("SELECT COUNT(*) FROM artifacts", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn webapp_backup_export_rejects_hash_valid_non_utf8_text_blobs() {
    let fixture = Fixture::new("backup-text-integrity");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "text integrity").unwrap();
    let (document, mut manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("text", false), None);
    let invalid_text = [0xff, 0xfe];
    let digest = sha256_bytes(&invalid_text);
    store::persist_blob(&data, &digest, &invalid_text).unwrap();
    let file = manifest.files.iter_mut().find(|file| file.path == "assets/app.js").unwrap();
    file.sha256 = digest;
    file.size_bytes = invalid_text.len() as u64;
    manifest.tree_hash = super::manifest::compute_tree_hash(&manifest.entry_point, &manifest.files).unwrap();
    let content = manifest.to_content().unwrap();
    conn.execute("UPDATE artifact_versions SET content=?1,sha256=?2 WHERE id=?3", params![content, sha256_bytes(content.as_bytes()), document.version_id]).unwrap();
    let destination = fixture.0.join("invalid-text.zip");
    assert!(snapshot::export_backup(&conn, &data, &destination, 1, "test", ArchiveLimits::default()).is_err());
    assert!(!destination.exists(), "an unusable typed snapshot must not be exported as a successful backup");
}

#[test]
fn webapp_backup_and_transfer_exports_cannot_replace_managed_objects() {
    let fixture = Fixture::new("export-managed-object");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project, _, _, first, _) = history(&conn, &fixture, &data);
    let victim = &first.files[0];
    let path = data.join(store::blob_relative_path(&victim.sha256).unwrap());
    let before = fs::read(&path).unwrap();
    assert!(snapshot::export_backup_with_overwrite(&conn, &data, &path, 1, "test", ArchiveLimits::default(), true).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(project_transfer::export_project_transfer_with_data_dir(&conn, &data, &project, path.to_str().unwrap(), true).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn webapp_full_restore_rejects_invalid_trees_and_history_graphs_before_publication() {
    let fixture = Fixture::new("restore-inconsistent");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "restore consistency").unwrap();
    let (first, manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("first", false), None);
    let (second, _) = import_version(&conn, &data, &conversation.id, &fixture.site("second", false), Some(&first));
    let zip = fixture.0.join("backup.zip");
    snapshot::export_backup(&conn, &data, &zip, 1, "test", ArchiveLimits::default()).unwrap();
    let original = archive_entries(&zip, &fixture.0.join("unpacked"));
    for mode in ["tree-hash", "file-limit", "current-owner", "parent-cycle"] {
        let mut entries = original.clone();
        let staged_db = fixture.0.join(format!("{mode}.db"));
        fs::write(&staged_db, &entries[DB_ENTRY_PATH]).unwrap();
        let staged = Connection::open(&staged_db).unwrap();
        match mode {
            "current-owner" => { staged.execute("UPDATE artifacts SET current_version_id=?1 WHERE id=?2", params![conversation.id, first.id]).unwrap(); }
            "parent-cycle" => { staged.execute("UPDATE artifact_versions SET parent_id=?1 WHERE id=?2", params![second.version_id, first.version_id]).unwrap(); }
            _ => {
                let mut invalid = manifest.clone();
                if mode == "tree-hash" { invalid.tree_hash = "0".repeat(64); }
                else {
                    invalid.files[0].size_bytes = super::MAX_FILE_BYTES + 1;
                    invalid.tree_hash = super::manifest::compute_tree_hash(&invalid.entry_point, &invalid.files).unwrap();
                }
                let content = serde_json::to_string(&invalid).unwrap();
                staged.execute("UPDATE artifact_versions SET content=?1,sha256=?2 WHERE id=?3", params![content, sha256_bytes(content.as_bytes()), first.version_id]).unwrap();
            }
        }
        drop(staged);
        let bytes = fs::read(staged_db).unwrap();
        let mut outer: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
        let db_entry = outer["files"].as_array_mut().unwrap().iter_mut().find(|entry| entry["relativePath"] == DB_ENTRY_PATH).unwrap();
        db_entry["sha256"] = sha256_bytes(&bytes).into();
        db_entry["sizeBytes"] = (bytes.len() as u64).into();
        entries.insert(DB_ENTRY_PATH.into(), bytes);
        entries.insert("manifest.json".into(), serde_json::to_vec(&outer).unwrap());
        let damaged = fixture.0.join(format!("{mode}.zip"));
        write_entries(&damaged, entries);
        let target = fixture.0.join(format!("target-{mode}"));
        let mut empty = Connection::open_in_memory().unwrap();
        let digest = sha256_bytes(&fs::read(&damaged).unwrap());
        assert!(restore::restore_backup_confirmed(&mut empty, &target, "musecanvas.db", &damaged, &digest, db::latest_schema_version(), 2, ArchiveLimits::default()).is_err(), "accepted {mode}");
        assert!(!target.exists(), "{mode} must fail before publishing a database or files");
        assert_eq!(empty.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }
}

#[test]
fn webapp_revert_branch_and_copy_share_the_original_tree_without_private_blob_copies() {
    let fixture = Fixture::new("history-tree-sharing");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "original").unwrap();
    let (first, first_manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("first", true), None);
    let (second, second_manifest) = import_version(&conn, &data, &conversation.id, &fixture.site("second", false), Some(&first));
    let objects = || fs::read_dir(data.join("artifacts/webapp/blobs")).unwrap().map(|entry| entry.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
    let before = objects();
    let branch = repo::artifact::create_branch(&conn, &data, &conversation.id, &first.id, &first.version_id, Some("old tree"), &first.content, None, "user").unwrap();
    assert_eq!(branch.parent_version_id.as_deref(), Some(first.version_id.as_str()));
    assert_eq!(repo::artifact::read(&conn, &data, &first.id, None).unwrap().version_id, second.version_id);
    let reverted = repo::artifact::revert(&conn, &data, &first.id, &second.version_id, &first.version_id).unwrap();
    assert_eq!(reverted.reverted_from_version_id.as_deref(), Some(first.version_id.as_str()));
    let destination = repo::conversation::create(&conn, "copy").unwrap();
    let copied = repo::artifact::copy_imported_webapp(&conn, &data, &branch.id, &branch.version_id, &destination.id).unwrap();
    assert_eq!(objects(), before, "version/snapshot references must not copy immutable site bytes");
    assert_eq!(store::collect_version_manifests(&conn, &data).unwrap().len(), 5);
    for document in [&first, &branch, &reverted, &copied] {
        assert_eq!(parse_manifest(&document.content).unwrap(), first_manifest);
        assert_eq!(store::read_file(&data, &first_manifest, "assets/image.png").unwrap(), [0, 255, 1, 0, 128]);
    }
    assert_eq!(parse_manifest(&repo::artifact::read(&conn, &data, &second.id, Some(&second.version_id)).unwrap().content).unwrap(), second_manifest);
    // Purging the original conversation removes only its private manifest files,
    // never a tree still referenced by the explicit copy.
    let private_files = repo::artifact::file_paths_for_conversation(&conn, &data, &conversation.id).unwrap();
    conn.execute("DELETE FROM conversations WHERE id=?1", [&conversation.id]).unwrap();
    repo::artifact::remove_files(&private_files).unwrap();
    let retained = repo::artifact::read(&conn, &data, &copied.id, None).unwrap();
    assert_eq!(parse_manifest(&retained.content).unwrap(), first_manifest);
    assert_eq!(store::read_file(&data, &first_manifest, "assets/image.png").unwrap(), [0, 255, 1, 0, 128]);
}

#[test]
fn webapp_missing_or_corrupt_project_blobs_are_rejected_before_any_publication() {
    let fixture = Fixture::new("corrupt-transfer");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project, _, _, _, _) = history(&conn, &fixture, &data);
    let zip = fixture.0.join("project.zip");
    project_transfer::export_project_transfer_with_data_dir(
        &conn,
        &data,
        &project,
        zip.to_str().unwrap(),
        false,
    )
    .unwrap();
    let original = archive_entries(&zip, &fixture.0.join("unpacked"));
    for mode in ["missing", "corrupt", "missing-optional-index"] {
        let mut entries = original.clone();
        let mut outer: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
        let mut project: Value = serde_json::from_slice(&entries["project.json"]).unwrap();
        let key = project["webappBlobs"][0]["blobKey"]
            .as_str()
            .unwrap()
            .to_owned();
        match mode {
            "missing" => {
                entries.remove(&key);
                outer["checksums"].as_object_mut().unwrap().remove(&key);
            }
            "corrupt" => {
                entries.insert(key.clone(), b"corrupt".to_vec());
                outer["checksums"][&key] = sha256_bytes(b"corrupt").into();
            }
            _ => {
                project.as_object_mut().unwrap().remove("webappBlobs");
            }
        }
        let project_bytes = serde_json::to_vec(&project).unwrap();
        outer["checksums"]["project.json"] = sha256_bytes(&project_bytes).into();
        entries.insert("project.json".into(), project_bytes);
        entries.insert("manifest.json".into(), serde_json::to_vec(&outer).unwrap());
        let damaged = fixture.0.join(format!("{mode}.zip"));
        write_entries(&damaged, entries);
        let empty = repo::test_conn();
        let target = fixture.0.join(format!("target-{mode}"));
        assert!(
            project_transfer::import_project_transfer_with_data_dir(&empty, &target, &damaged)
                .is_err()
        );
        assert!(
            !target.exists(),
            "corrupt typed bundle must not write managed storage"
        );
        assert_eq!(
            empty
                .query_row("SELECT COUNT(*) FROM projects", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn webapp_full_backup_missing_unlisted_blob_fails_typed_reference_validation() {
    let fixture = Fixture::new("corrupt-backup");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    history(&conn, &fixture, &data);
    let zip = fixture.0.join("backup.zip");
    snapshot::export_backup(&conn, &data, &zip, 1, "test", ArchiveLimits::default()).unwrap();
    let mut entries = archive_entries(&zip, &fixture.0.join("unpacked"));
    let omitted = entries
        .keys()
        .find(|key| key.starts_with(store::BLOB_PREFIX))
        .unwrap()
        .clone();
    entries.remove(&omitted);
    let mut manifest: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    manifest["files"]
        .as_array_mut()
        .unwrap()
        .retain(|entry| entry["relativePath"].as_str() != Some(&omitted));
    entries.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    let damaged = fixture.0.join("missing-typed-blob.zip");
    write_entries(&damaged, entries);
    assert!(restore::inspect_backup(
        &damaged,
        db::latest_schema_version(),
        ArchiveLimits::default()
    )
    .is_err());
}

#[test]
fn webapp_history_usage_and_reserved_namespace_survive_asset_cleanup() {
    let fixture = Fixture::new("cleanup");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let (project, _, _, first, _) = history(&conn, &fixture, &data);
    let old_image = first
        .files
        .iter()
        .find(|file| file.path == "assets/image.png")
        .unwrap();
    let usage = storage::report_storage_usage_with_data_dir(&conn, &data).unwrap();
    let historical = usage
        .iter()
        .find(|entry| entry.hash == old_image.sha256)
        .unwrap();
    assert!(historical.ref_count > 0);
    assert_eq!(historical.project_ids, vec![project]);
    let relative = store::blob_relative_path(&old_image.sha256).unwrap();
    conn.execute("INSERT INTO assets(id,sha256,original_name,kind,mime,size_bytes,relative_path,parse_status,ref_count,confirmed,created_at,updated_at) VALUES('reserved',?1,'x','image','image/png',5,?2,'parsed',0,1,1,1)", params![old_image.sha256, relative]).unwrap();
    let preview = storage::preview_storage_cleanup(&conn).unwrap();
    assert!(!preview.quarantined_hashes.contains(&old_image.sha256));
    conn.execute("INSERT INTO storage_cleanup_previews(preview_id,quarantined_hashes_json,reclaimable_bytes,committed,created_at) VALUES('forced',?1,5,0,1)", [serde_json::to_string(&vec![&old_image.sha256]).unwrap()]).unwrap();
    let result = storage::commit_storage_cleanup(&conn, &data, "forced").unwrap();
    assert_eq!(result.reclaimable_bytes, 0);
    assert_eq!(
        store::read_file(&data, &first, "assets/image.png").unwrap(),
        [0, 255, 1, 0, 128]
    );
    #[cfg(unix)]
    {
        conn.execute("DELETE FROM assets WHERE id='reserved'", [])
            .unwrap();
        fs::create_dir_all(data.join("assets")).unwrap();
        std::os::unix::fs::symlink(
            data.join("artifacts/webapp/blobs"),
            data.join("assets/alias"),
        )
        .unwrap();
        conn.execute("INSERT INTO assets(id,sha256,original_name,kind,mime,size_bytes,relative_path,parse_status,ref_count,confirmed,created_at,updated_at) VALUES('alias',?1,'x','image','image/png',5,?2,'parsed',0,1,1,1)", params![old_image.sha256, format!("assets/alias/{}", old_image.sha256)]).unwrap();
        let preview = storage::preview_storage_cleanup(&conn).unwrap();
        storage::commit_storage_cleanup(&conn, &data, &preview.preview_id).unwrap();
        assert_eq!(
            store::read_file(&data, &first, "assets/image.png").unwrap(),
            [0, 255, 1, 0, 128]
        );
    }
}

#[test]
fn webapp_reference_scanner_never_guesses_from_other_artifact_json() {
    let fixture = Fixture::new("typed-only");
    let data = fixture.0.join("managed");
    let conn = repo::test_conn();
    let conversation = repo::conversation::create(&conn, "JSON data").unwrap();
    let manifest = scan_directory(&fixture.site("not-imported", false))
        .unwrap()
        .manifest;
    repo::artifact::create(
        &conn,
        &data,
        &conversation.id,
        crate::contract::ArtifactType::Markdown,
        "ordinary JSON",
        &serde_json::to_string(&manifest).unwrap(),
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    assert!(store::collect_version_manifests(&conn, &data)
        .unwrap()
        .is_empty());
    let exported = snapshot::export_backup(
        &conn,
        &data,
        &fixture.0.join("json-only.zip"),
        1,
        "test",
        ArchiveLimits::default(),
    )
    .unwrap();
    assert!(!exported
        .manifest
        .files
        .iter()
        .any(|entry| entry.relative_path.starts_with(store::BLOB_PREFIX)));
}
