//! Linux acceptance: kill a separate process during the real restore/rollback
//! implementation, then recover via a fresh process and the ordinary db::open.
//! The rename interceptor is loaded only into test children; no production hook.
#![cfg(target_os = "linux")]

use musecanvas_lib::{attachments, backup, contract, db, repo};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const JOURNAL: &str = ".musecanvas-restore-journal.json";

#[derive(Deserialize, Serialize)]
struct Dataset {
    conversation: String,
    title: String,
    artifact: String,
    version: String,
    artifact_path: String,
    content: String,
    legacy_path: String,
    legacy_bytes: String,
    attachment_path: String,
    attachment_sha256: String,
    attachment_bytes: String,
}

fn create_dataset(directory: &Path, label: &str) -> Dataset {
    fs::create_dir_all(directory).unwrap();
    let conn = db::open(&directory.join("musecanvas.db")).unwrap();
    let conversation = repo::conversation::create(&conn, label).unwrap();
    let content = format!("{label} large artifact\n").repeat(50_000);
    let artifact = repo::artifact::create(
        &conn,
        directory,
        &conversation.id,
        contract::ArtifactType::Markdown,
        label,
        &content,
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let artifact_path = conn
        .query_row(
            "SELECT file_path FROM artifact_versions WHERE id=?1",
            [&artifact.version_id],
            |r| r.get(0),
        )
        .unwrap();
    let legacy_path = format!("assets/{label}.txt");
    let legacy_bytes = format!("{label} legacy resource bytes\n");
    fs::create_dir_all(directory.join("assets")).unwrap();
    fs::write(directory.join(&legacy_path), &legacy_bytes).unwrap();
    let hash = format!("{:x}", Sha256::digest(legacy_bytes.as_bytes()));
    repo::asset::upsert_by_sha256(
        &conn,
        repo::asset::UpsertAssetInput {
            sha256: &hash,
            original_name: "legacy.txt",
            kind: contract::AssetKind::Text,
            mime: "text/plain",
            size_bytes: legacy_bytes.len() as u64,
            relative_path: &legacy_path,
            parse_status: contract::AssetParseStatus::Parsed,
            parse_error: None,
            meta: None,
            confirmed: true,
        },
    )
    .unwrap();
    let attachment_bytes = format!("{label} content-addressed attachment bytes\n");
    let object = attachments::store::store_bytes(
        directory,
        attachment_bytes.as_bytes(),
        attachments::sniff::AssetKind::Text,
    )
    .unwrap();
    repo::asset::upsert_by_sha256(
        &conn,
        repo::asset::UpsertAssetInput {
            sha256: &object.sha256,
            original_name: "attachment.txt",
            kind: contract::AssetKind::Text,
            mime: "text/plain",
            size_bytes: object.size_bytes,
            relative_path: &object.relative_path,
            parse_status: contract::AssetParseStatus::Parsed,
            parse_error: None,
            meta: None,
            confirmed: true,
        },
    )
    .unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    Dataset {
        conversation: conversation.id,
        title: label.into(),
        artifact: artifact.id,
        version: artifact.version_id,
        artifact_path,
        content,
        legacy_path,
        legacy_bytes,
        attachment_path: object.relative_path,
        attachment_sha256: object.sha256,
        attachment_bytes,
    }
}

fn read_dataset(root: &Path, label: &str) -> Dataset {
    serde_json::from_slice(&fs::read(root.join(format!("{label}.json"))).unwrap()).unwrap()
}

fn assert_dataset(conn: &Connection, directory: &Path, expected: &Dataset, absent: &Dataset) {
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        conn.query_row(
            "SELECT title FROM conversations WHERE id=?1",
            [&expected.conversation],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        expected.title
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM conversations WHERE id=?1",
            [&absent.conversation],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        repo::artifact::read(conn, directory, &expected.artifact, Some(&expected.version))
            .unwrap()
            .content,
        expected.content
    );
    assert_eq!(
        fs::read_to_string(directory.join(&expected.legacy_path)).unwrap(),
        expected.legacy_bytes
    );
    assert_eq!(
        attachments::store::read_object_bytes(
            directory,
            &expected.attachment_path,
            &expected.attachment_sha256
        )
        .unwrap(),
        expected.attachment_bytes.as_bytes()
    );
    assert!(!directory.join(&absent.artifact_path).exists());
    assert!(!directory.join(&absent.legacy_path).exists());
    assert!(!directory.join(&absent.attachment_path).exists());
}

// An ordinary test entrypoint is reused by subprocesses, never an app feature.
#[test]
fn restore_process_child() {
    let Ok(mode) = std::env::var("MC_RESTORE_TEST_CHILD") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("MC_RESTORE_TEST_ROOT").unwrap());
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("mc-kill-"));
    let live = root.join("live");
    match mode.as_str() {
        "restore" => {
            let archive = root.join("replacement.zip");
            let preview = backup::inspect_backup(
                &archive,
                db::latest_schema_version(),
                backup::ArchiveLimits::default(),
            )
            .unwrap();
            let mut conn = db::open(&live.join("musecanvas.db")).unwrap();
            backup::restore_backup_confirmed(
                &mut conn,
                &live,
                "musecanvas.db",
                &archive,
                &preview.archive_sha256,
                db::latest_schema_version(),
                2,
                backup::ArchiveLimits::default(),
            )
            .unwrap();
            assert_dataset(
                &conn,
                &live,
                &read_dataset(&root, "replacement"),
                &read_dataset(&root, "original"),
            );
        }
        "recover" => {
            let conn = db::open(&live.join("musecanvas.db")).unwrap();
            assert_dataset(
                &conn,
                &live,
                &read_dataset(&root, "original"),
                &read_dataset(&root, "replacement"),
            );
            assert!(!live.join(JOURNAL).exists());
            drop(conn);
            let reopened = db::open(&live.join("musecanvas.db")).unwrap();
            assert_dataset(
                &reopened,
                &live,
                &read_dataset(&root, "original"),
                &read_dataset(&root, "replacement"),
            );
        }
        other => panic!("unknown child mode {other}"),
    }
}

