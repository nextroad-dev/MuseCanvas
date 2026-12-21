//! Single-project portable transfer bundle export, inspection, and collision-safe ID-remapped import (F05).
//! Excludes credentials/secrets, verifies SHA-256 checksums, guarantees zero writes on corrupt bundles,
//! and remaps all IDs cleanly when importing into a database that already contains the original IDs.

use crate::backup::archive::{
    extract_zip_archive, write_zip_archive_with_overwrite, ArchiveLimits, ArchiveSource,
};
use crate::backup::manifest::{sha256_bytes, EXCLUDED_CATEGORIES};
use crate::contract::{
    AppError, AppResult, ProjectTransferImportResult, ProjectTransferManifest,
};
use crate::repo;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectTransferBundle {
    project_id: String,
    name: String,
    description: String,
    icon: String,
    conversations: Vec<TransferConversation>,
    messages: Vec<TransferMessage>,
    artifacts: Vec<TransferArtifact>,
    artifact_versions: Vec<TransferArtifactVersion>,
    board_json: Option<String>,
    workflows_json: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferConversation {
    id: String,
    title: String,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferMessage {
    id: String,
    conversation_id: String,
    role: String,
    content: String,
    status: String,
    parent_message_id: Option<String>,
    variant_id: Option<String>,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferArtifact {
    id: String,
    conversation_id: String,
    r#type: String,
    title: String,
    current_version_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferArtifactVersion {
    id: String,
    artifact_id: String,
    parent_id: Option<String>,
    source: String,
    language: Option<String>,
    content: Option<String>,
    sha256: Option<String>,
    title: Option<String>,
    change_summary: Option<String>,
    created_at: i64,
}

pub fn export_project_transfer(
    conn: &Connection,
    project_id: &str,
    target_path: &str,
    allow_overwrite: bool,
) -> AppResult<ProjectTransferManifest> {
    let proj: Option<(String, String, String)> = conn
        .query_row(
            "SELECT name, description, icon FROM projects WHERE id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (name, description, icon) =
        proj.ok_or_else(|| AppError::not_found(format!("项目 {project_id} 不存在")))?;

    let mut conv_stmt = conn.prepare(
        "SELECT id, title, created_at, updated_at FROM conversations WHERE project_id = ?1",
    )?;
    let conversations: Vec<TransferConversation> = conv_stmt
        .query_map([project_id], |r| {
            Ok(TransferConversation {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut messages = Vec::new();
    let mut artifacts = Vec::new();
    let mut artifact_versions = Vec::new();

    for c in &conversations {
        let mut m_stmt = conn.prepare(
            "SELECT id, conversation_id, role, content, status, parent_message_id, variant_id, created_at
             FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC",
        )?;
        let m_rows: Vec<TransferMessage> = m_stmt
            .query_map([&c.id], |r| {
                Ok(TransferMessage {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    role: r.get(2)?,
                    content: r.get(3)?,
                    status: r.get(4)?,
                    parent_message_id: r.get(5)?,
                    variant_id: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        messages.extend(m_rows);

        let mut a_stmt = conn.prepare(
            "SELECT id, conversation_id, type, title, current_version_id, created_at, updated_at
             FROM artifacts WHERE conversation_id = ?1",
        )?;
        let a_rows: Vec<TransferArtifact> = a_stmt
            .query_map([&c.id], |r| {
                Ok(TransferArtifact {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    r#type: r.get(2)?,
                    title: r.get(3)?,
                    current_version_id: r.get(4)?,
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for a in &a_rows {
            let mut v_stmt = conn.prepare(
                "SELECT id, artifact_id, parent_id, source, language, content, sha256, title, change_summary, created_at
                 FROM artifact_versions WHERE artifact_id = ?1 ORDER BY created_at ASC",
            )?;
            let v_rows: Vec<TransferArtifactVersion> = v_stmt
                .query_map([&a.id], |r| {
                    Ok(TransferArtifactVersion {
                        id: r.get(0)?,
                        artifact_id: r.get(1)?,
                        parent_id: r.get(2)?,
                        source: r.get(3)?,
                        language: r.get(4)?,
                        content: r.get(5)?,
                        sha256: r.get(6)?,
                        title: r.get(7)?,
                        change_summary: r.get(8)?,
                        created_at: r.get(9)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            artifact_versions.extend(v_rows);
        }
        artifacts.extend(a_rows);
    }

    let board_json: Option<String> = conn
        .query_row(
            "SELECT json_object('nodes', json(nodes_json), 'edges', json(edges_json), 'transform', json(transform_json))
             FROM project_boards WHERE project_id = ?1",
            [project_id],
            |r| r.get(0),
        )
        .optional()?;

    let mut wf_stmt = conn.prepare(
        "SELECT json_object('id', id, 'name', name, 'steps', json(steps_json), 'params', json(params_json))
         FROM project_workflows WHERE project_id = ?1",
    )?;
    let workflows_json: Vec<String> = wf_stmt
        .query_map([project_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;

    let bundle = ProjectTransferBundle {
        project_id: project_id.to_owned(),
        name: name.clone(),
        description,
        icon,
        conversations,
        messages,
        artifacts,
        artifact_versions,
        board_json,
        workflows_json,
    };

    let data_bytes = serde_json::to_vec_pretty(&bundle)?;
    let data_sha = sha256_bytes(&data_bytes);

    let mut checksums = BTreeMap::new();
    checksums.insert("project.json".into(), data_sha);

    let mut counts = BTreeMap::new();
    counts.insert("conversations".into(), bundle.conversations.len() as u64);
    counts.insert("messages".into(), bundle.messages.len() as u64);
    counts.insert("artifacts".into(), bundle.artifacts.len() as u64);
    counts.insert("artifactVersions".into(), bundle.artifact_versions.len() as u64);
    counts.insert("workflows".into(), bundle.workflows_json.len() as u64);

    let manifest = ProjectTransferManifest {
        schema_version: 1,
        project_id: project_id.to_owned(),
        project_name: name,
        checksums,
        counts,
        excluded_categories: EXCLUDED_CATEGORIES.iter().map(|s| (*s).to_owned()).collect(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    let mut entries = BTreeMap::new();
    entries.insert("manifest.json".into(), ArchiveSource::Bytes(manifest_bytes));
    entries.insert("project.json".into(), ArchiveSource::Bytes(data_bytes));

    let validated = crate::export::path_guard::validate_export_path(target_path, allow_overwrite)?;
    write_zip_archive_with_overwrite(
        Path::new(&validated.target_path),
        &entries,
        ArchiveLimits::default(),
        allow_overwrite,
    )?;

    Ok(manifest)
}

fn read_and_verify_bundle(
    archive_path: &Path,
) -> AppResult<(ProjectTransferManifest, ProjectTransferBundle)> {
    let staging = std::env::temp_dir().join(format!("musecanvas-xfer-{}", repo::new_id()));
    std::fs::create_dir_all(&staging)
        .map_err(|e| AppError::internal(format!("创建校验暂存目录失败：{e}")))?;
    let outcome = (|| -> AppResult<(ProjectTransferManifest, ProjectTransferBundle)> {
        extract_zip_archive(archive_path, &staging, ArchiveLimits::default())?;
        let manifest_bytes = std::fs::read(staging.join("manifest.json"))
            .map_err(|_| AppError::invalid("迁移包损坏：缺少 manifest.json"))?;
        let manifest: ProjectTransferManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|_| AppError::invalid("迁移包损坏：manifest.json 无法解析"))?;
        let data_bytes = std::fs::read(staging.join("project.json"))
            .map_err(|_| AppError::invalid("迁移包损坏：缺少 project.json"))?;
        let actual_sha = sha256_bytes(&data_bytes);
        let expected_sha = manifest
            .checksums
            .get("project.json")
            .ok_or_else(|| AppError::invalid("迁移包缺少校验和"))?;
        if &actual_sha != expected_sha {
            return Err(AppError::invalid("迁移包校验和不匹配，已拒绝导入（零写入）"));
        }
        let bundle: ProjectTransferBundle = serde_json::from_slice(&data_bytes)
            .map_err(|_| AppError::invalid("迁移包损坏：project.json 结构无效"))?;
        Ok((manifest, bundle))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    outcome
}

pub fn inspect_project_transfer(archive_path: &Path) -> AppResult<ProjectTransferManifest> {
    let (manifest, _) = read_and_verify_bundle(archive_path)?;
    Ok(manifest)
}

pub fn import_project_transfer(
    conn: &Connection,
    archive_path: &Path,
) -> AppResult<ProjectTransferImportResult> {
    let (manifest, bundle) = read_and_verify_bundle(archive_path)?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [&bundle.project_id],
        |r| r.get(0),
    )?;
    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let remap = |id: &str, map: &mut BTreeMap<String, String>, collide: bool| -> String {
        if let Some(mapped) = map.get(id) {
            return mapped.clone();
        }
        let next = if collide { repo::new_id() } else { id.to_owned() };
        map.insert(id.to_owned(), next.clone());
        next
    };

    let now = repo::now_ms();
    let tx = conn.unchecked_transaction()?;

    let new_project_id = remap(&bundle.project_id, &mut id_map, exists);
    let import_name = if exists {
        format!("{} (导入副本)", bundle.name)
    } else {
        bundle.name.clone()
    };
    tx.execute(
        "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
        params![new_project_id, import_name, bundle.description, bundle.icon, now],
    )?;

    for c in &bundle.conversations {
        let new_cid = remap(&c.id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![new_cid, c.title, new_project_id, c.created_at, c.updated_at],
        )?;
    }

    for m in &bundle.messages {
        let new_mid = remap(&m.id, &mut id_map, exists);
        let new_cid = remap(&m.conversation_id, &mut id_map, exists);
        let new_parent = m
            .parent_message_id
            .as_deref()
            .map(|p| remap(p, &mut id_map, exists));
        tx.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, parent_message_id, variant_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                new_mid,
                new_cid,
                m.role,
                m.content,
                m.status,
                new_parent,
                m.variant_id,
                m.created_at
            ],
        )?;
    }

    for a in &bundle.artifacts {
        let new_aid = remap(&a.id, &mut id_map, exists);
        let new_cid = remap(&a.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
            params![new_aid, new_cid, a.r#type, a.title, a.created_at, a.updated_at],
        )?;
    }

    for v in &bundle.artifact_versions {
        let new_vid = remap(&v.id, &mut id_map, exists);
        let new_aid = remap(&v.artifact_id, &mut id_map, exists);
        let new_parent = v.parent_id.as_deref().map(|p| remap(p, &mut id_map, exists));
        tx.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, language, content, sha256, title, change_summary, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                new_vid,
                new_aid,
                new_parent,
                v.source,
                v.language,
                v.content,
                v.sha256,
                v.title,
                v.change_summary,
                v.created_at
            ],
        )?;
    }

    for a in &bundle.artifacts {
        if let Some(ref cur) = a.current_version_id {
            let new_aid = remap(&a.id, &mut id_map, exists);
            let new_vid = remap(cur, &mut id_map, exists);
            tx.execute(
                "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
                params![new_vid, new_aid],
            )?;
        }
    }

    tx.commit()?;

    Ok(ProjectTransferImportResult {
        manifest,
        id_map,
        imported_project_id: new_project_id,
        remapped_for_collision: exists,
    })
}
