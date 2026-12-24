//! Behavioral imported-dist storage, integrity, and persistence round trips.
use musecanvas_lib::backup::archive::{extract_zip_archive, ArchiveLimits};
use musecanvas_lib::webapp::{parse_manifest, scan_directory, store, MAX_FILES, MAX_FILE_BYTES};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new(label: &str) -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("mc-webapp-{label}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn site(&self) -> PathBuf {
        let site = self.0.join("dist");
        fs::create_dir_all(site.join("assets/嵌套")).unwrap();
        fs::write(
            site.join("index.html"),
            b"<!doctype html><script type=\"module\" src=\"./assets/main.js\"></script>",
        )
        .unwrap();
        fs::write(
            site.join("assets/main.js"),
            b"import './style.css'; import('./nested.js');",
        )
        .unwrap();
        fs::write(site.join("assets/nested.js"), b"export const answer = 42;").unwrap();
        fs::write(
            site.join("assets/style.css"),
            b"body { background: url('./\xe5\xb5\x8c\xe5\xa5\x97/image.png'); }",
        )
        .unwrap();
        fs::write(site.join("assets/嵌套/image.png"), [0, 255, 1, 254, 0, 128]).unwrap();
        fs::write(site.join("assets/font.woff2"), [119, 79, 70, 50, 0, 255]).unwrap();
        fs::write(site.join("empty.bin"), []).unwrap();
        site
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn webapp_frozen_snapshot_survives_source_removal_and_exports_real_binary_zip() {
    let fixture = Fixture::new("freeze");
    let site = fixture.site();
    let prepared = scan_directory(&site).unwrap();
    let content = serde_json::to_string(prepared.manifest()).unwrap();
    let manifest = parse_manifest(&content).unwrap();
    assert_eq!(manifest.entry_point, "index.html");
    assert_eq!(manifest.payload_kind, "importedDist");
    assert_eq!(manifest.files.len(), 7);
    assert!(manifest
        .files
        .windows(2)
        .all(|pair| pair[0].path < pair[1].path));
    fs::write(
        site.join("assets/嵌套/image.png"),
        b"changed after preflight",
    )
    .unwrap();
    fs::rename(&site, fixture.path().join("original-removed")).unwrap();
    let data = fixture.path().join("managed");
    store::persist_prepared(&data, &prepared).unwrap();
    assert_eq!(prepared.manifest, manifest);
    assert_eq!(
        store::read_file(&data, &manifest, "assets/嵌套/image.png").unwrap(),
        [0, 255, 1, 254, 0, 128]
    );
    assert!(store::read_file(&data, &manifest, "empty.bin")
        .unwrap()
        .is_empty());
    assert!(store::read_file(&data, &manifest, "../index.html").is_err());
    assert!(store::read_file(&data, &manifest, "not-listed.js").is_err());
    let files = store::load_preview_files(&data, &manifest).unwrap();
    assert_eq!(files["assets/main.js"].0, "text/javascript");
    assert_eq!(files["assets/font.woff2"].0, "font/woff2");
    let zip = fixture.path().join("runnable-site.zip");
    store::export_snapshot(&data, &manifest, &zip, false).unwrap();
    assert!(store::export_snapshot(&data, &manifest, &zip, false).is_err());
    let extracted = fixture.path().join("extracted");
    extract_zip_archive(&zip, &extracted, ArchiveLimits::default()).unwrap();
    assert_eq!(
        fs::read(extracted.join("assets/嵌套/image.png")).unwrap(),
        [0, 255, 1, 254, 0, 128]
    );
    assert!(fs::read_to_string(extracted.join("assets/main.js"))
        .unwrap()
        .contains("import('./nested.js')"));
    assert!(extracted.join("empty.bin").is_file());
}

#[test]
fn webapp_manifest_rejects_unknown_fields_unsorted_duplicates_paths_hashes_and_mime() {
    let fixture = Fixture::new("manifest");
    let prepared = scan_directory(&fixture.site()).unwrap();
    let good = serde_json::to_value(prepared.manifest()).unwrap();
    let mut cases = Vec::new();
    let mut unknown = good.clone();
    unknown["blobPath"] = "/etc/passwd".into();
    cases.push(unknown);
    let mut nested = good.clone();
    nested["files"][0]["blobPath"] = "../bad".into();
    cases.push(nested);
    let mut unsorted = good.clone();
    unsorted["files"].as_array_mut().unwrap().reverse();
    cases.push(unsorted);
    let mut duplicate = good.clone();
    let first = duplicate["files"][0].clone();
    duplicate["files"].as_array_mut().unwrap().insert(0, first);
    cases.push(duplicate);
    for path in [
        "../outside",
        "/index.html",
        "C:/secret",
        "assets\\a.js",
        "assets/%2f.js",
        "CON.txt",
        "assets/name.",
    ] {
        let mut bad = good.clone();
        bad["files"][0]["path"] = path.into();
        cases.push(bad);
    }
    let mut hash = good.clone();
    hash["files"][0]["sha256"] = "0".into();
    cases.push(hash);
    let mut uppercase_hash = good.clone();
    uppercase_hash["treeHash"] = "A".repeat(64).into();
    cases.push(uppercase_hash);
    let mut mime = good.clone();
    mime["files"][0]["mimeType"] = "text/html\r\nX-Bad: true".into();
    cases.push(mime);
    let mut size = good.clone();
    size["files"][0]["sizeBytes"] = (MAX_FILE_BYTES + 1).into();
    cases.push(size);
    let mut entry = good.clone();
    entry["entryPoint"] = "other.html".into();
    cases.push(entry);
    let mut version = good.clone();
    version["formatVersion"] = 2.into();
    cases.push(version);
    let mut kind = good.clone();
    kind["payloadKind"] = "sourceProject".into();
    cases.push(kind);
    let mut tamper = good.clone();
    tamper["files"][0]["sizeBytes"] = 1.into();
    cases.push(tamper);
    for (index, case) in cases.iter().enumerate() {
        assert!(
            parse_manifest(&case.to_string()).is_err(),
            "accepted invalid manifest case {index}"
        );
    }
    assert!(parse_manifest(&" ".repeat(2 * 1024 * 1024 + 1)).is_err());
    let reparsed = parse_manifest(&good.to_string()).unwrap();
    assert_eq!(&reparsed, prepared.manifest());
}

#[test]
fn webapp_import_excludes_secrets_source_maps_and_dependency_directories() {
    let fixture = Fixture::new("exclusions");
    let site = fixture.site();
    for dir in [".git", "node_modules", ".aws", ".ssh"] {
        fs::create_dir_all(site.join(dir)).unwrap();
        fs::write(site.join(dir).join("secret.txt"), b"sensitive").unwrap();
    }
    for path in [
        ".env",
        ".env.production",
        ".npmrc",
        ".netrc",
        "credentials.json",
        "auth.json",
        "private.key",
        "assets/main.js.map",
    ] {
        fs::write(site.join(path), b"must not import").unwrap();
    }
    let prepared = scan_directory(&site).unwrap();
    assert_eq!(prepared.manifest().files.len(), 7);
    assert!(!prepared.warnings().is_empty());
    assert!(!serde_json::to_string(prepared.manifest())
        .unwrap()
        .contains("sensitive"));
}

#[test]
fn webapp_import_rejects_missing_entry_root_relative_paths_and_quotas() {
    let fixture = Fixture::new("limits");
    let site = fixture.site();
    fs::remove_file(site.join("index.html")).unwrap();
    assert!(scan_directory(&site).is_err());
    for html in [
        "<script src='/assets/main.js'></script>",
        "<link href=/assets/main.css>",
        "<img src=\"//example.test/a.png\">",
    ] {
        fs::write(site.join("index.html"), html).unwrap();
        assert!(
            scan_directory(&site).is_err(),
            "accepted unsupported root-relative reference: {html}"
        );
    }
    fs::write(site.join("index.html"), "<h1>OK</h1>").unwrap();
    fs::write(
        site.join("assets/style.css"),
        "body{background:url(/assets/a.png)}",
    )
    .unwrap();
    assert!(scan_directory(&site).is_err());
    fs::write(site.join("assets/style.css"), "").unwrap();
    let large = fs::File::create(site.join("oversize.bin")).unwrap();
    large.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert!(scan_directory(&site).is_err());
    fs::remove_file(site.join("oversize.bin")).unwrap();
    for i in 0..MAX_FILES {
        fs::write(site.join(format!("extra-{i}.txt")), []).unwrap();
    }
    assert!(scan_directory(&site).is_err());
}

#[test]
fn webapp_import_accepts_hash_router_definitions_and_freezes_the_original_bytes() {
    let fixture = Fixture::new("hash-router");
    let site = fixture.site();
    let js = br#"import './style.css'; const routes = [{path: '/'}, {path: "/about"}]; const note = '/not-a-resource';"#;
    fs::write(site.join("assets/main.js"), js).unwrap();
    let prepared = scan_directory(&site).expect("hash-router route strings are not resource URLs");
    assert_eq!(prepared.files()["assets/main.js"], js);
}

#[test]
fn webapp_import_preflights_the_same_entry_and_base_constraints_as_preview() {
    let fixture = Fixture::new("entry-preflight");
    let site = fixture.site();
    for html in [
        "",
        " \r\n\t ",
        "<base href='./'><h1>Do not silently change URL resolution</h1>",
        "<script src='&#x2f;assets/main.js'></script>",
        "<script src='&#47assets/main.js'></script>",
    ] {
        fs::write(site.join("index.html"), html).unwrap();
        assert!(
            scan_directory(&site).is_err(),
            "accepted incompatible entry: {html:?}"
        );
    }
}

#[test]
fn webapp_manifest_paths_reject_names_the_preview_protocol_cannot_address_safely() {
    use musecanvas_lib::webapp::manifest::{compute_tree_hash, mime_for_path};
    let fixture = Fixture::new("protocol-paths");
    let prepared = scan_directory(&fixture.site()).unwrap();
    for path in [
        "assets/name\u{202e}.txt",
        "assets/name\u{2066}.txt",
        "assets/name\u{2215}part.txt",
        "assets/name\u{2044}part.txt",
        "assets/name\u{ff0f}part.txt",
        "assets/name\u{ff3c}part.txt",
        "assets/COM\u{b9}.txt",
        "assets/LPT\u{b3}.txt",
    ] {
        let mut manifest = prepared.manifest().clone();
        let file = manifest
            .files
            .iter_mut()
            .find(|file| file.path == "assets/main.js")
            .unwrap();
        file.path = path.into();
        let (mime, text) = mime_for_path(path);
        file.mime_type = mime.into();
        file.text = text;
        manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
        manifest.tree_hash = compute_tree_hash("index.html", &manifest.files).unwrap();
        assert!(
            parse_manifest(&serde_json::to_string(&manifest).unwrap()).is_err(),
            "accepted {path:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn webapp_import_and_blob_reads_reject_symlinks_including_parent_components() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new("links");
    let site = fixture.site();
    let outside = fixture.path().join("outside.txt");
    fs::write(&outside, b"outside").unwrap();
    symlink(&outside, site.join("escape.txt")).unwrap();
    assert!(scan_directory(&site).is_err());
    fs::remove_file(site.join("escape.txt")).unwrap();
    symlink(&site, fixture.path().join("linked-dist")).unwrap();
    assert!(scan_directory(&fixture.path().join("linked-dist")).is_err());
    symlink(fixture.path(), fixture.path().join("linked-parent")).unwrap();
    assert!(scan_directory(&fixture.path().join("linked-parent/dist")).is_err());
    let prepared = scan_directory(&site).unwrap();
    let data = fixture.path().join("managed");
    store::persist_prepared(&data, &prepared).unwrap();
    let manifest = prepared.manifest;
    let entry = manifest
        .files
        .iter()
        .find(|f| f.path == "index.html")
        .unwrap();
    let blob = data.join("artifacts/webapp/blobs").join(&entry.sha256);
    assert!(store::export_snapshot(&data, &manifest, &blob, true).is_err());
    fs::remove_file(&blob).unwrap();
    symlink(&outside, &blob).unwrap();
    assert!(store::read_file(&data, &manifest, "index.html").is_err());
}

#[test]
fn webapp_blob_integrity_is_verified_on_read_and_existing_blobs_are_never_overwritten() {
    let fixture = Fixture::new("corrupt");
    let site = fixture.site();
    let data = fixture.path().join("managed");
    let prepared = scan_directory(&site).unwrap();
    store::persist_prepared(&data, &prepared).unwrap();
    let manifest = prepared.manifest;
    let entry = manifest
        .files
        .iter()
        .find(|f| f.path == "index.html")
        .unwrap();
    let blob = data.join("artifacts/webapp/blobs").join(&entry.sha256);
    let corrupt = vec![b'x'; entry.size_bytes as usize];
    fs::write(&blob, &corrupt).unwrap();
    assert!(store::read_file(&data, &manifest, "index.html").is_err());
    assert!(store::persist_prepared(&data, &scan_directory(&site).unwrap()).is_err());
    assert_eq!(fs::read(&blob).unwrap(), corrupt);
}

#[test]
fn webapp_mutated_public_prepared_fields_cannot_publish_unverified_files() {
    let fixture = Fixture::new("prepared-tamper");
    let mut prepared = scan_directory(&fixture.site()).unwrap();
    prepared
        .files
        .insert("index.html".into(), b"changed frozen payload".to_vec());
    let data = fixture.path().join("must-not-exist");
    assert!(store::persist_prepared(&data, &prepared).is_err());
    assert!(!data.exists());
}

#[test]
fn webapp_case_colliding_files_and_directory_spellings_are_rejected() {
    let fixture = Fixture::new("portable-collisions");
    let site = fixture.site();
    let prepared = scan_directory(&site).unwrap();
    let mut manifest = prepared.manifest.clone();
    let mut duplicate = manifest
        .files
        .iter()
        .find(|file| file.path == "assets/main.js")
        .unwrap()
        .clone();
    duplicate.path = "assets/Main.js".into();
    manifest.files.push(duplicate);
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    manifest.tree_hash =
        musecanvas_lib::webapp::manifest::compute_tree_hash("index.html", &manifest.files).unwrap();
    assert!(parse_manifest(&serde_json::to_string(&manifest).unwrap()).is_err());
    let mut manifest = prepared.manifest;
    manifest
        .files
        .iter_mut()
        .find(|file| file.path == "assets/style.css")
        .unwrap()
        .path = "Assets/style.css".into();
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    manifest.tree_hash =
        musecanvas_lib::webapp::manifest::compute_tree_hash("index.html", &manifest.files).unwrap();
    assert!(parse_manifest(&serde_json::to_string(&manifest).unwrap()).is_err());
}

#[test]
fn webapp_total_byte_quota_is_enforced_before_publishing() {
    let fixture = Fixture::new("total-quota");
    let site = fixture.site();
    for index in 0..5 {
        fs::File::create(site.join(format!("large-{index}.bin")))
            .unwrap()
            .set_len(MAX_FILE_BYTES)
            .unwrap();
    }
    assert!(scan_directory(&site).is_err());
}

#[test]
fn webapp_concurrent_blob_publication_is_immutable_and_leaves_no_owned_temps() {
    let fixture = Fixture::new("concurrent-blobs");
    let data = fixture.path().join("managed");
    let bytes = [0, 255, 1, 0, 128, 42];
    let hash = musecanvas_lib::backup::manifest::sha256_bytes(&bytes);
    std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..8 {
            threads.push(scope.spawn(|| store::persist_blob(&data, &hash, &bytes)));
        }
        for thread in threads {
            thread.join().unwrap().unwrap();
        }
    });
    assert_eq!(
        store::read_blob_by_hash(&data, &hash, bytes.len() as u64).unwrap(),
        bytes
    );
    let entries: Vec<_> = fs::read_dir(data.join("artifacts/webapp/blobs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from(hash)]);
}

#[cfg(unix)]
#[test]
fn webapp_socket_and_blob_parent_symlink_are_rejected() {
    let short_site = PathBuf::from(format!(
        "/tmp/mc-ws-{}",
        &uuid::Uuid::now_v7().simple().to_string()[..8]
    ));
    fs::create_dir_all(&short_site).unwrap();
    fs::write(short_site.join("index.html"), b"<!doctype html>").unwrap();
    let socket = short_site.join("s");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let err = scan_directory(&short_site).unwrap_err();
    assert!(err.message.contains("sockets"), "unexpected error: {}", err.message);
    drop(listener);
    let _ = fs::remove_dir_all(&short_site);

    let fixture = Fixture::new("special-files");
    let site = fixture.site();
    let prepared = scan_directory(&site).unwrap();
    let data = fixture.path().join("managed");
    store::persist_prepared(&data, &prepared).unwrap();
    let blobs = data.join("artifacts/webapp/blobs");
    let relocated = fixture.path().join("relocated-blobs");
    fs::rename(&blobs, &relocated).unwrap();
    std::os::unix::fs::symlink(&relocated, &blobs).unwrap();
    assert!(store::read_file(&data, &prepared.manifest, "index.html").is_err());
}