fn child_command(root: &Path, mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "restore_process_child", "--nocapture"])
        .env("MC_RESTORE_TEST_CHILD", mode)
        .env("MC_RESTORE_TEST_ROOT", root)
        .env_remove("LD_PRELOAD")
        .env_remove("MC_TEST_KILL_RENAME_DESTINATION")
        .env_remove("MC_TEST_KILL_MARKER");
    command
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn kill_after_rename(
    root: &Path,
    interceptor: &Path,
    mode: &str,
    destination: &str,
    marker_name: &str,
) -> u32 {
    let marker = root.join(marker_name);
    let stdout = fs::File::create(root.join(format!("{marker_name}.stdout.log"))).unwrap();
    let stderr = fs::File::create(root.join(format!("{marker_name}.stderr.log"))).unwrap();
    let mut command = child_command(root, mode);
    command
        .env("LD_PRELOAD", interceptor)
        .env(
            "MC_TEST_KILL_RENAME_DESTINATION",
            root.join("live").join(destination),
        )
        .env("MC_TEST_KILL_MARKER", &marker)
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    let mut child = ChildGuard(command.spawn().unwrap());
    let pid = child.0.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!("child exited before stop marker: {status}; {root:?}");
        }
        let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        if marker.is_file()
            && status
                .lines()
                .any(|line| line.starts_with("State:") && line.contains('T'))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timeout waiting for real rename stop: {root:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        root.join("live").join(JOURNAL).is_file(),
        "durable journal must precede resource replacement"
    );
    child.0.kill().unwrap();
    let status = child.0.wait().unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "must be a real externally delivered SIGKILL"
    );
    pid
}

