//! Single-project portable transfer bundle export, inspection, and collision-safe ID-remapped import (F05).
//! Excludes credentials/secrets, verifies SHA-256 checksums, guarantees zero writes on corrupt bundles,
//! preserves boards, workflows, assets/blobs, source snapshots/bindings, version metadata (`label`/
//! `milestone`/`branch_id`), and disk-backed large artifact content, and remaps all IDs cleanly on collision.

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
use std::collections::{BTreeMap, HashSet};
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
    #[serde(default)]
    board: Option<TransferBoard>,
    #[serde(default)]
    workflows: Vec<TransferWorkflow>,
    #[serde(default)]
    assets: Vec<TransferAsset>,
    #[serde(default)]
    project_assets: Vec<TransferProjectAsset>,
    #[serde(default)]
    message_assets: Vec<TransferMessageAsset>,
    #[serde(default)]
    source_snapshots: Vec<TransferSourceSnapshot>,
    #[serde(default)]
    message_sources: Vec<TransferMessageSource>,
    #[serde(default)]
    artifact_version_sources: Vec<TransferArtifactVersionSource>,
    #[serde(default)]
    message_mentions: Vec<TransferMessageMention>,
    #[serde(default)]
    project_brand: Option<TransferProjectBrand>,
    #[serde(default)]
    artifact_dependencies: Vec<TransferArtifactDependency>,
    #[serde(default)]
    instruction_revisions: Vec<TransferInstructionRevision>,
    #[serde(default)]
    conversation_tags: Vec<TransferConversationTag>,
    #[serde(default)]
    context_items: Vec<TransferContextItem>,
    #[serde(default)]
    context_summaries: Vec<TransferContextSummary>,
    #[serde(default)]
    region_annotations: Vec<TransferRegionAnnotation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferMessageMention {
    id: String,
    conversation_id: String,
    message_id: Option<String>,
    kind: String,
    target_id: String,
    version_id: Option<String>,
    scope: String,
    excerpt_hash: String,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferProjectBrand {
    palette_json: String,
    font_refs_json: String,
    asset_ids_json: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferArtifactDependency {
    id: String,
    source_artifact_id: String,
    target_artifact_id: String,
    pinned_version_id: Option<String>,
    stale: bool,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferInstructionRevision {
    id: String,
    revision: i64,
    content: String,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferConversationTag {
    conversation_id: String,
    tag: String,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferContextItem {
    id: String,
    conversation_id: String,
    item_id: String,
    item_kind: String,
    pinned: bool,
    excluded: bool,
    token_estimate: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferContextSummary {
    conversation_id: String,
    revision: i64,
    summary_text: String,
    previous_summary_text: Option<String>,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferRegionAnnotation {
    id: String,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    region_json: String,
    note: String,
    status: String,
    created_at: i64,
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
    #[serde(default)]
    favorite: bool,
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
    #[serde(default)]
    disk_blob_key: Option<String>,
    sha256: Option<String>,
    title: Option<String>,
    change_summary: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    milestone: bool,
    #[serde(default)]
    branch_id: Option<String>,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferBoard {
    nodes_json: String,
    edges_json: String,
    transform_json: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferWorkflow {
    id: String,
    name: String,
    steps_json: String,
    params_json: String,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferAsset {
    id: String,
    sha256: String,
    original_name: String,
    kind: String,
    mime: String,
    size_bytes: i64,
    relative_path: String,
    parse_status: String,
    confirmed: bool,
    blob_key: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferProjectAsset {
    asset_id: String,
    display_name: Option<String>,
    selected_for_context: bool,
    added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferMessageAsset {
    id: String,
    message_id: String,
    asset_id: String,
    local_label: Option<String>,
    slice_json: Option<String>,
    selected_for_send: bool,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferSourceSnapshot {
    id: String,
    kind: String,
    title: String,
    safe_url: Option<String>,
    canonical_url: Option<String>,
    domain: Option<String>,
    retrieved_at: i64,
    published_at: Option<String>,
    snippet: String,
    snippet_basis: String,
    supports_facts: bool,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferMessageSource {
    id: String,
    message_id: String,
    source_id: String,
    local_label: String,
    label_group: String,
    position: Option<i64>,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferArtifactVersionSource {
    id: String,
    artifact_id: String,
    version_id: String,
    source_id: String,
    local_label: String,
    label_group: String,
    position: Option<i64>,
    verification_status: String,
    created_at: i64,
}

pub fn export_project_transfer(
    conn: &Connection,
    project_id: &str,
    target_path: &str,
    allow_overwrite: bool,
) -> AppResult<ProjectTransferManifest> {
    export_project_transfer_with_data_dir(conn, Path::new(""), project_id, target_path, allow_overwrite)
}

pub fn export_project_transfer_with_data_dir(
    conn: &Connection,
    data_dir: &Path,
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
    let mut message_assets = Vec::new();
    let mut message_sources = Vec::new();
    let mut artifact_version_sources = Vec::new();
    let mut referenced_asset_ids: HashSet<String> = HashSet::new();
    let mut referenced_source_ids: HashSet<String> = HashSet::new();
    let mut extra_blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    for c in &conversations {
        let mut m_stmt = conn.prepare(
            "SELECT id, conversation_id, role, content, status, parent_message_id, variant_id, COALESCE(favorite, 0), created_at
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
                    favorite: r.get::<_, i64>(7)? != 0,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for m in &m_rows {
            let mut ma_stmt = conn.prepare(
                "SELECT id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at
                 FROM message_assets WHERE message_id = ?1",
            )?;
            let ma_rows = ma_stmt
                .query_map([&m.id], |r| {
                    let sel: i64 = r.get(5)?;
                    Ok(TransferMessageAsset {
                        id: r.get(0)?,
                        message_id: r.get(1)?,
                        asset_id: r.get(2)?,
                        local_label: r.get(3)?,
                        slice_json: r.get(4)?,
                        selected_for_send: sel != 0,
                        created_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for ma in ma_rows {
                referenced_asset_ids.insert(ma.asset_id.clone());
                message_assets.push(ma);
            }

            let mut ms_stmt = conn.prepare(
                "SELECT id, message_id, source_id, local_label, label_group, position, created_at
                 FROM message_sources WHERE message_id = ?1",
            )?;
            let ms_rows = ms_stmt
                .query_map([&m.id], |r| {
                    Ok(TransferMessageSource {
                        id: r.get(0)?,
                        message_id: r.get(1)?,
                        source_id: r.get(2)?,
                        local_label: r.get(3)?,
                        label_group: r.get(4)?,
                        position: r.get(5)?,
                        created_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for ms in ms_rows {
                referenced_source_ids.insert(ms.source_id.clone());
                message_sources.push(ms);
            }
        }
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
                "SELECT id, artifact_id, parent_id, source, language, content, file_path, sha256, title, change_summary, label, milestone, branch_id, created_at
                 FROM artifact_versions WHERE artifact_id = ?1 ORDER BY created_at ASC",
            )?;
            let raw_versions: Vec<(TransferArtifactVersion, Option<String>)> = v_stmt
                .query_map([&a.id], |r| {
                    let ms_i: i64 = r.get::<_, Option<i64>>(11)?.unwrap_or(0);
                    let file_path: Option<String> = r.get(6)?;
                    Ok((
                        TransferArtifactVersion {
                            id: r.get(0)?,
                            artifact_id: r.get(1)?,
                            parent_id: r.get(2)?,
                            source: r.get(3)?,
                            language: r.get(4)?,
                            content: r.get(5)?,
                            disk_blob_key: None,
                            sha256: r.get(7)?,
                            title: r.get(8)?,
                            change_summary: r.get(9)?,
                            label: r.get(10)?,
                            milestone: ms_i != 0,
                            branch_id: r.get(12)?,
                            created_at: r.get(13)?,
                        },
                        file_path,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (mut v, file_path) in raw_versions {
                if v.content.is_none() {
                    if let Some(rel) = file_path.as_deref() {
                        if !data_dir.as_os_str().is_empty() {
                            let abs = data_dir.join(rel);
                            if let Ok(bytes) = std::fs::read(&abs) {
                                let blob_key = format!("blobs/artifact-{}.bin", v.id);
                                extra_blobs.insert(blob_key.clone(), bytes);
                                v.disk_blob_key = Some(blob_key);
                            }
                        }
                    }
                }
                let mut avs_stmt = conn.prepare(
                    "SELECT id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at
                     FROM artifact_version_sources WHERE version_id = ?1",
                )?;
                let avs_rows = avs_stmt
                    .query_map([&v.id], |r| {
                        Ok(TransferArtifactVersionSource {
                            id: r.get(0)?,
                            artifact_id: r.get(1)?,
                            version_id: r.get(2)?,
                            source_id: r.get(3)?,
                            local_label: r.get(4)?,
                            label_group: r.get(5)?,
                            position: r.get(6)?,
                            verification_status: r.get(7)?,
                            created_at: r.get(8)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for avs in avs_rows {
                    referenced_source_ids.insert(avs.source_id.clone());
                    artifact_version_sources.push(avs);
                }
                artifact_versions.push(v);
            }
        }
        artifacts.extend(a_rows);
    }

    // Project assets
    let mut pa_stmt = conn.prepare(
        "SELECT asset_id, display_name, selected_for_context, added_at
         FROM project_assets WHERE project_id = ?1",
    )?;
    let project_assets: Vec<TransferProjectAsset> = pa_stmt
        .query_map([project_id], |r| {
            let sel: i64 = r.get(2)?;
            Ok(TransferProjectAsset {
                asset_id: r.get(0)?,
                display_name: r.get(1)?,
                selected_for_context: sel != 0,
                added_at: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for pa in &project_assets {
        referenced_asset_ids.insert(pa.asset_id.clone());
    }

    let mut assets = Vec::new();
    for aid in &referenced_asset_ids {
        if let Some(mut a) = conn
            .query_row(
                "SELECT id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, confirmed, created_at, updated_at
                 FROM assets WHERE id = ?1",
                [aid],
                |r| {
                    let conf: i64 = r.get(8)?;
                    Ok(TransferAsset {
                        id: r.get(0)?,
                        sha256: r.get(1)?,
                        original_name: r.get(2)?,
                        kind: r.get(3)?,
                        mime: r.get(4)?,
                        size_bytes: r.get(5)?,
                        relative_path: r.get(6)?,
                        parse_status: r.get(7)?,
                        confirmed: conf != 0,
                        blob_key: None,
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?
        {
            if !data_dir.as_os_str().is_empty() {
                if let Ok(bytes) =
                    crate::attachments::store::read_object_bytes(data_dir, &a.relative_path, &a.sha256)
                {
                    let key = format!("blobs/asset-{}.bin", a.sha256);
                    extra_blobs.insert(key.clone(), bytes);
                    a.blob_key = Some(key);
                }
            }
            assets.push(a);
        }
    }

    let mut source_snapshots = Vec::new();
    for sid in &referenced_source_ids {
        if let Some(snap) = conn
            .query_row(
                "SELECT id, kind, title, safe_url, canonical_url, domain, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at
                 FROM source_snapshots WHERE id = ?1",
                [sid],
                |r| {
                    let sf: i64 = r.get(10)?;
                    Ok(TransferSourceSnapshot {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        title: r.get(2)?,
                        safe_url: r.get(3)?,
                        canonical_url: r.get(4)?,
                        domain: r.get(5)?,
                        retrieved_at: r.get(6)?,
                        published_at: r.get(7)?,
                        snippet: r.get(8)?,
                        snippet_basis: r.get(9)?,
                        supports_facts: sf != 0,
                        created_at: r.get(11)?,
                    })
                },
            )
            .optional()?
        {
            source_snapshots.push(snap);
        }
    }

    let board: Option<TransferBoard> = conn
        .query_row(
            "SELECT nodes_json, edges_json, transform_json, updated_at
             FROM project_boards WHERE project_id = ?1",
            [project_id],
            |r| {
                Ok(TransferBoard {
                    nodes_json: r.get(0)?,
                    edges_json: r.get(1)?,
                    transform_json: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()?;

    let mut wf_stmt = conn.prepare(
        "SELECT id, name, steps_json, params_json, created_at, updated_at
         FROM project_workflows WHERE project_id = ?1",
    )?;
    let workflows: Vec<TransferWorkflow> = wf_stmt
        .query_map([project_id], |r| {
            Ok(TransferWorkflow {
                id: r.get(0)?,
                name: r.get(1)?,
                steps_json: r.get(2)?,
                params_json: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    // Extra relational metadata: mentions, brands, dependencies, instructions, tags, context, annotations.
    let mut message_mentions = Vec::new();
    for c in &conversations {
        let mut stmt = conn.prepare(
            "SELECT id, conversation_id, message_id, kind, target_id, version_id, scope, excerpt_hash, created_at
             FROM message_mentions WHERE conversation_id = ?1",
        )?;
        let rows: Vec<TransferMessageMention> = stmt
            .query_map([&c.id], |r| {
                Ok(TransferMessageMention {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    message_id: r.get(2)?,
                    kind: r.get(3)?,
                    target_id: r.get(4)?,
                    version_id: r.get(5)?,
                    scope: r.get(6)?,
                    excerpt_hash: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        message_mentions.extend(rows);
    }
    let project_brand = conn
        .query_row(
            "SELECT palette_json, font_refs_json, asset_ids_json, updated_at
             FROM project_brands WHERE project_id = ?1",
            [project_id],
            |r| {
                Ok(TransferProjectBrand {
                    palette_json: r.get(0)?,
                    font_refs_json: r.get(1)?,
                    asset_ids_json: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()?;
    let exported_artifact_ids: HashSet<String> = artifacts.iter().map(|a| a.id.clone()).collect();
    let mut artifact_dependencies = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at
             FROM artifact_dependencies",
        )?;
        let rows: Vec<TransferArtifactDependency> = stmt
            .query_map([], |r| {
                Ok(TransferArtifactDependency {
                    id: r.get(0)?,
                    source_artifact_id: r.get(1)?,
                    target_artifact_id: r.get(2)?,
                    pinned_version_id: r.get(3)?,
                    stale: r.get::<_, i64>(4)? != 0,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for dep in rows {
            if exported_artifact_ids.contains(&dep.source_artifact_id)
                && exported_artifact_ids.contains(&dep.target_artifact_id)
            {
                artifact_dependencies.push(dep);
            }
        }
    }
    let instruction_revisions: Vec<TransferInstructionRevision> = {
        let mut stmt = conn.prepare(
            "SELECT id, revision, content, created_at
             FROM project_instruction_revisions WHERE project_id = ?1 ORDER BY revision ASC",
        )?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok(TransferInstructionRevision {
                    id: r.get(0)?,
                    revision: r.get(1)?,
                    content: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    let mut conversation_tags = Vec::new();
    let mut context_items = Vec::new();
    let mut context_summaries = Vec::new();
    for c in &conversations {
        let tags: Vec<TransferConversationTag> = {
            let mut stmt = conn.prepare(
                "SELECT conversation_id, tag, created_at FROM conversation_tags WHERE conversation_id = ?1",
            )?;
            let rows = stmt
                .query_map([&c.id], |r| {
                    Ok(TransferConversationTag {
                        conversation_id: r.get(0)?,
                        tag: r.get(1)?,
                        created_at: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        conversation_tags.extend(tags);
        let items: Vec<TransferContextItem> = {
            let mut stmt = conn.prepare(
                "SELECT id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at
                 FROM conversation_context_items WHERE conversation_id = ?1",
            )?;
            let rows = stmt
                .query_map([&c.id], |r| {
                    Ok(TransferContextItem {
                        id: r.get(0)?,
                        conversation_id: r.get(1)?,
                        item_id: r.get(2)?,
                        item_kind: r.get(3)?,
                        pinned: r.get::<_, i64>(4)? != 0,
                        excluded: r.get::<_, i64>(5)? != 0,
                        token_estimate: r.get(6)?,
                        updated_at: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        context_items.extend(items);
        if let Some(summary) = conn
            .query_row(
                "SELECT conversation_id, revision, summary_text, previous_summary_text, updated_at
                 FROM context_summaries WHERE conversation_id = ?1",
                [&c.id],
                |r| {
                    Ok(TransferContextSummary {
                        conversation_id: r.get(0)?,
                        revision: r.get(1)?,
                        summary_text: r.get(2)?,
                        previous_summary_text: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                },
            )
            .optional()?
        {
            context_summaries.push(summary);
        }
    }
    let mut region_annotations = Vec::new();
    for a in &artifacts {
        let mut stmt = conn.prepare(
            "SELECT id, conversation_id, artifact_id, base_version_id, region_json, note, status, created_at
             FROM artifact_region_annotations WHERE artifact_id = ?1",
        )?;
        let rows: Vec<TransferRegionAnnotation> = stmt
            .query_map([&a.id], |r| {
                Ok(TransferRegionAnnotation {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    artifact_id: r.get(2)?,
                    base_version_id: r.get(3)?,
                    region_json: r.get(4)?,
                    note: r.get(5)?,
                    status: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        region_annotations.extend(rows);
    }

    let bundle = ProjectTransferBundle {
        project_id: project_id.to_owned(),
        name: name.clone(),
        description,
        icon,
        conversations,
        messages,
        artifacts,
        artifact_versions,
        board,
        workflows,
        assets,
        project_assets,
        message_assets,
        source_snapshots,
        message_sources,
        artifact_version_sources,
        message_mentions,
        project_brand,
        artifact_dependencies,
        instruction_revisions,
        conversation_tags,
        context_items,
        context_summaries,
        region_annotations,
    };

    let data_bytes = serde_json::to_vec_pretty(&bundle)?;
    let data_sha = sha256_bytes(&data_bytes);

    let mut checksums = BTreeMap::new();
    checksums.insert("project.json".into(), data_sha);
    for (k, v) in &extra_blobs {
        checksums.insert(k.clone(), sha256_bytes(v));
    }

    let mut counts = BTreeMap::new();
    counts.insert("conversations".into(), bundle.conversations.len() as u64);
    counts.insert("messages".into(), bundle.messages.len() as u64);
    counts.insert("artifacts".into(), bundle.artifacts.len() as u64);
    counts.insert("artifactVersions".into(), bundle.artifact_versions.len() as u64);
    counts.insert("workflows".into(), bundle.workflows.len() as u64);
    counts.insert("assets".into(), bundle.assets.len() as u64);
    counts.insert("sources".into(), bundle.source_snapshots.len() as u64);
    counts.insert("boards".into(), if bundle.board.is_some() { 1 } else { 0 });

    let manifest = ProjectTransferManifest {
        schema_version: 2,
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
    for (k, v) in extra_blobs {
        entries.insert(k, ArchiveSource::Bytes(v));
    }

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
) -> AppResult<(ProjectTransferManifest, ProjectTransferBundle, BTreeMap<String, Vec<u8>>)> {
    let staging = std::env::temp_dir().join(format!("musecanvas-xfer-{}", repo::new_id()));
    std::fs::create_dir_all(&staging)
        .map_err(|e| AppError::internal(format!("创建校验暂存目录失败：{e}")))?;
    let outcome = (|| -> AppResult<(ProjectTransferManifest, ProjectTransferBundle, BTreeMap<String, Vec<u8>>)> {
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
        let mut blobs = BTreeMap::new();
        for (rel, expected) in &manifest.checksums {
            if rel == "project.json" {
                continue;
            }
            crate::backup::archive::validate_archive_rel_path(rel)?;
            let blob_bytes = std::fs::read(staging.join(rel))
                .map_err(|_| AppError::invalid(format!("迁移包损坏：缺少附件数据 {rel}")))?;
            if &sha256_bytes(&blob_bytes) != expected {
                return Err(AppError::invalid(format!(
                    "迁移包附件校验和不匹配（{rel}），已拒绝导入（零写入）"
                )));
            }
            blobs.insert(rel.clone(), blob_bytes);
        }
        let bundle: ProjectTransferBundle = serde_json::from_slice(&data_bytes)
            .map_err(|_| AppError::invalid("迁移包损坏：project.json 结构无效"))?;
        Ok((manifest, bundle, blobs))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    outcome
}

pub fn inspect_project_transfer(archive_path: &Path) -> AppResult<ProjectTransferManifest> {
    let (manifest, _, _) = read_and_verify_bundle(archive_path)?;
    Ok(manifest)
}

pub fn import_project_transfer(
    conn: &Connection,
    archive_path: &Path,
) -> AppResult<ProjectTransferImportResult> {
    import_project_transfer_with_data_dir(conn, Path::new(""), archive_path)
}

struct PendingTransferFile {
    tmp: std::path::PathBuf,
    final_path: std::path::PathBuf,
}

/// Stages transferred files as temp files and only renames them to final paths after
/// the DB transaction commits; cleans temp files if the import fails/rolls back.
struct PendingTransferFiles {
    files: Vec<PendingTransferFile>,
    committed: bool,
}

impl PendingTransferFiles {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            committed: false,
        }
    }

    fn stage(&mut self, final_path: std::path::PathBuf, bytes: &[u8]) -> AppResult<()> {
        if let Some(parent) = final_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::internal(format!("创建迁移目标目录失败：{e}")))?;
        }
        let tmp = final_path.with_file_name(format!(".xfer-{}.tmp", repo::new_id()));
        std::fs::write(&tmp, bytes)
            .map_err(|e| AppError::internal(format!("写入迁移暂存文件失败：{e}")))?;
        self.files.push(PendingTransferFile {
            tmp,
            final_path,
        });
        Ok(())
    }

    fn commit(mut self) -> AppResult<()> {
        for file in &self.files {
            if file.final_path.exists() {
                let _ = std::fs::remove_file(&file.final_path);
            }
            std::fs::rename(&file.tmp, &file.final_path).map_err(|e| {
                AppError::internal(format!("提交迁移落盘文件失败：{e}"))
            })?;
        }
        self.committed = true;
        Ok(())
    }
}

impl Drop for PendingTransferFiles {
    fn drop(&mut self) {
        if !self.committed {
            for file in &self.files {
                let _ = std::fs::remove_file(&file.tmp);
            }
        }
    }
}

pub fn import_project_transfer_with_data_dir(
    conn: &Connection,
    data_dir: &Path,
    archive_path: &Path,
) -> AppResult<ProjectTransferImportResult> {
    let (manifest, bundle, blobs) = read_and_verify_bundle(archive_path)?;
    let mut pending_files = PendingTransferFiles::new();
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
            "INSERT INTO messages (id, conversation_id, role, content, status, parent_message_id, variant_id, favorite, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                new_mid,
                new_cid,
                m.role,
                m.content,
                m.status,
                new_parent,
                m.variant_id,
                if m.favorite { 1i64 } else { 0i64 },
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
        let (restored_content, restored_file_path) = if let Some(ref c) = v.content {
            (Some(c.clone()), None)
        } else if let Some(ref key) = v.disk_blob_key {
            if let Some(bytes) = blobs.get(key) {
                if !data_dir.as_os_str().is_empty() {
                    let rel = format!("artifacts/{new_aid}/{new_vid}.content");
                    let abs = data_dir.join(&rel);
                    pending_files.stage(abs, bytes)?;
                    (None, Some(rel))
                } else {
                    (Some(String::from_utf8_lossy(bytes).into_owned()), None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        tx.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, language, content, file_path, sha256, title, change_summary, label, milestone, branch_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                new_vid,
                new_aid,
                new_parent,
                v.source,
                v.language,
                restored_content,
                restored_file_path,
                v.sha256,
                v.title,
                v.change_summary,
                v.label,
                if v.milestone { 1 } else { 0 },
                v.branch_id,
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

    // Restore deduplicated assets and their binary blobs
    for asset in &bundle.assets {
        let existing_asset_id: Option<String> = tx
            .query_row(
                "SELECT id FROM assets WHERE sha256 = ?1",
                [&asset.sha256],
                |r| r.get(0),
            )
            .optional()?;
        let target_asset_id = if let Some(eid) = existing_asset_id {
            id_map.insert(asset.id.clone(), eid.clone());
            eid
        } else {
            let new_aid = remap(&asset.id, &mut id_map, exists);
            let rel_path = asset.relative_path.clone();
            if let Some(ref key) = asset.blob_key {
                if let Some(bytes) = blobs.get(key) {
                    if !data_dir.as_os_str().is_empty() {
                        crate::backup::archive::validate_archive_rel_path(&rel_path)?;
                        let abs = data_dir.join(&rel_path);
                        pending_files.stage(abs, bytes)?;
                    }
                }
            }
            tx.execute(
                "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11)",
                params![
                    new_aid,
                    asset.sha256,
                    asset.original_name,
                    asset.kind,
                    asset.mime,
                    asset.size_bytes,
                    rel_path,
                    asset.parse_status,
                    if asset.confirmed { 1 } else { 0 },
                    asset.created_at,
                    asset.updated_at,
                ],
            )?;
            new_aid
        };
        let _ = target_asset_id;
    }

    for pa in &bundle.project_assets {
        let target_asset_id = remap(&pa.asset_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR IGNORE INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_project_id,
                target_asset_id,
                pa.display_name,
                if pa.selected_for_context { 1 } else { 0 },
                pa.added_at,
            ],
        )?;
        tx.execute(
            "UPDATE assets SET ref_count = ref_count + 1 WHERE id = ?1",
            [&target_asset_id],
        )?;
    }

    for ma in &bundle.message_assets {
        let new_id = remap(&ma.id, &mut id_map, exists);
        let new_mid = remap(&ma.message_id, &mut id_map, exists);
        let target_asset_id = remap(&ma.asset_id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                new_id,
                new_mid,
                target_asset_id,
                ma.local_label,
                ma.slice_json,
                if ma.selected_for_send { 1 } else { 0 },
                ma.created_at,
            ],
        )?;
        tx.execute(
            "UPDATE assets SET ref_count = ref_count + 1 WHERE id = ?1",
            [&target_asset_id],
        )?;
    }

    for snap in &bundle.source_snapshots {
        let new_sid = remap(&snap.id, &mut id_map, exists);
        tx.execute(
            "INSERT OR IGNORE INTO source_snapshots
             (id, kind, title, safe_url, canonical_url, domain, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                new_sid,
                snap.kind,
                snap.title,
                snap.safe_url,
                snap.canonical_url,
                snap.domain,
                snap.retrieved_at,
                snap.published_at,
                snap.snippet,
                snap.snippet_basis,
                if snap.supports_facts { 1 } else { 0 },
                snap.created_at,
            ],
        )?;
    }

    for ms in &bundle.message_sources {
        let new_id = remap(&ms.id, &mut id_map, exists);
        let new_mid = remap(&ms.message_id, &mut id_map, exists);
        let new_sid = remap(&ms.source_id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                new_id,
                new_mid,
                new_sid,
                ms.local_label,
                ms.label_group,
                ms.position,
                ms.created_at,
            ],
        )?;
    }

    for avs in &bundle.artifact_version_sources {
        let new_id = remap(&avs.id, &mut id_map, exists);
        let new_aid = remap(&avs.artifact_id, &mut id_map, exists);
        let new_vid = remap(&avs.version_id, &mut id_map, exists);
        let new_sid = remap(&avs.source_id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                new_id,
                new_aid,
                new_vid,
                new_sid,
                avs.local_label,
                avs.label_group,
                avs.position,
                avs.verification_status,
                avs.created_at,
            ],
        )?;
    }

    // Restore extra metadata: mentions, brand, dependencies, instructions, tags, context, annotations.
    for mention in &bundle.message_mentions {
        let new_conv = remap(&mention.conversation_id, &mut id_map, exists);
        let new_msg = match mention.message_id.as_deref() {
            Some(mid) => match id_map.get(mid) {
                Some(mapped) => Some(mapped.clone()),
                None => continue,
            },
            None => None,
        };
        let target_id = if mention.kind == "project" {
            new_project_id.clone()
        } else {
            match id_map.get(&mention.target_id) {
                Some(mapped) => mapped.clone(),
                None => continue,
            }
        };
        let version_id = mention
            .version_id
            .as_deref()
            .and_then(|vid| id_map.get(vid).cloned());
        tx.execute(
            "INSERT OR IGNORE INTO message_mentions
             (id, conversation_id, message_id, kind, target_id, version_id, scope, excerpt_hash, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                remap(&mention.id, &mut id_map, exists),
                new_conv,
                new_msg,
                mention.kind,
                target_id,
                version_id,
                mention.scope,
                mention.excerpt_hash,
                mention.created_at,
            ],
        )?;
    }
    if let Some(ref brand) = bundle.project_brand {
        let remapped_asset_ids: Vec<String> = serde_json::from_str::<Vec<String>>(&brand.asset_ids_json)
            .unwrap_or_default()
            .into_iter()
            .map(|aid| id_map.get(&aid).cloned().unwrap_or(aid))
            .collect();
        tx.execute(
            "INSERT OR REPLACE INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_project_id,
                brand.palette_json,
                brand.font_refs_json,
                serde_json::to_string(&remapped_asset_ids)?,
                brand.updated_at,
            ],
        )?;
    }
    for dep in &bundle.artifact_dependencies {
        let Some(new_src) = id_map.get(&dep.source_artifact_id).cloned() else {
            continue;
        };
        let Some(new_dst) = id_map.get(&dep.target_artifact_id).cloned() else {
            continue;
        };
        let new_pinned = dep
            .pinned_version_id
            .as_deref()
            .and_then(|vid| id_map.get(vid).cloned());
        tx.execute(
            "INSERT OR REPLACE INTO artifact_dependencies
             (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                remap(&dep.id, &mut id_map, exists),
                new_src,
                new_dst,
                new_pinned,
                if dep.stale { 1i64 } else { 0i64 },
                dep.created_at,
            ],
        )?;
    }
    for rev in &bundle.instruction_revisions {
        tx.execute(
            "INSERT OR REPLACE INTO project_instruction_revisions (id, project_id, revision, content, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                remap(&rev.id, &mut id_map, exists),
                new_project_id,
                rev.revision,
                rev.content,
                rev.created_at,
            ],
        )?;
    }
    for tag in &bundle.conversation_tags {
        let new_cid = remap(&tag.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR IGNORE INTO conversation_tags (conversation_id, tag, created_at)
             VALUES (?1, ?2, ?3)",
            params![new_cid, tag.tag, tag.created_at],
        )?;
    }
    for item in &bundle.context_items {
        let new_cid = remap(&item.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR REPLACE INTO conversation_context_items
             (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                remap(&item.id, &mut id_map, exists),
                new_cid,
                id_map.get(&item.item_id).cloned().unwrap_or_else(|| item.item_id.clone()),
                item.item_kind,
                if item.pinned { 1i64 } else { 0i64 },
                if item.excluded { 1i64 } else { 0i64 },
                item.token_estimate,
                item.updated_at,
            ],
        )?;
    }
    for summary in &bundle.context_summaries {
        let new_cid = remap(&summary.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR REPLACE INTO context_summaries
             (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_cid,
                summary.revision,
                summary.summary_text,
                summary.previous_summary_text,
                summary.updated_at,
            ],
        )?;
    }
    for ann in &bundle.region_annotations {
        let new_cid = remap(&ann.conversation_id, &mut id_map, exists);
        let Some(new_aid) = id_map.get(&ann.artifact_id).cloned() else {
            continue;
        };
        let new_base = id_map
            .get(&ann.base_version_id)
            .cloned()
            .unwrap_or_else(|| ann.base_version_id.clone());
        tx.execute(
            "INSERT OR REPLACE INTO artifact_region_annotations
             (id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8)",
            params![
                remap(&ann.id, &mut id_map, exists),
                new_cid,
                new_aid,
                new_base,
                ann.region_json,
                ann.note,
                ann.status,
                ann.created_at,
            ],
        )?;
    }

    // Restore project_boards (F01/F05)
    if let Some(ref board) = bundle.board {
        let mut remapped_nodes = board.nodes_json.clone();
        if exists {
            for (old_id, new_id) in &id_map {
                remapped_nodes = remapped_nodes.replace(old_id, new_id);
            }
        }
        tx.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_project_id,
                remapped_nodes,
                board.edges_json,
                board.transform_json,
                board.updated_at,
            ],
        )?;
    }

    // Restore project_workflows (F03/F05)
    for wf in &bundle.workflows {
        let new_wf_id = remap(&wf.id, &mut id_map, exists);
        tx.execute(
            "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                new_wf_id,
                new_project_id,
                wf.name,
                wf.steps_json,
                wf.params_json,
                wf.created_at,
                wf.updated_at,
            ],
        )?;
    }

    tx.commit()?;
    pending_files.commit()?;

    Ok(ProjectTransferImportResult {
        manifest,
        id_map,
        imported_project_id: new_project_id,
        remapped_for_collision: exists,
    })
}