fn raw_title(directory: &Path, id: &str) -> String {
    Connection::open_with_flags(
        directory.join("musecanvas.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
    .query_row("SELECT title FROM conversations WHERE id=?1", [id], |r| {
        r.get(0)
    })
    .unwrap()
}

#[test]
fn externally_killed_restore_recovers_all_resources_and_survives_second_kill() {
    if std::env::var_os("MC_RESTORE_TEST_CHILD").is_some() {
        return;
    }
    let evidence = std::env::var_os("MC_NATIVE_ACCEPTANCE_EVIDENCE_DIR").map(PathBuf::from);
    let base = evidence.clone().unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("mc-kill-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&root).unwrap();
    let interceptor = root.join("restore-kill-interceptor.so");
    let compile = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror"])
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/restore_kill_interceptor.c"),
        )
        .arg("-o")
        .arg(&interceptor)
        .output()
        .expect("Linux acceptance needs the existing C compiler");
    assert!(
        compile.status.success(),
        "interceptor build failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let mut evidence_rows = Vec::new();
    for (stage, destination, replaced_resources) in [
        ("database", "musecanvas.db", 0usize),
        ("artifacts", "artifacts", 1),
        ("assets", "assets", 2),
        ("attachments", "attachments/objects", 3),
    ] {
        let case = root.join(format!("mc-kill-{stage}"));
        let original = create_dataset(&case.join("live"), "original");
        let replacement = create_dataset(&case.join("replacement"), "replacement");
        fs::write(
            case.join("original.json"),
            serde_json::to_vec(&original).unwrap(),
        )
        .unwrap();
        fs::write(
            case.join("replacement.json"),
            serde_json::to_vec(&replacement).unwrap(),
        )
        .unwrap();
        let source = db::open(&case.join("replacement/musecanvas.db")).unwrap();
        backup::export_backup(
            &source,
            &case.join("replacement"),
            &case.join("replacement.zip"),
            1,
            "linux-process-kill-acceptance",
            backup::ArchiveLimits::default(),
        )
        .unwrap();
        drop(source);
        let pid = kill_after_rename(
            &case,
            &interceptor,
            "restore",
            destination,
            "restore-killed",
        );
        assert_eq!(
            raw_title(&case.join("live"), &replacement.conversation),
            "replacement"
        );
        for (index, path) in [
            &replacement.artifact_path,
            &replacement.legacy_path,
            &replacement.attachment_path,
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                case.join("live").join(path).exists(),
                index < replaced_resources
            );
        }
        let recovery_pid = if stage == "assets" {
            let pid = kill_after_rename(
                &case,
                &interceptor,
                "recover",
                "artifacts",
                "recovery-killed",
            );
            assert_eq!(
                raw_title(&case.join("live"), &original.conversation),
                "original"
            );
            assert!(case.join("live").join(&original.artifact_path).is_file());
            assert!(case.join("live").join(&replacement.legacy_path).is_file());
            Some(pid)
        } else {
            None
        };
        let output = child_command(&case, "recover").output().unwrap();
        fs::write(case.join("recovered.stdout.log"), &output.stdout).unwrap();
        fs::write(case.join("recovered.stderr.log"), &output.stderr).unwrap();
        assert!(
            output.status.success(),
            "fresh-process recovery failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        evidence_rows.push(
            serde_json::json!({"stage": stage, "restorePid": pid, "restoreSignal": 9,
            "recoveryPidKilled": recovery_pid, "recovered": true, "secondOpenIdempotent": true,
            "journalCleared": !case.join("live").join(JOURNAL).exists()}),
        );
    }
    fs::write(root.join("results.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "platform": "linux", "interruption": "external SIGKILL after real rename", "cases": evidence_rows,
        "limits": "isolated test subprocesses, real production restore/db::open, not hardware power loss or packaged UI"
    })).unwrap()).unwrap();
    eprintln!("Linux restore SIGKILL evidence: {}", root.display());
    if evidence.is_none() {
        fs::remove_dir_all(root).unwrap();
    }
}
